//! `computer_job` and `host_job` with `wait`: park the attempt until a
//! background job ends, so the bot does not poll it.

use serde_json::{Value, json};
use uuid::Uuid;

use super::AppState;
use super::tool_result::{Done, Refusal, ToolResult};
use super::waits::{Next, waited};
use crate::computers::jobs::JobStatus;
use crate::grants::Grant;

/// What a job's owner reports when a wait reads it.
pub(super) enum Seen {
    Running,
    /// It ended; the result the tool returns.
    Ended {
        status: JobStatus,
        result: Value,
    },
    Missing,
}

/// Park the caller's attempt on its bot's job `id`, wherever it runs. The
/// attempt is read before `look` reads the job, so a slow read cannot park
/// a later attempt.
pub(super) async fn park_on_job<Look>(
    state: &AppState,
    grant: &Grant,
    id: Uuid,
    tool: &str,
    look: impl Fn() -> Look,
) -> ToolResult
where
    Look: Future<Output = Result<Seen, Refusal>>,
{
    use crate::db::job_waits::{self as waits, CreateError};
    let refused = |error: CreateError| -> ToolResult {
        let code = match error {
            CreateError::AttemptParked => "ATTEMPT_PARKED",
            CreateError::NotRunning => "NOT_RUNNING",
            CreateError::NoSuchJob => "NO_SUCH_JOB",
            CreateError::Db => "UNAVAILABLE",
        };
        Err(Refusal::text(format!("{code}: {error}")).logged(format!("{tool} wait {id} refused")))
    };
    let caller = match crate::db::turns::running_caller(&state.db, grant.turn_id).await {
        Ok(Some(caller)) => caller,
        Ok(None) => return refused(CreateError::NotRunning),
        Err(err) => return refused(err.into()),
    };
    let ended = |status: JobStatus, mut result: Value| -> ToolResult {
        const ENDED: &str = "The job already ended; nothing waits. Continue with this result.";
        // The job's own hint, such as why a lost job needs checking, stays.
        result["next"] = json!(match result["next"].as_str() {
            Some(hint) => format!("{hint} {ENDED}"),
            None => ENDED.to_owned(),
        });
        let log = format!("{tool} wait {id}: already {status}");
        Ok(Done::json(result).logged(log))
    };
    match look().await? {
        Seen::Ended { status, result } => return ended(status, result),
        Seen::Running => {}
        Seen::Missing => return refused(CreateError::NoSuchJob),
    }
    let created = match waits::create(&state.db, grant.turn_id, caller.attempt, id).await {
        Ok(Some(created)) => created,
        Ok(None) => {
            return match look().await? {
                Seen::Ended { status, result } => ended(status, result),
                Seen::Running | Seen::Missing => refused(CreateError::NoSuchJob),
            };
        }
        Err(error) => return refused(error),
    };
    let mut value = waited(
        state,
        grant.turn_id,
        created,
        caller.owner_conversation,
        &NEXT,
    )
    .await;
    value["job_id"] = json!(id);
    let log = format!("{tool} wait {id}: {} {}", created.status(), created.id());
    Ok(Done::json(value).parked(created.parked()).logged(log))
}

const NEXT: Next = Next {
    waiting_owner: "Tell the owner briefly what the job does and end this attempt now. Do not poll \
                    or call more tools; else.bot continues this request when the job ends.",
    waiting_task: "End this attempt now without a reply. Do not poll or call more tools; else.bot \
                   continues this task when the job ends.",
    carried_owner: "This request already waits on this job; no new wait was added. Answer the \
                    owner briefly and end this attempt now. Do not poll or call more tools; \
                    else.bot continues this request when the job ends.",
    carried_task: "This task already waits on this job; no new wait was added. End this attempt \
                   now without a reply. Do not poll or call more tools; else.bot continues this \
                   task when the job ends.",
};
