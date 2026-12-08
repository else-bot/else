//! A bot's details, as the desktop's right panel shows them: the wording
//! of its rows and of its lists (routines, reminders, what it watches and
//! what wakes it), shared by the Rust screen and TSX.

use chrono::{DateTime, Local, NaiveDate, Utc};
use else_wire::conversation::BotExtras;
use else_wire::email::{AccountState, MailTrigger};
use else_wire::routines::{PausedReason, Routine, Watcher, WatcherStatus, Webhook};
use else_wire::rules::RulesFile;
use else_wire::schedule::{
    last_woke, watcher_deadline, watcher_last_check, watcher_next, webhook_pace,
};
use else_wire::socials::Trigger;
use uuid::Uuid;

use super::model::{ProfileInfo, summary};
use crate::session::Bots;

/// Under the Model and Rules rows.
pub const RULES_NOTE: &str = "Rules are what the bot does whenever something happens. Ask it in the chat to add or change one.";

/// Under the Mute switch, unless the last change failed.
pub const MUTE_NOTE: &str = "A muted bot shows as unread only while it waits on you.";

/// What Delete Bot's confirmation says.
pub const DELETE_BOT: &str = "Any work in progress stops and the bot leaves your list. Its history, memory and files are kept.";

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

/// The Category row's value: the bot's category, or "Unassigned".
pub fn category_name(bots: &Bots, bot: Uuid) -> String {
    let id = bots
        .list
        .iter()
        .find(|it| it.id == bot)
        .and_then(|it| else_client::layout::known_category(&bots.categories, it.category_id));
    id.and_then(|id| bots.categories.iter().find(|c| c.id == id))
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

/// What the bot watches, leaving out what has ended.
pub fn watchers(extras: &BotExtras) -> impl Iterator<Item = &Watcher> {
    extras
        .watchers
        .iter()
        .filter(|w| w.status != WatcherStatus::Ended)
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

/// A watcher's lines: its last check, then until when it watches and its
/// next check.
pub fn watcher_lines(watcher: &Watcher, now: DateTime<Utc>, today: NaiveDate) -> Vec<String> {
    let until = format!(
        "Until {}",
        watcher_deadline(watcher.until.with_timezone(&Local), today)
    );
    let mut lines = vec![capitalized(watcher_last_check(watcher, now))];
    lines.extend(watcher_next(watcher, now).map(|next| format!("{until} · {next}")));
    if lines.len() == 1 {
        lines.push(until);
    }
    lines
}

pub fn capitalized(line: String) -> String {
    let mut chars = line.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => line,
    }
}

fn parse(at: &Option<String>) -> Option<DateTime<Utc>> {
    at.as_deref().and_then(|at| at.parse().ok())
}

/// A mail trigger's lines.
pub fn mail_lines(trigger: &MailTrigger) -> Lines {
    let mut lines = vec!["Email · New mail".to_owned()];
    if !trigger.wake {
        lines.push("Off".to_owned());
    }
    lines.extend(parse(&trigger.last_woke_at).map(last_woke));
    Lines {
        lines,
        warning: (trigger.state == AccountState::Paused).then(|| "Inbox paused".to_owned()),
        body: trigger.instructions.clone(),
    }
}

/// A social trigger's lines.
pub fn social_lines(trigger: &Trigger) -> Lines {
    let connection = trigger
        .username
        .as_ref()
        .map(|u| format!("@{u}"))
        .unwrap_or_else(|| trigger.connection_name.clone());
    let mut lines = vec![format!(
        "{} · {connection} · {}",
        trigger.provider.label(),
        trigger.wake.label()
    )];
    if !trigger.enabled {
        lines.push("Off".to_owned());
    }
    lines.extend(parse(&trigger.last_woke_at).map(last_woke));
    Lines {
        lines,
        warning: None,
        body: Some(trigger.instructions.clone()),
    }
}

/// A webhook's lines.
pub fn webhook_lines(hook: &Webhook) -> Lines {
    let mut lines = vec![format!(
        "Webhook · {}",
        webhook_pace(hook.min_interval_minutes)
    )];
    if !hook.enabled {
        lines.push("Off".to_owned());
    }
    lines.extend(hook.last_wake.as_ref().map(|wake| last_woke(wake.woke_at)));
    Lines {
        lines,
        warning: None,
        body: Some(hook.prompt.clone()),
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

    #[test]
    fn lines_start_with_a_capital() {
        assert_eq!(capitalized("checked 5 min ago".into()), "Checked 5 min ago");
        assert_eq!(capitalized(String::new()), "");
    }
}
