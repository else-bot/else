//! `computer_job` and `host_job` with `wait`: park the attempt until a
//! background job ends, so the bot does not poll it.

use crate::http::tool_result::{Done, Refusal, ToolResult};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{fit, job_json};
use crate::grants::Grant;
use crate::http::AppState;
use crate::http::waits::{Next, waited};

/// What a job's owner reports when a wait reads it.
pub(crate) enum Seen {
    Running,
    /// It ended; the result the tool returns.
    Ended(Value),
    Missing,
}

pub(super) async fn wait_job(
    state: &AppState,
    grant: &Grant,
    computers: &crate::computers::ComputerManager,
    id: Uuid,
) -> ToolResult {
    park_on_job(state, grant, id, "computer_job", || async {
        match computers.job(grant.bot_id, id).await {
            Ok(Some(job)) if job.status.is_ended() => {
                let mut value = fit(job_json(&job));
                if job.out_of_memory {
                    value["out_of_memory"] =
                        super::resize::out_of_memory(computers, grant.bot_id).await;
                }
                Ok(Seen::Ended(value))
            }
            Ok(Some(_)) => Ok(Seen::Running),
            Ok(None) => Ok(Seen::Missing),
            Err(err) => Err(err.into()),
        }
    })
    .await
}

/// Park the caller's attempt on its bot's job `id`, wherever it runs. The
/// attempt is read before `look` reads the job, so a slow read cannot park
/// a later attempt.
pub(crate) async fn park_on_job<Look>(
    state: &AppState,
    grant: &Grant,
    id: Uuid,
    tool: &str,
    look: impl Fn() -> Look,
) -> ToolResult
where
    Look: Future<Output = Result<Seen, Refusal>>,
{
    use crate::db::computer_job_waits::{self as waits, CreateError};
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
    let ended = |mut value: Value| -> ToolResult {
        value["next"] = json!("The job already ended; nothing waits. Continue with this result.");
        let log = format!(
            "{tool} wait {id}: already {}",
            value["status"].as_str().unwrap_or("ended")
        );
        Ok(Done::json(value).logged(log))
    };
    match look().await? {
        Seen::Ended(value) => return ended(value),
        Seen::Running => {}
        Seen::Missing => return refused(CreateError::NoSuchJob),
    }
    let created = match waits::create(&state.db, grant.turn_id, caller.attempt, id).await {
        Ok(Some(created)) => created,
        Ok(None) => {
            return match look().await? {
                Seen::Ended(value) => ended(value),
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
