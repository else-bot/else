//! One routine or reminder: the owner's controls on it, as the desktop's
//! panel has them: on or off, quiet runs, retrying a failure or clearing
//! it, and deleting.

use std::collections::HashMap;
use std::sync::Arc;

use else_wire::routines::{PausedReason, Routine};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::{Client, ClientError};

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
