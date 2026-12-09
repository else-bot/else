//! A bot's details, as the desktop's right panel shows them: the wording
//! of its rows and of its routine and reminder lists, and the `Details`
//! module TSX imports. What watches or wakes the bot is in
//! [`super::automation`].

use std::rc::Rc;

use chrono::{Local, Utc};
use else_client::request::Request;
use else_wire::conversation::BotExtras;
use else_wire::routines::{PausedReason, Routine};
use else_wire::rules::RulesFile;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::model::{ProfileInfo, summary};

use super::automation::{self, Gone, TriggerKind};
use super::bot::{self, OpenBot};
use super::{RequestStatus, problem};
use crate::ids::parse_id;
use crate::scopes::Lease;
use crate::session::{self, Bots, Chat};
use crate::tsx::wire_name;

/// Under the Mute switch, unless the last change failed.
pub const MUTE_NOTE: &str = "A muted bot shows as unread only while it waits on you.";

pub const ROUTINES_EMPTY: &str = "No routines yet. Ask the bot in the chat to do something on a schedule, for example \"every weekday at 9, summarize my unread mail\".";
pub const REMINDERS_EMPTY: &str = "No reminders. Ask the bot to do something once, later, for example \"in 6 hours, check how Scout is doing\".";
pub const WATCHING_EMPTY: &str = "Nothing being watched. Ask the bot to keep an eye on something, for example \"tell me when the build turns green\".";
pub const TRIGGERS_EMPTY: &str = "No triggers yet. Ask the bot to react to something, for example \"wake up when new mail arrives from my accountant\".";

/// An item of a list: its detail lines, a warning line (in orange), and
/// the text it acts on, cut to three lines.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lines {
    pub lines: Vec<String>,
    pub warning: Option<String>,
    pub body: Option<String>,
}

/// The Model row's value: the bot's model in a few words.
pub fn model_detail(info: Option<&ProfileInfo>, failed: bool) -> String {
    match (info, failed) {
        (Some(info), _) => match &info.saved {
            Some(p) if p.own => summary(&info.providers, &p.choice),
            Some(p) => format!("{} (default)", summary(&info.providers, &p.choice)),
            None => "Choose".to_owned(),
        },
        (None, true) => "Couldn't load".to_owned(),
        (None, false) => "Loading…".to_owned(),
    }
}

/// The Rules row's value, and whether there is anything to open.
pub fn rules_detail(file: Option<&RulesFile>, failed: bool) -> (String, bool) {
    match (file, failed) {
        (Some(file), _) => {
            let history = !file.history.is_empty();
            match file.sections.len() {
                0 => ("None yet".to_owned(), history),
                1 => ("1 rule".to_owned(), true),
                n => (format!("{n} rules"), true),
            }
        }
        (None, true) => ("Couldn't load".to_owned(), false),
        (None, false) => ("Loading…".to_owned(), false),
    }
}

/// The category `bot` is in: none for Unassigned, or one the list no
/// longer has.
pub fn category_of(bots: &Bots, bot: Uuid) -> Option<Uuid> {
    bots.list
        .iter()
        .find(|it| it.id == bot)
        .and_then(|it| else_client::layout::known_category(&bots.categories, it.category_id))
}

/// The Category row's value: the bot's category, or "Unassigned".
pub fn category_name(bots: &Bots, bot: Uuid) -> String {
    category_of(bots, bot)
        .and_then(|id| bots.categories.iter().find(|c| c.id == id))
        .map_or_else(|| "Unassigned".to_owned(), |c| c.name.clone())
}

/// The routines on a schedule, in the server's order.
pub fn routines(extras: &BotExtras) -> Vec<&Routine> {
    extras
        .routines
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|r| r.run_at.is_none())
        .collect()
}

/// The reminders, the next due first.
pub fn reminders(extras: &BotExtras) -> Vec<&Routine> {
    let mut due: Vec<&Routine> = extras
        .routines
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|r| r.run_at.is_some())
        .collect();
    due.sort_by_key(|r| (r.run_at, r.id));
    due
}

/// Why a routine without a run yet is off.
pub fn paused(routine: &Routine) -> String {
    match routine.paused_reason {
        Some(PausedReason::Repeated) => format!("Paused after {} failed runs", routine.failed_runs),
        Some(PausedReason::NeedsAction) => "Paused: retrying won't fix the last failure".to_owned(),
        _ => "Paused".to_owned(),
    }
}

/// A routine's or reminder's lines: when it runs, in its own time zone,
/// then its last run, in orange when it needs the owner.
pub fn routine_lines(routine: &Routine) -> Lines {
    let mut lines = vec![routine.schedule()];
    lines.extend(routine.next_run());
    let (last, warning) = match routine.last_run_line() {
        Some((line, true)) => (None, Some(line)),
        Some((line, false)) => (Some(line), None),
        None if !routine.enabled => (None, Some(paused(routine))),
        None => (None, None),
    };
    lines.extend(last);
    Lines {
        lines,
        warning,
        body: Some(routine.prompt.clone()),
    }
}

// ---- What TSX reads ---------------------------------------------------------

/// One item of a details list.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DetailsItem {
    /// Unique in the screen.
    pub key: String,
    pub kind: ItemKind,
    /// What the actions take: the routine's, watcher's, trigger's or
    /// webhook's id; a mail trigger's account.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Detail lines under it.
    pub lines: Vec<String>,
    /// A line in orange: it needs the owner.
    pub warning: Option<String>,
    /// Its task or instructions, cut to three lines.
    pub body: Option<String>,
    /// Its action sheet's title.
    pub sheet_title: String,
    /// A trigger's or webhook's sheet actions; none for a routine, which
    /// opens its page, or a watcher, which is stopped.
    pub trigger: Option<TriggerActions>,
}

/// What a tap on an item opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum ItemKind {
    /// A routine or reminder: its page.
    #[default]
    Routine,
    /// A watcher: a sheet that stops it.
    Watcher,
    /// A trigger or webhook: its sheet (`trigger`).
    Trigger,
}

/// What a trigger's or webhook's action sheet offers.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct TriggerActions {
    /// What `setTrigger` and `deleteTrigger` take with the item's id.
    pub kind: TriggerKind,
    /// It wakes the bot now: the sheet offers Turn Off, else Turn On.
    pub on: bool,
    /// The delete action ("Delete Trigger", "Delete Webhook").
    pub delete_label: String,
    /// What the delete's confirmation says under "Delete <sheet title>?".
    pub delete_note: String,
}

/// One list of the details: its title, then its items or what to ask the
/// bot while it is empty.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DetailsList {
    /// "Routines", "Reminders", "Watching" or "Triggers".
    pub title: String,
    /// What shows with no items.
    pub empty: String,
    pub items: Vec<DetailsItem>,
}

/// A bot's details, as the screen shows them.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DetailsState {
    /// The bot is on the list.
    pub found: bool,
    pub name: String,
    pub avatar_shape: String,
    pub avatar_color: String,
    /// The Model row's value.
    pub model: String,
    /// The Rules row's value.
    pub rules: String,
    /// The Rules row opens the rules.
    pub rules_open: bool,
    /// How many rules changed since the owner last opened them.
    pub rules_fresh: u32,
    /// The Category row's value.
    pub category: String,
    /// The server saved it muted.
    pub muted: bool,
    /// A mute change is under way.
    pub mute_busy: bool,
    /// Under the mute switch: why the last change failed, or what muting
    /// does.
    pub mute_note: String,
    /// The server's main bot, which cannot be deleted.
    pub main: bool,
    /// The bot's delete.
    pub delete: RequestStatus,
    /// The lists: `"loading"`, `"failed"` or `"ready"`.
    pub lists: String,
    /// Why they failed to load.
    pub lists_problem: Option<String>,
    /// A newer page is being fetched after a gap.
    pub stale: bool,
    /// Routines, Reminders, Watching and Triggers.
    pub sections: Vec<DetailsList>,
}

pub(super) fn item(
    key: String,
    kind: ItemKind,
    id: Uuid,
    title: String,
    lines: Lines,
) -> DetailsItem {
    DetailsItem {
        key,
        kind,
        id: id.to_string(),
        sheet_title: title.clone(),
        title,
        lines: lines.lines,
        warning: lines.warning,
        body: lines.body,
        ..DetailsItem::default()
    }
}

fn routine_item(routine: &Routine) -> DetailsItem {
    item(
        format!("routine-{}", routine.id),
        ItemKind::Routine,
        routine.id,
        routine.name.clone(),
        routine_lines(routine),
    )
}

fn sections(extras: &BotExtras) -> Vec<DetailsList> {
    vec![
        DetailsList {
            title: "Routines".into(),
            empty: ROUTINES_EMPTY.into(),
            items: routines(extras).into_iter().map(routine_item).collect(),
        },
        DetailsList {
            title: "Reminders".into(),
            empty: REMINDERS_EMPTY.into(),
            items: reminders(extras).into_iter().map(routine_item).collect(),
        },
        DetailsList {
            title: "Watching".into(),
            empty: WATCHING_EMPTY.into(),
            items: automation::watching(extras, Utc::now(), Local::now().date_naive()),
        },
        DetailsList {
            title: "Triggers".into(),
            empty: TRIGGERS_EMPTY.into(),
            items: automation::triggers(extras),
        },
    ]
}

fn details_state(bot: Uuid, page: &OpenBot) -> DetailsState {
    let mut state = session::bots().with(|bots| {
        let record = bots.list.iter().find(|b| b.id == bot);
        DetailsState {
            found: record.is_some(),
            name: record.map(|b| b.name.clone()).unwrap_or_default(),
            avatar_shape: record
                .map(|b| wire_name(&b.avatar.shape))
                .unwrap_or_default(),
            avatar_color: record
                .map(|b| wire_name(&b.avatar.color))
                .unwrap_or_default(),
            category: category_name(bots, bot),
            muted: record.is_some_and(|b| b.muted),
            main: bots.default_bot_id == Some(bot),
            ..DetailsState::default()
        }
    });
    state.model = page
        .model
        .with(|info| model_detail(info, page.model.with_error(|e| e.is_some())));
    (state.rules, state.rules_open) = page
        .rules
        .with(|file| rules_detail(file, page.rules.with_error(|e| e.is_some())));
    state.rules_fresh = page
        .rules
        .with(|file| file.map_or(0, |file| crate::layout::rules_fresh(bot, file)))
        as u32;
    page.mute.with(|r| {
        state.mute_busy = r.busy();
        state.mute_note = problem(r).unwrap_or_else(|| MUTE_NOTE.to_owned());
    });
    state.delete = page.delete.with(RequestStatus::of);
    let lists = page.chat(|chat| match chat {
        Chat::Loading => ("loading", None, false, Vec::new()),
        Chat::Failed(message) => ("failed", Some(message.clone()), false, Vec::new()),
        Chat::Ready(c) => ("ready", None, false, sections(c.extras())),
        Chat::Recovering(c) => ("ready", None, true, sections(c.extras())),
    });
    let (lists, lists_problem, stale, sections) = lists.unwrap_or((
        "failed",
        Some("This chat is closed.".into()),
        false,
        Vec::new(),
    ));
    state.lists = lists.to_owned();
    state.lists_problem = lists_problem;
    state.stale = stale;
    state.sections = sections;
    state
}

/// A bot's details: its rows, mute and delete, and what watches or wakes
/// it. Open it while a page of the bot shows and close it when the page
/// goes; the pages of one bot share it, and it keeps the bot's chat open
/// for its lists. Its rules (`BotRules`) and routines (`BotRoutines`) are
/// read from it, by the page's lease.
#[module]
pub struct Details;

#[module]
impl Details {
    /// Opens `bot`'s details (and its chat), or shares them when they are
    /// open; the page's lease, to read and close them by.
    pub fn open(bot: String, _cx: &mut ModuleCx) -> Result<Lease, String> {
        bot::open(parse_id(&bot, "bot")?)
    }

    /// Closes the page's `lease`; the last closes the details. A lease
    /// closed already, or from before a switch of servers, closes nothing.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        bot::close(lease);
    }

    /// The details page is on top of the stack, or not: coming back to it
    /// reads the model and rules again, as another device may have changed
    /// them.
    pub fn shown(bot: String, top: bool, _cx: &mut ModuleCx) -> Result<(), String> {
        bot::get(parse_id(&bot, "bot")?)?.on_top.set(top);
        Ok(())
    }

    /// The details `lease` holds, live.
    pub fn state(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<DetailsState>, String> {
        let page = bot::leased(lease)?;
        let bot = page.bot;
        // Weak: the memo reads the bot's data, which may go first.
        let held = Rc::downgrade(page.scope());
        Ok(page.page().run(move || {
            computed(move || {
                held.upgrade()
                    .map(|page| details_state(bot, &page))
                    .unwrap_or_default()
            })
        }))
    }

    /// Mutes or unmutes the bot; the switch shows what the server saved.
    pub fn set_muted(bot: String, muted: bool, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let request = bot::get(bot)?.mute;
        let client = session::current()?.client.clone();
        session::submit(
            request,
            muted,
            move |on| client.set_muted(bot, on),
            move |saved| {
                session::update_bot(saved);
                request.try_set(Request::Idle);
            },
        );
        Ok(())
    }

    /// Deletes the bot, once the owner confirmed: its work stops and it
    /// leaves the list; its history, memory and files are kept. Whether it
    /// was deleted: then close its screens. Else the state says why.
    pub async fn delete_bot(bot: String) -> Result<bool, String> {
        let bot = parse_id(&bot, "bot")?;
        let request = bot::get(bot)?.delete;
        let client = session::current()?.client.clone();
        Ok(session::submit_and_wait(
            request,
            (),
            move |()| client.delete_bot(bot),
            |_| {
                session::refresh_bots();
            },
        )
        .await
        .is_some())
    }

    /// Stops a watcher; rejects with why it failed.
    pub async fn stop_watcher(bot: String, watcher: String) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&watcher, "watcher")?;
        let client = session::current()?.client.clone();
        automation::run(bot, Gone::Done, client.stop_watcher(bot, id)).await
    }

    /// Turns a trigger (its `trigger.kind`, the item's `id`) on or off;
    /// rejects with why it failed. Turning mail back on never grants read
    /// the owner withdrew, nor brings back a trigger deleted meanwhile.
    pub async fn set_trigger(
        bot: String,
        kind: TriggerKind,
        id: String,
        on: bool,
    ) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&id, "trigger")?;
        kind.set(bot, id, on).await
    }

    /// Deletes a trigger or webhook, once the owner confirmed; rejects with
    /// why it failed.
    pub async fn delete_trigger(bot: String, kind: TriggerKind, id: String) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&id, "trigger")?;
        kind.delete(bot, id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn routine(extra: serde_json::Value) -> Routine {
        let mut value = json!({
            "id": Uuid::nil(), "name": "Digest", "prompt": "Summarize my mail",
            "check": null, "cron": "0 9 * * 1-5", "timezone": "UTC",
            "enabled": true, "next_run_at": null, "updated_at": "2026-12-01T09:00:00Z",
            "last_run": null,
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_routine_off_before_its_first_run_says_why_in_orange() {
        let lines = routine_lines(&routine(json!({
            "enabled": false, "paused_reason": "repeated", "failed_runs": 3,
        })));
        assert_eq!(lines.warning.as_deref(), Some("Paused after 3 failed runs"));
        assert_eq!(lines.body.as_deref(), Some("Summarize my mail"));
        let plain = routine_lines(&routine(json!({ "enabled": false })));
        assert_eq!(plain.warning.as_deref(), Some("Paused"));
        assert_eq!(routine_lines(&routine(json!({}))).warning, None);
    }

    #[test]
    fn reminders_list_the_next_due_first_and_routines_keep_their_order() {
        let extras = BotExtras {
            routines: Some(vec![
                routine(json!({ "id": Uuid::from_u128(1), "run_at": "2026-12-09T10:00:00Z" })),
                routine(json!({ "id": Uuid::from_u128(2) })),
                routine(json!({ "id": Uuid::from_u128(3), "run_at": "2026-12-08T10:00:00Z" })),
                routine(json!({ "id": Uuid::from_u128(4) })),
            ]),
            ..BotExtras::default()
        };
        let ids = |list: Vec<&Routine>| list.iter().map(|r| r.id.as_u128()).collect::<Vec<_>>();
        assert_eq!(ids(reminders(&extras)), [3, 1]);
        assert_eq!(ids(routines(&extras)), [2, 4]);
    }

    #[test]
    fn the_rules_row_counts_rules_and_opens_a_history_without_any() {
        let file = |sections: serde_json::Value, history: bool| -> RulesFile {
            let history = if history {
                json!([{
                    "version": 1, "section": "Mail", "change": "removed", "owner_words": "",
                    "author": "owner", "restored_from": null, "diff": [],
                    "created_at": "2026-12-01T09:00:00Z",
                }])
            } else {
                json!([])
            };
            serde_json::from_value(json!({
                "version": 1, "markdown": "", "sections": sections, "history": history,
            }))
            .unwrap()
        };
        let one = json!([{ "title": "Mail", "body": "Sort it" }]);
        let two = json!([{ "title": "A", "body": "a" }, { "title": "B", "body": "b" }]);
        assert_eq!(
            rules_detail(Some(&file(json!([]), false)), false),
            ("None yet".into(), false)
        );
        assert_eq!(
            rules_detail(Some(&file(json!([]), true)), false),
            ("None yet".into(), true)
        );
        assert_eq!(
            rules_detail(Some(&file(one, false)), false),
            ("1 rule".into(), true)
        );
        assert_eq!(
            rules_detail(Some(&file(two, false)), false),
            ("2 rules".into(), true)
        );
        assert_eq!(rules_detail(None, true), ("Couldn't load".into(), false));
        assert_eq!(rules_detail(None, false), ("Loading…".into(), false));
    }
}
