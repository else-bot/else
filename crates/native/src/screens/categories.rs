//! Categories for TSX. They group the bot list, as the desktop's sidebar
//! does: the list of them, an editor that creates one or renames, moves or
//! deletes it, and the picker that moves a bot into one. The server keeps
//! them and their order for every device; the bot list follows its live
//! updates.

use else_client::request::Request;
use else_wire::bots::Category;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::details::category_of;
use crate::forms;
use crate::ids::parse_id;
use crate::session;

fn categories() -> Vec<Category> {
    session::bots().with(|b| b.categories.clone())
}

/// The active bots in `category` (`None`: Unassigned).
fn count(category: Option<Uuid>) -> usize {
    session::bots().with(|b| {
        b.list
            .iter()
            .filter(|bot| bot.is_active())
            .filter(|bot| {
                else_client::layout::known_category(&b.categories, bot.category_id) == category
            })
            .count()
    })
}

/// How many bots, in words.
pub fn bots_label(n: usize) -> String {
    match n {
        1 => "1 bot".to_owned(),
        n => format!("{n} bots"),
    }
}

/// What deleting a category holding `moved` bots tells the owner.
pub fn delete_description(moved: usize) -> String {
    match moved {
        0 => "Only the grouping is deleted. It has no bots.".to_owned(),
        1 => "Only the grouping is deleted. Its bot moves to Unassigned.".to_owned(),
        n => format!("Only the grouping is deleted. Its {n} bots move to Unassigned."),
    }
}

/// The order after moving `id` by `by` places in `seen`; none when it
/// cannot move that way.
pub fn reordered(seen: &[Uuid], id: Uuid, by: isize) -> Option<Vec<Uuid>> {
    let at = seen.iter().position(|c| *c == id)?;
    let to = at.saturating_add_signed(by).min(seen.len() - 1);
    if to == at {
        return None;
    }
    let mut ids = seen.to_vec();
    ids.remove(at);
    ids.insert(to, id);
    Some(ids)
}

/// What the editor asks of the server. Only Create needs no category:
/// the others name the one the editor opened on.
#[derive(Debug, Clone, PartialEq)]
enum Edit {
    /// Under its request ID, so a resend creates it once.
    Create(Uuid, String),
    Rename(Uuid, String),
    /// Under its request ID, the new order and the order it was made from.
    Reorder(Uuid, Vec<Uuid>, Vec<Uuid>),
    Delete(Uuid),
}

impl Edit {
    /// The server took it: the editor's page goes. A move stays.
    fn leaves(&self) -> bool {
        !matches!(self, Self::Reorder(..))
    }
}

/// What an editor edits.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// New Category's.
    New,
    /// A category the server has, and the name it opened with.
    Existing { id: Uuid, before: String },
}

impl Target {
    fn existing(&self) -> Option<Uuid> {
        match self {
            Self::New => None,
            Self::Existing { id, .. } => Some(*id),
        }
    }

    /// The category a delete removes; New Category has none.
    fn deletable(&self) -> Result<Uuid, String> {
        self.existing()
            .ok_or_else(|| "New Category has nothing to delete.".to_owned())
    }

    /// The name it opened with; none for New Category.
    fn before(&self) -> &str {
        match self {
            Self::New => "",
            Self::Existing { before, .. } => before,
        }
    }
}

/// A category's editor, or New Category's.
#[derive(Clone)]
struct Editor {
    target: Target,
    name: Signal<String>,
    request: Signal<Request<Edit>>,
    /// The server took a save or the delete: the page goes.
    done: Signal<bool>,
}

impl Editor {
    fn idle(&self) -> bool {
        !self.request.with(Request::busy)
    }

    fn changed(&self) -> bool {
        let now = self.wanted();
        !now.is_empty() && now != self.target.before()
    }

    /// The name typed, trimmed.
    fn wanted(&self) -> String {
        self.name.with(|n| n.trim().to_owned())
    }

    /// A create whose outcome is unknown: its request ID and the name it
    /// sent. Only that create may go again until the server answers.
    fn unconfirmed_create(&self) -> Option<(Uuid, String)> {
        self.request.with(|r| match r.unconfirmed_op() {
            Some(Edit::Create(id, sent)) => Some((*id, sent.clone())),
            _ => None,
        })
    }

    /// A create whose outcome is unknown, while the name typed differs from
    /// the one it sent: Create would make a second category.
    fn held_create(&self) -> Option<String> {
        self.unconfirmed_create()
            .map(|(_, sent)| sent)
            .filter(|sent| *sent != self.wanted())
    }

    /// What Create sends: a create whose outcome is unknown again, under
    /// its request ID; refused for another name until it is known, as that
    /// could make two categories; else a new create.
    fn create(&self) -> Result<Edit, String> {
        let wanted = self.wanted();
        match self.unconfirmed_create() {
            Some((id, sent)) if sent == wanted => Ok(Edit::Create(id, sent)),
            Some((_, sent)) => Err(held_note(&sent)),
            None => Ok(Edit::Create(Uuid::new_v4(), wanted)),
        }
    }

    /// The editor as its page shows it.
    fn view(&self) -> CategoryEditor {
        let idle = self.idle();
        let (at, n) = self.place();
        let existing = self.target.existing().is_some();
        let held = self.held_create();
        let unconfirmed = held
            .as_deref()
            .map_or(session::RETRY_SAFE.to_owned(), held_note);
        CategoryEditor {
            title: if existing { "Category" } else { "New Category" }.to_owned(),
            name: self.name.get(),
            action: if existing { "Save" } else { "Create" }.to_owned(),
            can_save: self.changed() && idle && held.is_none(),
            existing,
            can_move_up: idle && at.is_some_and(|at| at > 0),
            can_move_down: idle && at.is_some_and(|at| at + 1 < n),
            idle,
            problem: self.request.with(|r| session::problem(r, &unconfirmed)),
            done: self.done.get(),
        }
    }

    /// Its place in the order, and how many there are.
    fn place(&self) -> (Option<usize>, usize) {
        let ids: Vec<Uuid> = session::bots().with(|b| b.categories.iter().map(|c| c.id).collect());
        let at = self
            .target
            .existing()
            .and_then(|id| ids.iter().position(|c| *c == id));
        (at, ids.len())
    }

    fn send(&self, edit: Edit) -> Result<(), String> {
        let server = session::current()?;
        let client = server.client.clone();
        let (request, done) = (self.request, self.done);
        let leave = edit.leaves();
        session::submit(
            request,
            edit,
            move |edit| async move {
                match edit {
                    Edit::Create(request_id, name) => {
                        client.create_category(request_id, name).await.map(|_| None)
                    }
                    Edit::Rename(id, name) => client.rename_category(id, name).await.map(|_| None),
                    Edit::Reorder(request_id, ids, seen) => client
                        .reorder_categories(request_id, ids, seen)
                        .await
                        .map(Some),
                    Edit::Delete(id) => match client.delete_category(id).await {
                        // Deleted by an earlier try whose answer was lost.
                        Err(err) if err.code() == Some("category_not_found") => Ok(None),
                        result => result.map(|()| None),
                    },
                }
            },
            move |order: Option<Vec<Category>>| {
                // The server's order shows before the buttons unlock, so the
                // next move starts from it.
                if let Some(order) = order {
                    session::bots().update(|b| b.categories = order);
                }
                session::refresh_bots();
                request.try_set(Request::Idle);
                if leave {
                    done.try_set(true);
                }
            },
        );
        Ok(())
    }
}

/// Why Create is held while a create of `sent` may have gone through.
fn held_note(sent: &str) -> String {
    format!("It may have created {sent}. To try again, change the name back to {sent}.")
}

/// A category of the list.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct CategoryRow {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// How many bots it holds ("1 bot", "3 bots").
    pub bots: String,
}

/// A category's editor.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct CategoryEditor {
    /// The page's title: "Category" or "New Category".
    pub title: String,
    /// What the name field holds.
    pub name: String,
    /// The header's button: "Save" or "Create".
    pub action: String,
    /// The header's button can be pressed.
    pub can_save: bool,
    /// It edits a category the server has: Move Up, Move Down and Delete
    /// Category show.
    pub existing: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
    /// No request is under way: Delete Category can be pressed.
    pub idle: bool,
    /// Why the last request did not go through.
    pub problem: Option<String>,
    /// The server took a save or the delete: leave the page.
    pub done: bool,
}

/// What Delete Category asks before it deletes.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DeletePrompt {
    /// "Delete Work?"
    pub title: String,
    /// Where its bots go.
    pub description: String,
}

/// A choice of the category picker.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct CategoryOption {
    /// What `pickCategory` takes; none for Unassigned.
    pub id: Option<String>,
    /// What it says.
    pub label: String,
    /// The bot is in it.
    pub picked: bool,
}

/// The picker that moves a bot into a category.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct CategoryPicker {
    /// Unassigned, then each category in the owner's order.
    pub options: Vec<CategoryOption>,
    /// Why the last move did not go through.
    pub problem: Option<String>,
}

/// A choice of the desktop's Move dialog.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct MoveOption {
    /// What `chooseMove` takes; none for Unassigned.
    pub id: Option<String>,
    /// What it says: the category's name, "(current)" after the bot's own.
    pub label: String,
    /// The one Move would move the bot to.
    pub chosen: bool,
}

/// The desktop's Move dialog, as GPUI's: pick a category, then Move.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct MoveDialog {
    /// "Move Ada".
    pub title: String,
    /// Each category in the owner's order, then Unassigned.
    pub options: Vec<MoveOption>,
    /// Move can be pressed: another place is chosen and no move is out.
    pub can_move: bool,
    /// A move is out.
    pub moving: bool,
    /// Why the last move did not go through.
    pub problem: Option<String>,
    /// The server took the move: close the dialog.
    pub done: bool,
}

/// The Move dialog's choices: the categories in order, then Unassigned,
/// the bot's own marked "(current)".
pub fn move_options(
    categories: &[(Uuid, String)],
    current: Option<Uuid>,
    chosen: Option<Uuid>,
) -> Vec<MoveOption> {
    categories
        .iter()
        .map(|(id, name)| (Some(*id), name.clone()))
        .chain(std::iter::once((None, "Unassigned".to_owned())))
        .map(|(id, label)| MoveOption {
            id: id.map(|id| id.to_string()),
            label: if id == current {
                format!("{label} (current)")
            } else {
                label
            },
            chosen: id == chosen,
        })
        .collect()
}

/// A bot's category picker.
#[derive(Clone)]
struct Picker {
    bot: Uuid,
    request: Signal<Request<Option<Uuid>>>,
    /// The Move dialog's choice; none until the owner picks one, which
    /// leaves the bot where it is.
    choice: Signal<Option<Option<Uuid>>>,
    /// The server took the Move dialog's move.
    done: Signal<bool>,
}

impl Picker {
    fn current(&self) -> Option<Uuid> {
        session::bots().with(|bots| category_of(bots, self.bot))
    }

    /// Where Move would move the bot: the place chosen while the server
    /// still has it, else where the bot is.
    fn chosen(&self) -> Option<Uuid> {
        match self.choice.get() {
            Some(Some(id)) if categories().iter().any(|c| c.id == id) => Some(id),
            Some(Some(_)) => self.current(),
            Some(None) => None,
            None => self.current(),
        }
    }

    /// Moves the bot to `category`; `done`, if any, is set once the server
    /// took it.
    fn send(&self, category: Option<Uuid>, done: Option<Signal<bool>>) -> Result<(), String> {
        let client = session::current()?.client.clone();
        let (bot, request) = (self.bot, self.request);
        session::submit(
            request,
            category,
            move |category| client.set_category(bot, category),
            move |saved| {
                session::update_bot(saved);
                request.try_set(Request::Idle);
                if let Some(done) = done {
                    done.try_set(true);
                }
            },
        );
        Ok(())
    }
}

/// Categories for TSX: the list, an editor per page and a bot's picker.
/// Open an editor or a picker when its page shows, read its state and call
/// its actions with its id, and close it when the page goes.
#[module]
pub struct Categories;

#[module]
impl Categories {
    /// The categories in the owner's order, live.
    pub fn list(_cx: &mut ModuleCx) -> Memo<Vec<CategoryRow>> {
        computed(|| {
            categories()
                .into_iter()
                .map(|c| CategoryRow {
                    id: c.id.to_string(),
                    bots: bots_label(count(Some(c.id))),
                    name: c.name,
                })
                .collect()
        })
    }

    /// Opens an editor on `category`, or New Category's with none; its id.
    pub fn open_editor(category: Option<String>, _cx: &mut ModuleCx) -> Result<u32, String> {
        let target = match category {
            None => Target::New,
            Some(id) => {
                let id = parse_id(&id, "category")?;
                let before = categories()
                    .into_iter()
                    .find(|c| c.id == id)
                    .map(|c| c.name)
                    .unwrap_or_default();
                Target::Existing { id, before }
            }
        };
        Ok(forms::open(move || Editor {
            name: signal(target.before().to_owned()),
            target,
            request: signal(Request::Idle),
            done: signal(false),
        }))
    }

    /// The editor's state, live.
    pub fn editor(form: u32, _cx: &mut ModuleCx) -> Result<Memo<CategoryEditor>, String> {
        forms::state::<Editor, _>(form, Editor::view)
    }

    /// The owner typed in the editor's name field.
    pub fn set_editor_name(form: u32, name: String, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<Editor>(form)?.name.set(name);
        Ok(())
    }

    /// Creates the category or renames it; `done` says when the server
    /// took it. While a create's outcome is unknown, Create resends it
    /// under its request ID and refuses another name. A rename sets the
    /// name typed, so resending it, or another, is safe.
    pub fn save_category(form: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        let e = forms::get::<Editor>(form)?;
        if !untracked(|| e.changed()) {
            return Ok(());
        }
        let edit = match &e.target {
            Target::New => untracked(|| e.create())?,
            Target::Existing { id, .. } => Edit::Rename(*id, untracked(|| e.wanted())),
        };
        e.send(edit)
    }

    /// Moves the category up (`-1`) or down (`1`) the order. A move whose
    /// answer was lost goes again as it was, not as a second move from the
    /// order shown now.
    pub fn move_category(form: u32, by: f64, _cx: &mut ModuleCx) -> Result<(), String> {
        let e = forms::get::<Editor>(form)?;
        let Some(id) = e.target.existing() else {
            return Err("New Category has no place to move yet.".to_owned());
        };
        let unconfirmed = e.request.with_untracked(|r| match r.unconfirmed_op() {
            Some(op @ Edit::Reorder(..)) => Some(op.clone()),
            _ => None,
        });
        if let Some(op) = unconfirmed {
            return e.send(op);
        }
        let seen: Vec<Uuid> = untracked(categories).iter().map(|c| c.id).collect();
        match reordered(&seen, id, by as isize) {
            Some(ids) => e.send(Edit::Reorder(Uuid::new_v4(), ids, seen)),
            None => Ok(()),
        }
    }

    /// What Delete Category asks first.
    pub fn delete_prompt(form: u32, _cx: &mut ModuleCx) -> Result<DeletePrompt, String> {
        let e = forms::get::<Editor>(form)?;
        let id = e.target.deletable()?;
        let label = untracked(categories)
            .into_iter()
            .find(|c| c.id == id)
            .map(|c| c.name)
            .unwrap_or_default();
        Ok(DeletePrompt {
            title: format!("Delete {label}?"),
            description: delete_description(untracked(|| count(Some(id)))),
        })
    }

    /// Deletes the category; its bots move to Unassigned. Confirm first.
    pub fn delete_category(form: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        let e = forms::get::<Editor>(form)?;
        let id = e.target.deletable()?;
        e.send(Edit::Delete(id))
    }

    /// Opens `bot`'s category picker; its id.
    pub fn open_picker(bot: String, _cx: &mut ModuleCx) -> Result<u32, String> {
        let bot = parse_id(&bot, "bot")?;
        Ok(forms::open(move || Picker {
            bot,
            request: signal(Request::Idle),
            choice: signal(None),
            done: signal(false),
        }))
    }

    /// The picker's state, live.
    pub fn picker(form: u32, _cx: &mut ModuleCx) -> Result<Memo<CategoryPicker>, String> {
        forms::state::<Picker, _>(form, |p| {
            let current = p.current();
            CategoryPicker {
                options: std::iter::once((None, "Unassigned".to_owned()))
                    .chain(categories().into_iter().map(|c| (Some(c.id), c.name)))
                    .map(|(id, label)| CategoryOption {
                        id: id.map(|id: Uuid| id.to_string()),
                        label,
                        picked: current == id,
                    })
                    .collect(),
                problem: p.request.with(|r| session::problem(r, session::RETRY_SAFE)),
            }
        })
    }

    /// Moves the bot into `category`, or out to Unassigned with none.
    pub fn pick_category(
        form: u32,
        category: Option<String>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let p = forms::get::<Picker>(form)?;
        let category = category.map(|id| parse_id(&id, "category")).transpose()?;
        if untracked(|| p.current()) == category {
            return Ok(());
        }
        p.send(category, None)
    }

    /// The desktop's Move dialog on the picker, live.
    pub fn mover(form: u32, _cx: &mut ModuleCx) -> Result<Memo<MoveDialog>, String> {
        forms::state::<Picker, _>(form, |p| {
            let named: Vec<(Uuid, String)> =
                categories().into_iter().map(|c| (c.id, c.name)).collect();
            let name = session::bots().with(|b| {
                b.list
                    .iter()
                    .find(|bot| bot.id == p.bot)
                    .map(|bot| bot.name.clone())
            });
            let (current, chosen) = (p.current(), p.chosen());
            let moving = p.request.with(Request::busy);
            MoveDialog {
                title: format!("Move {}", name.as_deref().unwrap_or("the bot")),
                options: move_options(&named, current, chosen),
                can_move: !moving && chosen != current,
                moving,
                problem: p.request.with(|r| session::problem(r, session::RETRY_SAFE)),
                done: p.done.get(),
            }
        })
    }

    /// Chooses where the Move dialog moves the bot (a `MoveOption`'s id),
    /// or Unassigned with none; nothing moves until `moveBot`.
    pub fn choose_move(
        form: u32,
        category: Option<String>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let p = forms::get::<Picker>(form)?;
        let category = category.map(|id| parse_id(&id, "category")).transpose()?;
        p.choice.set(Some(category));
        Ok(())
    }

    /// Moves the bot where the Move dialog chose; `done` says when the
    /// server took it. Refused while a move is out; a move to where the
    /// bot already is closes the dialog at once.
    pub fn move_bot(form: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        let p = forms::get::<Picker>(form)?;
        if p.request.with_untracked(Request::busy) {
            return Err("The bot is already moving.".to_owned());
        }
        let (current, chosen) = untracked(|| (p.current(), p.chosen()));
        if chosen == current {
            p.done.set(true);
            return Ok(());
        }
        p.send(chosen, Some(p.done))
    }

    /// Closes an editor or a picker, as its page goes. A request it sent
    /// goes on.
    pub fn close(form: u32, _cx: &mut ModuleCx) {
        forms::close(form);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_deletes_say_how_many_bots() {
        assert_eq!(bots_label(0), "0 bots");
        assert_eq!(bots_label(1), "1 bot");
        assert_eq!(bots_label(4), "4 bots");
        assert_eq!(
            delete_description(0),
            "Only the grouping is deleted. It has no bots."
        );
        assert_eq!(
            delete_description(1),
            "Only the grouping is deleted. Its bot moves to Unassigned."
        );
        assert_eq!(
            delete_description(3),
            "Only the grouping is deleted. Its 3 bots move to Unassigned."
        );
    }

    #[test]
    fn saving_or_deleting_leaves_the_editor_and_a_move_stays() {
        let id = Uuid::from_u128(1);
        assert!(Edit::Create(id, "Work".into()).leaves());
        assert!(Edit::Rename(id, "Work".into()).leaves());
        assert!(Edit::Delete(id).leaves());
        assert!(!Edit::Reorder(id, vec![], vec![]).leaves());
    }

    #[test]
    fn only_an_existing_category_can_be_deleted() {
        let id = Uuid::from_u128(1);
        let existing = Target::Existing {
            id,
            before: "Work".into(),
        };
        assert_eq!(existing.deletable(), Ok(id));
        assert_eq!(
            Target::New.deletable(),
            Err("New Category has nothing to delete.".into())
        );
    }

    /// New Category's editor after a create of "Work" under request 7
    /// went unconfirmed, with `typed` in its field.
    fn unconfirmed_new(typed: &str) -> Editor {
        Editor {
            target: Target::New,
            name: signal(typed.to_owned()),
            request: signal(Request::Unconfirmed {
                op: Edit::Create(Uuid::from_u128(7), "Work".into()),
                error: "timed out".into(),
            }),
            done: signal(false),
        }
    }

    #[test]
    fn an_unconfirmed_create_goes_again_under_its_request_id() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let editor = unconfirmed_new(" Work ");
        assert_eq!(
            editor.create(),
            Ok(Edit::Create(Uuid::from_u128(7), "Work".into()))
        );
        let view = editor.view();
        assert!(view.can_save);
        assert_eq!(
            view.problem.as_deref(),
            Some("timed out It may have gone through; trying again is safe.")
        );
    }

    #[test]
    fn an_unconfirmed_create_refuses_another_name() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let editor = unconfirmed_new("Team");
        let held = "It may have created Work. To try again, change the name back to Work.";
        assert_eq!(editor.create(), Err(held.to_owned()));
        let view = editor.view();
        assert!(!view.can_save);
        assert_eq!(
            view.problem.as_deref(),
            Some("timed out It may have created Work. To try again, change the name back to Work.")
        );
    }

    #[test]
    fn the_move_dialog_lists_categories_then_unassigned_and_marks_the_current() {
        let [a, b] = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let named = [(a, "Work".to_owned()), (b, "Home".to_owned())];
        assert_eq!(
            move_options(&named, Some(a), None),
            vec![
                MoveOption {
                    id: Some(a.to_string()),
                    label: "Work (current)".into(),
                    chosen: false
                },
                MoveOption {
                    id: Some(b.to_string()),
                    label: "Home".into(),
                    chosen: false
                },
                MoveOption {
                    id: None,
                    label: "Unassigned".into(),
                    chosen: true
                },
            ]
        );
    }

    #[test]
    fn a_move_goes_where_the_owner_chose_while_that_category_exists() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let at = chrono::DateTime::UNIX_EPOCH;
        let work = Category {
            id: Uuid::from_u128(1),
            name: "Work".into(),
            position: None,
            created_at: at,
            updated_at: at,
        };
        session::bots().update(|b| b.categories = vec![work]);
        let picker = Picker {
            bot: Uuid::from_u128(9),
            request: signal(Request::Idle),
            choice: signal(None),
            done: signal(false),
        };
        assert_eq!(picker.chosen(), None, "unchosen: where the bot is");
        picker.choice.set(Some(Some(Uuid::from_u128(1))));
        assert_eq!(picker.chosen(), Some(Uuid::from_u128(1)));
        // Deleted meanwhile: Move would leave the bot where it is.
        session::bots().update(|b| b.categories.clear());
        assert_eq!(picker.chosen(), None);
    }

    #[test]
    fn a_move_stays_within_the_order() {
        let [a, b, c] = [Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3)];
        let seen = [a, b, c];
        assert_eq!(reordered(&seen, b, -1), Some(vec![b, a, c]));
        assert_eq!(reordered(&seen, b, 1), Some(vec![a, c, b]));
        assert_eq!(reordered(&seen, a, -1), None, "already first");
        assert_eq!(reordered(&seen, c, 1), None, "already last");
        assert_eq!(reordered(&seen, Uuid::from_u128(9), 1), None, "gone");
    }
}
