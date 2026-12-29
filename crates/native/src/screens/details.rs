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

use else_wire::settings::{FAST_TIER, ProviderInfo, effort_label, model_label};

use super::model::{ProfileInfo, summary};
use super::routine::Change;
use crate::scopes::Scope;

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

/// The Rules section while the bot has none and never had any.
pub const RULES_EMPTY: &str = "No rules yet. Tell the bot what to do whenever something happens, for example \"when a new issue arrives, start a T3 Code thread with `fix issue ABC-1`\". It saves the rule here and follows it word for word.";
/// The Rules section once every rule was removed; the history stays.
pub const RULES_ONLY_HISTORY: &str = "No rules right now. Open shows the history of earlier rules, and you can restore any version from there.";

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

/// The Model section, as the GPUI panel shows it: the model's name over
/// its provider, reasoning and speed, and a warning when the server can no
/// longer run it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ModelCard {
    /// The model's name; none while there is no model to name.
    pub name: Option<String>,
    /// Under the name: "Codex · High reasoning · Fast"; without a name,
    /// what shows instead ("Loading…", why it failed, or that there is none).
    pub detail: String,
    /// The saved model can't run now.
    pub warning: Option<String>,
}

/// The Model section of a profile read (`info`), or of a read that failed
/// with `problem`.
pub fn model_card(info: Option<&ProfileInfo>, problem: Option<&str>) -> ModelCard {
    let Some(info) = info else {
        return ModelCard {
            detail: problem.map_or_else(
                || "Loading…".to_owned(),
                |why| format!("Couldn't load the model. {why}"),
            ),
            ..ModelCard::default()
        };
    };
    let Some(choice) = info.saved.as_ref().map(|p| &p.choice) else {
        return ModelCard {
            detail: "No model yet. Choose a bot model.".to_owned(),
            ..ModelCard::default()
        };
    };
    let provider = info
        .providers
        .iter()
        .find(|p| p.state.id == choice.provider_id);
    let name = provider
        .and_then(|p| p.catalog.model(&choice.model))
        .map_or_else(|| model_label(&choice.model), |m| m.label.clone());
    let speed = if choice.service_tier == FAST_TIER {
        "Fast"
    } else {
        "Standard speed"
    };
    let available = provider.is_some_and(|p| p.state.cli_available && p.catalog.applies(choice));
    ModelCard {
        name: Some(name),
        detail: format!(
            "{} · {} reasoning · {speed}",
            provider.map_or(choice.provider_id.as_str(), |p| p.state.label.as_str()),
            effort_label(&choice.reasoning_effort),
        ),
        warning: (!available)
            .then(|| "Saved model is unavailable. Choose another model.".to_owned()),
    }
}

/// The Rules section, as the GPUI panel words it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RulesCard {
    /// "1 rule" or "3 rules"; none while there are none to count.
    pub title: Option<String>,
    /// Under the count: when they last changed, or how many changed since
    /// the owner looked; without a count, what shows instead.
    pub detail: String,
    /// Rules changed since the owner looked: the detail leads with a dot.
    pub fresh: bool,
    /// Every rule was removed but their history stays: Open shows it.
    pub history_only: bool,
}

/// The Rules section of a rules read (`file`), or of a read that failed
/// with `problem`; `fresh` rules changed since the owner looked.
pub fn rules_card(file: Option<&RulesFile>, problem: Option<&str>, fresh: usize) -> RulesCard {
    let Some(file) = file else {
        return RulesCard {
            detail: problem.map_or_else(
                || "Loading…".to_owned(),
                |why| format!("Could not load rules: {why}"),
            ),
            ..RulesCard::default()
        };
    };
    if file.sections.is_empty() {
        let history_only = !file.history.is_empty();
        return RulesCard {
            detail: if history_only {
                RULES_ONLY_HISTORY
            } else {
                RULES_EMPTY
            }
            .to_owned(),
            history_only,
            ..RulesCard::default()
        };
    }
    let count = file.sections.len();
    let detail = match (fresh, file.history.first()) {
        (0, Some(latest)) => format!("Updated {}", super::rules::when(latest.created_at)),
        (0, None) => "Followed word for word".to_owned(),
        (1, _) => "1 changed since you looked".to_owned(),
        (n, _) => format!("{n} changed since you looked"),
    };
    RulesCard {
        title: Some(if count == 1 {
            "1 rule".to_owned()
        } else {
            format!("{count} rules")
        }),
        detail,
        fresh: fresh > 0,
        history_only: false,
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
    /// The one meta line under its title on the desktop, in parts joined
    /// by "·": when it runs and in which time zone, or what wakes it.
    pub meta: Vec<String>,
    /// Its on/off switch: a routine's, a reminder's or a trigger's.
    pub switch: Option<ItemSwitch>,
    /// A routine's quiet runs (only post news); none for anything else.
    pub quiet: Option<bool>,
    /// Its action sheet's title.
    pub sheet_title: String,
    /// A trigger's or webhook's sheet actions; none for a routine, which
    /// opens its page, or a watcher, which is stopped.
    pub trigger: Option<TriggerActions>,
    /// A watcher's last check output, which View log shows; none while it
    /// has none.
    pub log: Option<String>,
    /// A routine's "Custom" or "Bot" model, beside Change model… in its
    /// menu; none for anything else, reminders included.
    pub model_badge: Option<String>,
    /// Change model… can open: the server lists providers.
    pub model_changeable: bool,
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

/// An item's on/off switch, with a change under way showing as made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, JsObject)]
pub struct ItemSwitch {
    pub on: bool,
    /// A change of the item is under way: its controls wait.
    pub busy: bool,
    /// It can't be turned on: a reminder whose moment passed.
    pub locked: bool,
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
    /// The Model section on the desktop.
    pub model_card: ModelCard,
    /// The Rules row's value.
    pub rules: String,
    /// The Rules section on the desktop.
    pub rules_card: RulesCard,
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
        meta: lines.lines.clone(),
        lines: lines.lines,
        warning: lines.warning,
        body: lines.body,
        ..DetailsItem::default()
    }
}

/// A routine's meta line, as the GPUI panel writes it: when it runs, its
/// time zone, its own model, its check and whether it posts only news.
pub fn routine_meta(routine: &Routine, providers: &[ProviderInfo], quiet: bool) -> Vec<String> {
    let mut meta = routine.when();
    meta.push(routine.timezone.clone());
    let reminder = routine.run_at.is_some();
    if let Some(choice) = routine.model.as_ref().filter(|_| !reminder) {
        meta.push(
            providers
                .iter()
                .find(|p| p.state.id == choice.provider_id)
                .and_then(|p| p.catalog.model(&choice.model))
                .map_or_else(|| model_label(&choice.model), |m| m.label.clone()),
        );
    }
    meta.extend(routine.check_label());
    if quiet && !reminder {
        meta.push("Quiet".to_owned());
    }
    meta
}

/// A routine's switches: what the server saved, or the change under way.
pub fn routine_switches(
    routine: &Routine,
    change: &Request<Change>,
    now: chrono::DateTime<Utc>,
) -> (ItemSwitch, bool) {
    let (on, quiet) = match change.pending() {
        Some(Change::Enable(on)) => (*on, routine.quiet),
        Some(Change::Quiet(quiet)) => (routine.enabled, *quiet),
        _ => (routine.enabled, routine.quiet),
    };
    let passed = !on && routine.run_at.is_some_and(|at| at <= now);
    let switch = ItemSwitch {
        on,
        busy: change.busy(),
        locked: passed,
    };
    (switch, quiet)
}

fn routine_item(
    page: &Scope<OpenBot>,
    providers: &[ProviderInfo],
    routine: &Routine,
) -> DetailsItem {
    let (switch, quiet) = page
        .change(routine.id)
        .with(|change| routine_switches(routine, change, Utc::now()));
    DetailsItem {
        meta: routine_meta(routine, providers, quiet),
        switch: Some(switch),
        quiet: routine.run_at.is_none().then_some(quiet),
        model_badge: super::routine::model_badge(routine),
        model_changeable: !providers.is_empty(),
        ..item(
            format!("routine-{}", routine.id),
            ItemKind::Routine,
            routine.id,
            routine.name.clone(),
            routine_lines(routine),
        )
    }
}

fn sections(
    page: &Scope<OpenBot>,
    extras: &BotExtras,
    providers: &[ProviderInfo],
) -> Vec<DetailsList> {
    let routine = |r: &Routine| routine_item(page, providers, r);
    vec![
        DetailsList {
            title: "Routines".into(),
            empty: ROUTINES_EMPTY.into(),
            items: routines(extras).into_iter().map(routine).collect(),
        },
        DetailsList {
            title: "Reminders".into(),
            empty: REMINDERS_EMPTY.into(),
            items: reminders(extras).into_iter().map(routine).collect(),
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

fn details_state(bot: Uuid, page: &Scope<OpenBot>) -> DetailsState {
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
    let model_problem = page.model.with_error(|e| e.cloned());
    state.model_card = page
        .model
        .with(|info| model_card(info, model_problem.as_deref()));
    let providers = page
        .model
        .with(|info| info.map(|info| info.providers.clone()))
        .unwrap_or_default();
    (state.rules, state.rules_open) = page
        .rules
        .with(|file| rules_detail(file, page.rules.with_error(|e| e.is_some())));
    state.rules_fresh = page
        .rules
        .with(|file| file.map_or(0, |file| crate::layout::rules_fresh(bot, file)))
        as u32;
    let rules_problem = page.rules.with_error(|e| e.cloned());
    state.rules_card = page
        .rules
        .with(|file| rules_card(file, rules_problem.as_deref(), state.rules_fresh as usize));
    page.mute.with(|r| {
        state.mute_busy = r.busy();
        state.mute_note = problem(r).unwrap_or_else(|| MUTE_NOTE.to_owned());
    });
    state.delete = page.delete.with(RequestStatus::of);
    let lists = page.chat(|chat| match chat {
        Chat::Loading => ("loading", None, false, Vec::new()),
        Chat::Failed(message) => ("failed", Some(message.clone()), false, Vec::new()),
        Chat::Ready(c) => ("ready", None, false, sections(page, c.extras(), &providers)),
        Chat::Recovering(c) => ("ready", None, true, sections(page, c.extras(), &providers)),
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

/// What a delete confirmation says on the desktop, as the GPUI app's
/// dialog lays it out: what happens, "What changes" (two consequences) and,
/// for some, "What stays saved".
pub fn delete_confirmation(kind: &str, bots: usize) -> Result<String, String> {
    let (noun, changes, kept): (&str, [(&str, String); 2], Option<&str>) = match kind {
        "bot" => (
            "bot",
            [
                (
                    "Current work stops",
                    "Any work in progress will stop.".into(),
                ),
                (
                    "The bot leaves the sidebar",
                    "You won't be able to message it.".into(),
                ),
            ],
            Some("History, memory, and files are kept."),
        ),
        "category" => (
            "category",
            [
                (
                    "The category is removed",
                    "Only the grouping is deleted.".into(),
                ),
                match bots {
                    0 => ("No bots are affected", "This category has no bots.".into()),
                    1 => (
                        "Its bot moves to Unassigned",
                        "Its bot is kept and can still be messaged.".into(),
                    ),
                    n => (
                        "Bots move to Unassigned",
                        format!("Its {n} bots are kept and can still be messaged."),
                    ),
                },
            ],
            Some("Bots, conversations, memory, and files are kept."),
        ),
        "webhook" => (
            "webhook",
            [
                (
                    "Its URL stops working",
                    "Calls to it are refused and won't wake the bot again.".into(),
                ),
                (
                    "Current work finishes",
                    "Work already in progress won't be stopped.".into(),
                ),
            ],
            None,
        ),
        "trigger" => (
            "trigger",
            [
                (
                    "No more automatic reactions",
                    "This trigger leaves the list and won't wake the bot again.".into(),
                ),
                (
                    "Current work finishes",
                    "Work already in progress won't be stopped.".into(),
                ),
            ],
            Some("The connection stays available when you ask the bot to use it."),
        ),
        "reminder" => (
            "reminder",
            [
                (
                    "It won't run",
                    "The reminder leaves this list and its task won't run.".into(),
                ),
                (
                    "A current run finishes",
                    "A run already in progress won't be stopped.".into(),
                ),
            ],
            None,
        ),
        "routine" => (
            "routine",
            [
                (
                    "No more scheduled runs",
                    "The routine leaves this list and won't run again.".into(),
                ),
                (
                    "A current run finishes",
                    "A run already in progress won't be stopped.".into(),
                ),
            ],
            None,
        ),
        other => return Err(format!("Nothing deletes as a {other}.")),
    };
    let mut text = format!("Here's what happens when you delete this {noun}.\n\nWhat changes");
    for (title, detail) in &changes {
        text.push_str(&format!("\n{title}. {detail}"));
    }
    if let Some(kept) = kept {
        text.push_str(&format!("\n\nWhat stays saved\n{kept}"));
    }
    Ok(text)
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
    /// What the desktop's confirmation says before deleting a `kind`
    /// (`"bot"`, `"category"` holding `bots`, `"webhook"`, `"trigger"`,
    /// `"reminder"`, `"routine"`).
    pub fn delete_confirmation(
        kind: String,
        bots: u32,
        _cx: &mut ModuleCx,
    ) -> Result<String, String> {
        delete_confirmation(&kind, bots as usize)
    }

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

    #[test]
    fn a_delete_confirmation_says_what_changes_and_what_stays_saved() {
        assert_eq!(
            delete_confirmation("bot", 0).unwrap(),
            "Here's what happens when you delete this bot.\n\nWhat changes\n\
             Current work stops. Any work in progress will stop.\n\
             The bot leaves the sidebar. You won't be able to message it.\n\n\
             What stays saved\nHistory, memory, and files are kept."
        );
        assert!(
            delete_confirmation("category", 3).unwrap().contains(
                "Bots move to Unassigned. Its 3 bots are kept and can still be messaged."
            )
        );
        assert!(
            delete_confirmation("category", 1)
                .unwrap()
                .contains("Its bot moves to Unassigned.")
        );
        assert!(
            !delete_confirmation("routine", 0)
                .unwrap()
                .contains("What stays saved")
        );
        assert!(delete_confirmation("server", 0).is_err());
    }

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

    fn info(cli: bool, saved: Option<serde_json::Value>) -> ProfileInfo {
        let provider: ProviderInfo = serde_json::from_value(json!({
            "id": "codex", "label": "Codex", "available": true, "cli_available": cli,
            "catalog": { "details": [{
                "id": "gpt-6.2-sol", "label": "GPT 6.2 Sol",
                "efforts": ["high"], "tiers": ["default", "priority"],
            }] },
        }))
        .unwrap();
        ProfileInfo {
            providers: vec![provider],
            saved: saved.map(|choice| serde_json::from_value(choice).unwrap()),
        }
    }

    fn saved(model: &str, tier: &str) -> Option<serde_json::Value> {
        Some(json!({
            "provider_id": "codex", "model": model, "reasoning_effort": "high",
            "service_tier": tier, "own": true,
        }))
    }

    #[test]
    fn the_model_section_names_the_model_over_its_provider_reasoning_and_speed() {
        let fast = model_card(Some(&info(true, saved("gpt-6.2-sol", "priority"))), None);
        assert_eq!(fast.name.as_deref(), Some("GPT 6.2 Sol"));
        assert_eq!(fast.detail, "Codex · High reasoning · Fast");
        assert_eq!(fast.warning, None);
        let standard = model_card(Some(&info(true, saved("gpt-6.2-sol", "default"))), None);
        assert_eq!(standard.detail, "Codex · High reasoning · Standard speed");
        let gone = model_card(Some(&info(true, saved("gpt-4", "default"))), None);
        assert_eq!(
            gone.warning.as_deref(),
            Some("Saved model is unavailable. Choose another model.")
        );
        let no_cli = model_card(Some(&info(false, saved("gpt-6.2-sol", "default"))), None);
        assert!(
            no_cli.warning.is_some(),
            "a provider whose CLI is missing can't run it"
        );
        let none = model_card(Some(&info(true, None)), None);
        assert_eq!(
            (none.name, none.detail.as_str()),
            (None, "No model yet. Choose a bot model.")
        );
        assert_eq!(model_card(None, None).detail, "Loading…");
        assert_eq!(
            model_card(None, Some("Offline.")).detail,
            "Couldn't load the model. Offline."
        );
    }

    #[test]
    fn the_rules_section_counts_rules_and_says_when_or_what_changed() {
        let file = |sections: serde_json::Value, history: bool| -> RulesFile {
            let history = if history {
                json!([{
                    "version": 2, "section": "Mail", "change": "added", "owner_words": "",
                    "author": "owner", "restored_from": null, "diff": [],
                    "created_at": "2026-11-23T12:00:00Z",
                }])
            } else {
                json!([])
            };
            serde_json::from_value(json!({
                "version": 2, "markdown": "", "sections": sections, "history": history,
            }))
            .unwrap()
        };
        let one = json!([{ "title": "Mail", "body": "Sort it" }]);
        let two = json!([{ "title": "A", "body": "a" }, { "title": "B", "body": "b" }]);
        let card = rules_card(Some(&file(one.clone(), true)), None, 0);
        assert_eq!(card.title.as_deref(), Some("1 rule"));
        assert_eq!(card.detail, "Updated Nov 23");
        assert!(!card.fresh);
        assert_eq!(
            rules_card(Some(&file(one, false)), None, 0).detail,
            "Followed word for word"
        );
        let changed = rules_card(Some(&file(two.clone(), true)), None, 2);
        assert_eq!(changed.title.as_deref(), Some("2 rules"));
        assert_eq!(changed.detail, "2 changed since you looked");
        assert!(changed.fresh);
        assert_eq!(
            rules_card(Some(&file(two, true)), None, 1).detail,
            "1 changed since you looked"
        );
        let removed = rules_card(Some(&file(json!([]), true)), None, 0);
        assert_eq!((removed.title, removed.history_only), (None, true));
        assert_eq!(removed.detail, RULES_ONLY_HISTORY);
        let never = rules_card(Some(&file(json!([]), false)), None, 0);
        assert_eq!(
            (never.detail.as_str(), never.history_only),
            (RULES_EMPTY, false)
        );
        assert_eq!(
            rules_card(None, Some("Offline."), 0).detail,
            "Could not load rules: Offline."
        );
        assert_eq!(rules_card(None, None, 0).detail, "Loading…");
    }

    #[test]
    fn a_routine_row_shows_its_schedule_zone_and_quiet_runs_on_one_line() {
        let quiet = routine(json!({ "timezone": "Europe/Paris", "quiet": true }));
        assert_eq!(
            routine_meta(&quiet, &[], true),
            ["Weekdays at 09:00", "Europe/Paris", "Quiet"]
        );
        let reminder = routine(json!({ "run_at": "2026-12-09T10:00:00Z", "quiet": true }));
        assert!(
            !routine_meta(&reminder, &[], true).contains(&"Quiet".to_owned()),
            "a reminder runs once: it has no quiet runs"
        );
        let checked = routine(json!({
            "check": "gh pr list", "check_secrets": ["GH_TOKEN", "SLACK"], "quiet": true,
        }));
        assert_eq!(
            routine_meta(&checked, &[], true)[1..],
            ["UTC", "Check · 2 Vault entries", "Quiet"]
        );
    }

    #[test]
    fn a_routine_switch_shows_the_change_under_way_until_the_server_answers() {
        let now: chrono::DateTime<Utc> = "2026-12-10T09:00:00Z".parse().unwrap();
        let on = routine(json!({}));
        let mut change = Request::Idle;
        let idle = routine_switches(&on, &change, now).0;
        assert_eq!(
            idle,
            ItemSwitch {
                on: true,
                busy: false,
                locked: false
            }
        );
        let attempt = change.begin(Change::Enable(false)).unwrap();
        assert_eq!(
            routine_switches(&on, &change, now).0,
            ItemSwitch {
                on: false,
                busy: true,
                locked: false
            }
        );
        assert!(
            change.begin(Change::Enable(true)).is_none(),
            "a second change waits for the first"
        );
        let refused = crate::api::ClientError::Api {
            status: 409,
            code: "conflict".into(),
            message: "Changed elsewhere.".into(),
            retryable: false,
        };
        let _ = change.settle(attempt, &Err::<(), _>(refused));
        assert_eq!(
            routine_switches(&on, &change, now).0,
            ItemSwitch {
                on: true,
                busy: false,
                locked: false
            },
            "a refused change shows what the server kept"
        );
        let quiet = change.begin(Change::Quiet(true)).unwrap();
        assert!(routine_switches(&on, &change, now).1);
        let _ = change.settle(quiet, &Ok::<(), crate::api::ClientError>(()));
        let passed = routine(json!({ "enabled": false, "run_at": "2026-12-09T10:00:00Z" }));
        assert!(
            routine_switches(&passed, &Request::Idle, now).0.locked,
            "a reminder whose moment passed can't be turned back on"
        );
    }
}
