//! One routine or reminder: the owner's controls on it, as the desktop's
//! panel has them: on or off, quiet runs, retrying a failure or clearing
//! it, and deleting.

use std::collections::HashMap;
use std::sync::Arc;

use else_wire::routines::{PausedReason, Routine};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::{Client, ClientError};
use std::rc::Rc;

use else_client::request::Request;

use super::bot::{self, OpenBot};
use super::problem;
use crate::ids::parse_id;
use crate::scopes::Scope;
use crate::session::{self, Chat};

/// What the screen asks of the server. Each is safe to repeat: switches
/// carry their value, Retry its request ID.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Enable(bool),
    Quiet(bool),
    Retry(Uuid),
    /// The failures shown, named by the routine's `failure_revision`.
    ClearFailures(i64),
    Delete,
}

impl Change {
    /// Sends it for routine `id` of `bot`.
    pub async fn send(self, client: Arc<Client>, bot: Uuid, id: Uuid) -> Result<(), ClientError> {
        match self {
            Change::Enable(on) => client.set_routine_enabled(bot, id, on).await.map(drop),
            Change::Quiet(on) => client.set_routine_quiet(bot, id, on).await.map(drop),
            Change::Retry(request_id) => client.retry_routine(bot, id, request_id).await.map(drop),
            Change::ClearFailures(seen) => client
                .dismiss_routine_failures(bot, id, seen)
                .await
                .map(drop),
            Change::Delete => client.delete_routine(bot, id).await,
        }
    }
}

/// A routine's switch, as `setRoutine` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum Setting {
    /// It runs.
    Enable,
    /// A run with nothing new stays silent (Only Post News).
    Quiet,
}

/// Retries sent whose answer is not in yet, by routine: reopening the
/// screen resends the same request instead of queueing another run.
#[derive(Clone, Default, PartialEq)]
struct PendingRetries(HashMap<Uuid, Uuid>);

fn pending_retries() -> Signal<PendingRetries> {
    global::<PendingRetries>()
}

/// The request ID a retry of routine `id` goes under: the same one until
/// the server answered ([`retried`]), even across a reopened screen.
pub fn retry_id(id: Uuid) -> Uuid {
    let pending = pending_retries().with_untracked(|p| p.0.get(&id).copied());
    pending.unwrap_or_else(|| {
        let fresh = Uuid::new_v4();
        pending_retries().update(|p| {
            p.0.insert(id, fresh);
        });
        fresh
    })
}

/// The server answered the retry of routine `id`: the next is a new one.
pub fn retried(id: Uuid) {
    pending_retries().update(|p| {
        p.0.remove(&id);
    });
}

/// Whether the owner may run it again now: failures not cleared, or
/// else.bot paused it. The API accepts a retry under the same rule.
pub fn retryable(routine: &Routine) -> bool {
    routine.failed_runs > 0 || (!routine.enabled && routine.paused_reason.is_some())
}

pub fn why_paused(routine: &Routine) -> Option<String> {
    if routine.enabled {
        return None;
    }
    Some(match routine.paused_reason {
        Some(PausedReason::Repeated) => format!(
            "else.bot paused it after {} failed runs.",
            routine.failed_runs
        ),
        Some(PausedReason::NeedsAction) => {
            "else.bot paused it: retrying won't fix the last failure.".to_owned()
        }
        _ => "Off. It won't run until you turn it on.".to_owned(),
    })
}

/// The footnote under its switches.
pub fn note(routine: &Routine) -> String {
    why_paused(routine).unwrap_or_else(|| {
        if routine.run_at.is_some() {
            "It runs once, then leaves the list.".to_owned()
        } else {
            "With Only Post News, a run with nothing new stays silent.".to_owned()
        }
    })
}

/// What Delete's confirmation says.
pub fn delete_note(reminder: bool) -> &'static str {
    if reminder {
        "The reminder leaves the list and its task won't run. A run already in progress finishes."
    } else {
        "The routine leaves the list and won't run again. A run already in progress finishes."
    }
}

/// What a page shows once the routine left the lists.
pub const GONE: &str = "This routine is no longer on the list.";

/// Where a routine's page stands with the loaded lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum Presence {
    /// On the lists: the page shows it.
    Shown,
    /// Not on the lists, which are still loading.
    #[default]
    Missing,
    /// It left the loaded lists: its page closes.
    Gone,
}

/// One routine's or reminder's screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RoutineState {
    /// The page's title: its name.
    pub title: String,
    pub presence: Presence,
    /// What shows while it is not shown.
    pub missing: String,
    /// The routine, when it is shown.
    pub routine: Option<RoutineView>,
    /// A change is under way.
    pub busy: bool,
    pub problem: Option<String>,
}

/// A routine or reminder on the lists, as its page shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RoutineView {
    pub reminder: bool,
    /// "When" or "Schedule".
    pub when_title: String,
    pub when: Vec<String>,
    /// Its last run, under its schedule.
    pub last: Option<String>,
    pub task: String,
    pub enabled: bool,
    pub quiet: bool,
    /// Under the switches.
    pub note: String,
    /// Retry Now shows.
    pub can_retry: bool,
    /// "Retry Now" or "Retrying…".
    pub retry_label: String,
    /// A retry runs on the server already.
    pub retrying: bool,
    /// Clear Failures shows.
    pub failed: bool,
    /// The failures shown, which Clear Failures clears and no newer ones.
    pub failure_revision: f64,
    /// "Delete Routine" or "Delete Reminder".
    pub delete_label: String,
    /// What the delete's confirmation says.
    pub delete_note: String,
}

fn routine_state(current: Option<&Routine>, loaded: bool) -> RoutineState {
    let Some(r) = current else {
        return RoutineState {
            title: "Routine".to_owned(),
            presence: if loaded {
                Presence::Gone
            } else {
                Presence::Missing
            },
            missing: GONE.to_owned(),
            ..RoutineState::default()
        };
    };
    let reminder = r.run_at.is_some();
    let mut when = vec![r.schedule()];
    when.extend(r.next_run());
    let view = RoutineView {
        reminder,
        when_title: if reminder { "When" } else { "Schedule" }.to_owned(),
        when,
        last: r.last_run_line().map(|(line, _)| line),
        task: r.prompt.clone(),
        enabled: r.enabled,
        quiet: r.quiet,
        note: note(r),
        can_retry: retryable(r),
        retry_label: if r.retrying {
            "Retrying…"
        } else {
            "Retry Now"
        }
        .to_owned(),
        retrying: r.retrying,
        failed: r.failed_runs > 0,
        failure_revision: r.failure_revision as f64,
        delete_label: if reminder {
            "Delete Reminder"
        } else {
            "Delete Routine"
        }
        .to_owned(),
        delete_note: delete_note(reminder).to_owned(),
    };
    RoutineState {
        title: r.name.clone(),
        presence: Presence::Shown,
        missing: GONE.to_owned(),
        routine: Some(view),
        busy: false,
        problem: None,
    }
}

fn find_routine(page: &OpenBot, id: Uuid) -> Option<Routine> {
    page.chat(|c| {
        c.conversation().and_then(|conversation| {
            conversation
                .extras()
                .routines
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|r| r.id == id)
                .cloned()
        })
    })
    .flatten()
}

fn send_change(
    bot: Uuid,
    id: Uuid,
    page: &Scope<OpenBot>,
    change: Change,
) -> impl Future<Output = bool> + use<> {
    let request = page.change(id);
    let server = session::current();
    async move {
        let Ok(server) = server else { return false };
        let client = server.client.clone();
        let retry = match &change {
            Change::Retry(_) => Some(id),
            _ => None,
        };
        session::submit_and_wait(
            request,
            change,
            move |change| change.send(client, bot, id),
            move |()| {
                if let Some(id) = retry {
                    retried(id);
                }
                // The bot's update brings the routine as the server saved it.
                request.try_set(Request::Idle);
            },
        )
        .await
        .is_some()
    }
}

/// A bot's routines and reminders, read from its details' open chat (open
/// the details first): each follows live updates.
#[module]
pub struct BotRoutines;

#[module]
impl BotRoutines {
    /// Routine or reminder `routine`, from the open chat: it follows live
    /// updates.
    pub fn routine(
        bot: String,
        routine: String,
        _cx: &mut ModuleCx,
    ) -> Result<Memo<RoutineState>, String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&routine, "routine")?;
        let page = bot::get(bot)?;
        let request = page.change(id);
        let held = Rc::downgrade(&page);
        Ok(page.owner().run(move || {
            computed(move || {
                let Some(held) = held.upgrade() else {
                    return RoutineState::default();
                };
                let loaded = held.chat(|c| matches!(c, Chat::Ready(_))).unwrap_or(false);
                let current = find_routine(&held, id);
                let mut state = routine_state(current.as_ref(), loaded);
                request.with(|r| {
                    state.busy = r.busy();
                    state.problem = problem(r);
                });
                state
            })
        }))
    }

    /// Turns the routine on or off, or its quiet runs.
    pub fn set_routine(
        bot: String,
        routine: String,
        setting: Setting,
        on: bool,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&routine, "routine")?;
        let change = match setting {
            Setting::Enable => Change::Enable(on),
            Setting::Quiet => Change::Quiet(on),
        };
        let page = bot::get(bot)?;
        let send = send_change(bot, id, &page, change);
        session::spawn_held(send);
        Ok(())
    }

    /// Runs the routine again now, under the same request ID until the
    /// server answered, so a resend never queues a second run.
    pub fn retry_routine(bot: String, routine: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&routine, "routine")?;
        let page = bot::get(bot)?;
        let send = send_change(bot, id, &page, Change::Retry(retry_id(id)));
        session::spawn_held(send);
        Ok(())
    }

    /// Clears the failures the page showed (`revision`, its
    /// `failureRevision`): a newer failure that came meanwhile stays, as the
    /// server refuses a stale clear.
    pub fn clear_failures(
        bot: String,
        routine: String,
        revision: f64,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&routine, "routine")?;
        let page = bot::get(bot)?;
        find_routine(&page, id).ok_or_else(|| GONE.to_owned())?;
        let seen = revision as i64;
        let send = send_change(bot, id, &page, Change::ClearFailures(seen));
        session::spawn_held(send);
        Ok(())
    }

    /// Deletes the routine, once the owner confirmed; whether it was
    /// deleted: then close its page.
    pub async fn delete_routine(bot: String, routine: String) -> Result<bool, String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&routine, "routine")?;
        let page = bot::get(bot)?;
        Ok(send_change(bot, id, &page, Change::Delete).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn routine(extra: serde_json::Value) -> Routine {
        let mut value = json!({
            "id": Uuid::nil(), "name": "Digest", "prompt": "Summarize",
            "check": null, "cron": "0 9 * * *", "timezone": "UTC",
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
    fn a_routine_off_the_loaded_lists_is_gone_and_one_still_loading_missing() {
        let shown = routine_state(Some(&routine(json!({}))), true);
        assert_eq!(shown.presence, Presence::Shown);
        assert_eq!(shown.title, "Digest");
        assert_eq!(
            shown.routine.map(|r| r.when_title).as_deref(),
            Some("Schedule")
        );
        let loading = routine_state(None, false);
        assert_eq!(
            (loading.presence, loading.routine),
            (Presence::Missing, None)
        );
        assert_eq!(routine_state(None, true).presence, Presence::Gone);
    }

    #[test]
    fn a_failed_or_paused_routine_can_run_again_and_one_turned_off_cannot() {
        assert!(retryable(&routine(json!({ "failed_runs": 1 }))));
        assert!(retryable(&routine(
            json!({ "enabled": false, "paused_reason": "needs_action" })
        )));
        assert!(!retryable(&routine(json!({ "enabled": false }))));
        assert!(!retryable(&routine(json!({}))));
    }

    #[test]
    fn the_note_says_why_it_is_off_or_how_it_runs() {
        assert_eq!(
            note(&routine(
                json!({ "enabled": false, "paused_reason": "repeated", "failed_runs": 4 })
            )),
            "else.bot paused it after 4 failed runs."
        );
        assert_eq!(
            note(&routine(json!({ "enabled": false }))),
            "Off. It won't run until you turn it on."
        );
        assert_eq!(
            note(&routine(json!({ "run_at": "2026-12-09T10:00:00Z" }))),
            "It runs once, then leaves the list."
        );
        assert_eq!(
            note(&routine(json!({}))),
            "With Only Post News, a run with nothing new stays silent."
        );
    }
}
