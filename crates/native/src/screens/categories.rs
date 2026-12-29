//! Categories for TSX. They group the bot list, as the desktop's sidebar
//! does: the list of them, an editor that creates one or renames, moves or
//! deletes it, and the picker that moves a bot into one. The server keeps
//! them and their order for every device; the bot list follows its live
//! updates.

use std::collections::BTreeSet;
use std::sync::Arc;

use else_client::request::Request;
use else_wire::bots::{Bot, Category};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::details::category_of;
use crate::api::Client;
use crate::forms;
use crate::ids::parse_id;
use crate::session;
use crate::tsx::wire_name;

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

/// How many places `id` moves to take `target`'s place in `seen`: below
/// it when it came from above, else above it.
pub fn places_onto(seen: &[Uuid], id: Uuid, target: Uuid) -> isize {
    let at = |c| seen.iter().position(|s| *s == c);
    match (at(id), at(target)) {
        (Some(from), Some(to)) => to as isize - from as isize,
        _ => 0,
    }
}

/// What the editor asks of the server. Only Create needs no category:
/// the others name the one the editor opened on.
#[derive(Debug, Clone, PartialEq)]
enum Edit {
    /// Under its request ID, so a resend creates it once, then adds the
    /// bots picked to it.
    Create(Uuid, String, Vec<Uuid>),
    /// Adds the bots a create could not add to its new category: the
    /// category, its name, and those bots. Moving a bot again is safe.
    Assign(Uuid, String, Vec<Uuid>),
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

/// What a create or an assign left: the category made, and the bots it
/// could not add, with why the first failed.
#[derive(Debug, Clone, PartialEq)]
struct Made {
    category: Uuid,
    name: String,
    failed: Vec<Uuid>,
    error: Option<String>,
}

/// Why `failed` of `total` bots were not added to `name`.
pub fn adding_note(name: &str, failed: usize, total: usize, error: &str) -> String {
    format!(
        "Created \"{name}\", but {failed} of {total} bots could not be added: {error} Retry adds only those bots."
    )
}

/// Moves `bots` into `category`, four at a time; the bots it could not
/// move, with why the first failed.
async fn assign(
    client: &Arc<Client>,
    category: Uuid,
    bots: &[Uuid],
) -> (Vec<Uuid>, Option<String>) {
    let mut failed = Vec::new();
    let mut error = None;
    for chunk in bots.chunks(4) {
        let moves = chunk.iter().map(|&bot| {
            let client = client.clone();
            async move { (bot, client.set_category(bot, Some(category)).await) }
        });
        for (bot, result) in futures_util::future::join_all(moves).await {
            match result {
                Ok(saved) => session::update_bot(saved),
                Err(err) => {
                    error.get_or_insert_with(|| session::redact_keys(err.to_string()));
                    failed.push(bot);
                }
            }
        }
    }
    (failed, error)
}

/// Which bots New Category's picker lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum BotFilter {
    #[default]
    All,
    Unassigned,
}

/// New Category's bot picker: what is searched, the filter, and the bots
/// picked to add.
#[derive(Clone, Copy)]
struct Picks {
    search: Signal<String>,
    filter: Signal<BotFilter>,
    picked: Signal<BTreeSet<Uuid>>,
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
    /// New Category's bots to add.
    picks: Picks,
    /// A create that made the category but could not add every bot:
    /// Create then adds only those.
    made: Signal<Option<Made>>,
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
            Some(Edit::Create(id, sent, _)) => Some((*id, sent.clone())),
            _ => None,
        })
    }

    /// The name and the bots are fixed: a create is out, its outcome is
    /// unknown, or it made the category and some bots are left to add.
    fn locked(&self) -> bool {
        self.request.with(|r| {
            r.busy()
                || matches!(
                    r.unconfirmed_op(),
                    Some(Edit::Create(..) | Edit::Assign(..))
                )
        }) || self.made.with(Option::is_some)
    }

    /// The bots a save adds: those a create left out, those an unknown
    /// create sent, else those picked, while active and not the main bot.
    fn bot_ids(&self) -> Vec<Uuid> {
        if let Some(made) = self.made.get() {
            return made.failed;
        }
        let sent = self.request.with(|r| match r.unconfirmed_op() {
            Some(Edit::Create(_, _, bots)) => Some(bots.clone()),
            _ => None,
        });
        if let Some(bots) = sent {
            return bots;
        }
        let picked = self.picks.picked.get();
        session::bots().with(|b| {
            b.list
                .iter()
                .filter(|bot| bot.is_active() && picked.contains(&bot.id))
                .filter(|bot| Some(bot.id) != b.default_bot_id)
                .map(|bot| bot.id)
                .collect()
        })
    }

    /// A create whose outcome is unknown, while the name typed differs from
    /// the one it sent: Create would make a second category.
    fn held_create(&self) -> Option<String> {
        self.unconfirmed_create()
            .map(|(_, sent)| sent)
            .filter(|sent| *sent != self.wanted())
    }

    /// What Create sends: the bots a create left out, to its category; a
    /// create whose outcome is unknown again, under its request ID, with
    /// the bots it sent; refused for another name until it is known, as
    /// that could make two categories; else a new create.
    fn create(&self) -> Result<Edit, String> {
        if let Some(made) = self.made.get() {
            return Ok(Edit::Assign(made.category, made.name, made.failed));
        }
        let wanted = self.wanted();
        let sent = self.request.with(|r| match r.unconfirmed_op() {
            Some(op @ Edit::Create(..)) => Some(op.clone()),
            _ => None,
        });
        match sent {
            Some(Edit::Create(id, name, bots)) if name == wanted => {
                Ok(Edit::Create(id, name, bots))
            }
            Some(Edit::Create(_, name, _)) => Err(held_note(&name)),
            _ => Ok(Edit::Create(Uuid::new_v4(), wanted, self.bot_ids())),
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
        let made = self.made.get();
        let problem = self
            .request
            .with(|r| session::problem(r, &unconfirmed))
            .or_else(|| {
                made.as_ref().map(|m| {
                    let total = self.picks.picked.with(BTreeSet::len).max(m.failed.len());
                    adding_note(
                        &m.name,
                        m.failed.len(),
                        total,
                        m.error.as_deref().unwrap_or(""),
                    )
                })
            });
        let unconfirmed = self.unconfirmed_create().is_some();
        CategoryEditor {
            title: if existing { "Category" } else { "New Category" }.to_owned(),
            name: self.name.get(),
            action: if existing { "Save" } else { "Create" }.to_owned(),
            can_save: idle
                && held.is_none()
                && (made.is_some()
                    || (existing && self.changed())
                    || (!existing && !self.wanted().is_empty())),
            existing,
            can_move_up: idle && at.is_some_and(|at| at > 0),
            can_move_down: idle && at.is_some_and(|at| at + 1 < n),
            idle,
            problem,
            locked: self.locked(),
            stage: match (&made, unconfirmed) {
                (Some(_), _) => CreateStage::Adding,
                (None, true) => CreateStage::InDoubt,
                (None, false) => CreateStage::Draft,
            },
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
        let made = self.made;
        session::submit(
            request,
            edit,
            move |edit| async move {
                match edit {
                    Edit::Create(request_id, name, bots) => {
                        let category = client.clone().create_category(request_id, name).await?;
                        let (failed, error) = assign(&client, category.id, &bots).await;
                        Ok(Answer::Made(Made {
                            category: category.id,
                            name: category.name,
                            failed,
                            error,
                        }))
                    }
                    Edit::Assign(category, name, bots) => {
                        let (failed, error) = assign(&client, category, &bots).await;
                        Ok(Answer::Made(Made {
                            category,
                            name,
                            failed,
                            error,
                        }))
                    }
                    Edit::Rename(id, name) => {
                        client.rename_category(id, name).await.map(|_| Answer::Done)
                    }
                    Edit::Reorder(request_id, ids, seen) => client
                        .reorder_categories(request_id, ids, seen)
                        .await
                        .map(Answer::Order),
                    Edit::Delete(id) => match client.delete_category(id).await {
                        // Deleted by an earlier try whose answer was lost.
                        Err(err) if err.code() == Some("category_not_found") => Ok(Answer::Done),
                        result => result.map(|()| Answer::Done),
                    },
                }
            },
            move |answer: Answer| {
                session::refresh_bots();
                request.try_set(Request::Idle);
                match answer {
                    // Some bots were left out: the editor stays on them.
                    Answer::Made(m) if !m.failed.is_empty() => {
                        made.try_set(Some(m));
                    }
                    Answer::Made(_) | Answer::Done => {
                        made.try_set(None);
                        if leave {
                            done.try_set(true);
                        }
                    }
                    // The server's order shows before the buttons unlock,
                    // so the next move starts from it.
                    Answer::Order(order) => {
                        session::bots().update(|b| b.categories = order);
                    }
                }
            },
        );
        Ok(())
    }
}

/// What the server answered an editor's request.
enum Answer {
    Done,
    Order(Vec<Category>),
    Made(Made),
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
    /// The name and the bots picked cannot change: a create is out, its
    /// outcome is unknown, or bots are left to add.
    pub locked: bool,
    /// Where New Category's create stands.
    pub stage: CreateStage,
    /// The server took a save or the delete: leave the page.
    pub done: bool,
}

/// Where New Category's create stands, for its button.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum CreateStage {
    /// Nothing sent, or the server refused it: "Create category".
    #[default]
    Draft,
    /// It may have made the category: "Retry create" sends it again.
    InDoubt,
    /// It made the category but some bots are left: "Retry adding bots".
    Adding,
}

/// A bot of New Category's picker.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BotPick {
    pub id: String,
    pub name: String,
    /// Its avatar, as the server names it.
    pub shape: String,
    pub color: String,
    /// "In Work", "Unassigned", or why it cannot be picked.
    pub subtitle: String,
    /// What screen readers say: "Ada, Work".
    pub label: String,
    pub picked: bool,
    /// It can be picked: not the main bot, and the picks are not locked.
    pub enabled: bool,
}

/// New Category's bot picker.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BotPicker {
    /// The bots the search and the filter show.
    pub bots: Vec<BotPick>,
    /// The bots picked, for the sidebar preview.
    pub picked: Vec<BotPick>,
    /// "No bots selected", "1 bot selected", "3 bots selected".
    pub count: String,
    /// The filter's labels: "All bots 5", "Unassigned 2".
    pub all_label: String,
    pub unassigned_label: String,
    pub filter: BotFilter,
    pub search: String,
    /// "Select shown" or "Deselect shown"; none when nothing shown can be
    /// picked.
    pub select_shown: Option<String>,
    /// Why the list is empty.
    pub empty: Option<String>,
    /// Which picked bots leave another category: "Ada will move from Work
    /// into this category."
    pub moves: Option<String>,
}

/// "No bots selected", "1 bot selected", "3 bots selected".
pub fn selected_label(n: usize) -> String {
    match n {
        0 => "No bots selected".to_owned(),
        1 => "1 bot selected".to_owned(),
        n => format!("{n} bots selected"),
    }
}

/// Which bots matching `query` (lowercase) the filter shows: by name, or
/// by the category they are in ("Unassigned" too).
fn shown(bot: &Bot, category: Option<&str>, filter: BotFilter, query: &str) -> bool {
    (filter == BotFilter::All || category.is_none())
        && (bot.name.to_lowercase().contains(query)
            || category
                .unwrap_or("Unassigned")
                .to_lowercase()
                .contains(query))
}

/// What leaving other categories says: "Ada will move from Work into this
/// category.", "3 bots will move from Home, Work into this category.".
pub fn moves_note(moving: &[(&str, &str)]) -> Option<String> {
    let subject = match moving {
        [] => return None,
        [(name, _)] => format!("{name} will move"),
        many => format!("{} bots will move", many.len()),
    };
    let mut from: Vec<&str> = moving.iter().map(|(_, category)| *category).collect();
    from.sort_unstable();
    from.dedup();
    Some(format!(
        "{subject} from {} into this category.",
        from.join(", ")
    ))
}

impl Editor {
    fn picker(&self) -> BotPicker {
        let query = self.picks.search.with(|q| q.trim().to_lowercase());
        let filter = self.picks.filter.get();
        let locked = self.locked();
        let picked: BTreeSet<Uuid> = if locked {
            self.bot_ids().into_iter().collect()
        } else {
            self.picks.picked.get()
        };
        session::bots().with(|b| {
            let category = |bot: &Bot| {
                else_client::layout::known_category(&b.categories, bot.category_id)
                    .and_then(|id| b.categories.iter().find(|c| c.id == id))
                    .map(|c| c.name.as_str())
            };
            let active: Vec<&Bot> = b.list.iter().filter(|bot| bot.is_active()).collect();
            let row = |bot: &Bot| {
                let main = Some(bot.id) == b.default_bot_id;
                let place = category(bot);
                BotPick {
                    id: bot.id.to_string(),
                    name: bot.name.clone(),
                    shape: wire_name(&bot.avatar.shape),
                    color: wire_name(&bot.avatar.color),
                    subtitle: if main {
                        "Main assistant stays pinned".to_owned()
                    } else {
                        place.map_or_else(|| "Unassigned".to_owned(), |name| format!("In {name}"))
                    },
                    label: format!("{}, {}", bot.name, place.unwrap_or("Unassigned")),
                    picked: picked.contains(&bot.id),
                    enabled: !main && !locked,
                }
            };
            let bots: Vec<BotPick> = active
                .iter()
                .filter(|bot| shown(bot, category(bot), filter, &query))
                .map(|bot| row(bot))
                .collect();
            let chosen: Vec<&Bot> = active
                .iter()
                .copied()
                .filter(|bot| picked.contains(&bot.id))
                .collect();
            let pickable: Vec<&BotPick> = bots.iter().filter(|bot| bot.enabled).collect();
            let select_shown = (!pickable.is_empty()).then(|| {
                if pickable.iter().all(|bot| bot.picked) {
                    "Deselect shown"
                } else {
                    "Select shown"
                }
                .to_owned()
            });
            let moving: Vec<(&str, &str)> = chosen
                .iter()
                .filter_map(|bot| category(bot).map(|c| (bot.name.as_str(), c)))
                .collect();
            BotPicker {
                empty: bots.is_empty().then(|| {
                    if active.is_empty() {
                        "No bots yet. You can add them later."
                    } else {
                        "No bots found. Try another search or filter."
                    }
                    .to_owned()
                }),
                count: selected_label(chosen.len()),
                picked: chosen.iter().map(|bot| row(bot)).collect(),
                all_label: format!("All bots {}", active.len()),
                unassigned_label: format!(
                    "Unassigned {}",
                    active.iter().filter(|bot| category(bot).is_none()).count()
                ),
                filter,
                search: self.picks.search.get(),
                select_shown,
                moves: if locked { None } else { moves_note(&moving) },
                bots,
            }
        })
    }
}

/// What Delete Category asks before it deletes.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DeletePrompt {
    /// "Delete Work?"
    pub title: String,
    /// Where its bots go.
    pub description: String,
    /// What the desktop's confirmation says: what changes, what stays saved.
    pub confirmation: String,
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
            picks: Picks {
                search: signal(String::new()),
                filter: signal(BotFilter::All),
                picked: signal(BTreeSet::new()),
            },
            made: signal(None),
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

    /// New Category's bot picker, live.
    pub fn bot_picker(form: u32, _cx: &mut ModuleCx) -> Result<Memo<BotPicker>, String> {
        forms::state::<Editor, _>(form, Editor::picker)
    }

    /// The owner typed in the picker's search field.
    pub fn search_bots(form: u32, query: String, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<Editor>(form)?.picks.search.set(query);
        Ok(())
    }

    /// Shows all bots or only the unassigned ones.
    pub fn filter_bots(form: u32, filter: BotFilter, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<Editor>(form)?.picks.filter.set(filter);
        Ok(())
    }

    /// Picks `bot` to add, or unpicks it; refused while the picks are
    /// locked, and for the main bot, which stays pinned.
    pub fn toggle_bot(form: u32, bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let e = forms::get::<Editor>(form)?;
        let bot = parse_id(&bot, "bot")?;
        if untracked(|| e.locked()) {
            return Err("The bots cannot change while the category is being created.".to_owned());
        }
        if session::bots().with_untracked(|b| b.default_bot_id == Some(bot)) {
            return Err("The main assistant stays pinned.".to_owned());
        }
        e.picks.picked.update(|picked| {
            if !picked.remove(&bot) {
                picked.insert(bot);
            }
        });
        Ok(())
    }

    /// Picks every bot shown that can be picked, or unpicks them when all
    /// already are.
    pub fn select_shown(form: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        let e = forms::get::<Editor>(form)?;
        let view = untracked(|| e.picker());
        if untracked(|| e.locked()) {
            return Err("The bots cannot change while the category is being created.".to_owned());
        }
        let shown: Vec<Uuid> = view
            .bots
            .iter()
            .filter(|bot| bot.enabled)
            .filter_map(|bot| bot.id.parse().ok())
            .collect();
        let all = view
            .bots
            .iter()
            .filter(|bot| bot.enabled)
            .all(|bot| bot.picked);
        e.picks.picked.update(|picked| {
            for id in shown {
                if all {
                    picked.remove(&id);
                } else {
                    picked.insert(id);
                }
            }
        });
        Ok(())
    }

    /// Creates the category or renames it; `done` says when the server
    /// took it. While a create's outcome is unknown, Create resends it
    /// under its request ID and refuses another name. A rename sets the
    /// name typed, so resending it, or another, is safe.
    pub fn save_category(form: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        let e = forms::get::<Editor>(form)?;
        if !untracked(|| e.view().can_save) {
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

    /// Moves category `dragged` into `target`'s place, as a drag dropped
    /// on its header does; rejects with why the server refused, as when
    /// the order changed meanwhile.
    pub async fn move_category_onto(dragged: String, target: String) -> Result<(), String> {
        let dragged = parse_id(&dragged, "category")?;
        let target = parse_id(&target, "category")?;
        let seen: Vec<Uuid> = categories().iter().map(|c| c.id).collect();
        let Some(ids) = reordered(&seen, dragged, places_onto(&seen, dragged, target)) else {
            return Ok(());
        };
        let client = session::current()?.client.clone();
        let result = client.reorder_categories(Uuid::new_v4(), ids, seen).await;
        session::refresh_bots();
        let order = result.map_err(|err| session::redact_keys(err.to_string()))?;
        session::bots().update(|b| b.categories = order);
        Ok(())
    }

    /// Moves `bot` into `category`, or out to Unassigned with none (or
    /// ""), as a drag dropped on a category or the Move to menu does;
    /// rejects with why the server refused. Moving it again is safe.
    pub async fn move_bot_to(bot: String, category: Option<String>) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let category = category
            .filter(|id| !id.is_empty())
            .map(|id| parse_id(&id, "category"))
            .transpose()?;
        let client = session::current()?.client.clone();
        let saved = client
            .set_category(bot, category)
            .await
            .map_err(|err| session::redact_keys(err.to_string()))?;
        session::update_bot(saved);
        Ok(())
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
        let moved = untracked(|| count(Some(id)));
        Ok(DeletePrompt {
            title: format!("Delete {label}?"),
            description: delete_description(moved),
            confirmation: super::details::delete_confirmation("category", moved)?,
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
        assert!(Edit::Create(id, "Work".into(), vec![]).leaves());
        assert!(Edit::Assign(id, "Work".into(), vec![]).leaves());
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
                op: Edit::Create(Uuid::from_u128(7), "Work".into(), vec![Uuid::from_u128(3)]),
                error: "timed out".into(),
            }),
            done: signal(false),
            picks: Picks {
                search: signal(String::new()),
                filter: signal(BotFilter::All),
                picked: signal(BTreeSet::from([Uuid::from_u128(4)])),
            },
            made: signal(None),
        }
    }

    #[test]
    fn an_unconfirmed_create_goes_again_under_its_request_id() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let editor = unconfirmed_new(" Work ");
        assert_eq!(
            editor.create(),
            Ok(Edit::Create(
                Uuid::from_u128(7),
                "Work".into(),
                vec![Uuid::from_u128(3)]
            )),
            "the same request with the bots it sent, not those picked since"
        );
        assert!(editor.locked());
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
    fn a_create_that_left_bots_out_adds_only_those_on_retry() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let editor = unconfirmed_new("Work");
        let category = Uuid::from_u128(8);
        editor.request.set(Request::Idle);
        editor.made.set(Some(Made {
            category,
            name: "Work".into(),
            failed: vec![Uuid::from_u128(3)],
            error: Some("internal.".into()),
        }));
        assert_eq!(
            editor.create(),
            Ok(Edit::Assign(
                category,
                "Work".into(),
                vec![Uuid::from_u128(3)]
            ))
        );
        assert!(editor.locked());
        let view = editor.view();
        assert_eq!(view.stage, CreateStage::Adding);
        assert!(view.can_save);
        assert_eq!(
            view.problem.as_deref(),
            Some(
                "Created \"Work\", but 1 of 1 bots could not be added: internal. Retry adds only those bots."
            )
        );
    }

    #[test]
    fn a_refused_create_unlocks_the_picks_for_a_new_request() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let editor = unconfirmed_new("Team");
        editor
            .request
            .set(Request::Failed("duplicate_category.".into()));
        assert!(!editor.locked());
        assert_eq!(editor.view().stage, CreateStage::Draft);
        match editor.create() {
            Ok(Edit::Create(id, name, _)) => {
                assert_ne!(id, Uuid::from_u128(7), "a new request");
                assert_eq!(name, "Team");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_bot_picker_counts_and_says_which_bots_move() {
        assert_eq!(selected_label(0), "No bots selected");
        assert_eq!(selected_label(1), "1 bot selected");
        assert_eq!(selected_label(3), "3 bots selected");
        assert_eq!(moves_note(&[]), None);
        assert_eq!(
            moves_note(&[("Ada", "Work")]).as_deref(),
            Some("Ada will move from Work into this category.")
        );
        assert_eq!(
            moves_note(&[("Ada", "Work"), ("Bea", "Home"), ("Cy", "Work")]).as_deref(),
            Some("3 bots will move from Home, Work into this category.")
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
        let onto = |id, target| reordered(&seen, id, places_onto(&seen, id, target));
        assert_eq!(onto(a, c), Some(vec![b, c, a]), "from above it lands below");
        assert_eq!(onto(c, a), Some(vec![c, a, b]), "from below it lands above");
        assert_eq!(onto(b, b), None);
    }
}
