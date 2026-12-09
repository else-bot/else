//! Categories for TSX. They group the bot list, as the desktop's sidebar
//! does: the list of them, an editor that creates one or renames, moves or
//! deletes it, and the picker that moves a bot into one. The server keeps
//! them and their order for every device; the bot list follows its live
//! updates.

use else_client::request::Request;
use else_wire::bots::Category;
use nsh_core::prelude::*;
use uuid::Uuid;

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
        let now = self.name.with(|n| n.trim().to_owned());
        !now.is_empty() && now != self.target.before()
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

/// A bot's category picker.
#[derive(Clone)]
struct Picker {
    bot: Uuid,
    request: Signal<Request<Option<Uuid>>>,
}

impl Picker {
    fn current(&self) -> Option<Uuid> {
        let bot = self.bot;
        session::bots().with(|b| {
            b.list
                .iter()
                .find(|it| it.id == bot)
                .and_then(|it| else_client::layout::known_category(&b.categories, it.category_id))
        })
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
        forms::state::<Editor, _>(form, |e| {
            let idle = e.idle();
            let (at, n) = e.place();
            let existing = e.target.existing().is_some();
            CategoryEditor {
                title: if existing { "Category" } else { "New Category" }.to_owned(),
                name: e.name.get(),
                action: if existing { "Save" } else { "Create" }.to_owned(),
                can_save: e.changed() && idle,
                existing,
                can_move_up: idle && at.is_some_and(|at| at > 0),
                can_move_down: idle && at.is_some_and(|at| at + 1 < n),
                idle,
                problem: e.request.with(|r| session::problem(r, session::RETRY_SAFE)),
                done: e.done.get(),
            }
        })
    }

    /// The owner typed in the editor's name field.
    pub fn set_editor_name(form: u32, name: String, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<Editor>(form)?.name.set(name);
        Ok(())
    }

    /// Creates the category or renames it; `done` says when the server
    /// took it. The same name again resends a create whose outcome is
    /// unknown.
    pub fn save_category(form: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        let e = forms::get::<Editor>(form)?;
        if !untracked(|| e.changed()) {
            return Ok(());
        }
        let wanted = e.name.with_untracked(|n| n.trim().to_owned());
        match &e.target {
            Target::New => {
                let request_id = e.request.with_untracked(|r| match r.unconfirmed_op() {
                    Some(Edit::Create(id, unsent)) if *unsent == wanted => *id,
                    _ => Uuid::new_v4(),
                });
                e.send(Edit::Create(request_id, wanted))
            }
            Target::Existing { id, .. } => e.send(Edit::Rename(*id, wanted)),
        }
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
        let client = session::current()?.client.clone();
        let (bot, request) = (p.bot, p.request);
        session::submit(
            request,
            category,
            move |category| client.set_category(bot, category),
            move |saved| {
                session::update_bot(saved);
                request.try_set(Request::Idle);
            },
        );
        Ok(())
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
