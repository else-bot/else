//! `host_job_start`, `host_job`, and `host_job_cancel`: long commands on
//! the owner's machine that outlive the turn (`crate::host_jobs`).

use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

use super::AppState;
use super::job_wait::{Seen, park_on_job};
use super::tool_result::{Done, Refusal, ToolResult};
use crate::grants::Grant;
use crate::host_jobs::{HostJobError, JobState, JobStatus, Started, TAIL_BYTES};

const MAX_MINUTES: u64 = crate::host_jobs::MAX_DURATION.as_secs() / 60;
/// The `host_jobs` table's limits, in UTF-8 bytes.
const MAX_COMMAND_BYTES: usize = 8000;
const MAX_PURPOSE_BYTES: usize = 800;

pub(super) fn start_schema() -> Value {
    json!({
        "description": "Start a long shell command on the owner's machine, in your project \
            directory, that outlives this turn and else.bot restarts; returns its job_id at \
            once. Processes your own shell starts end with the turn; this one does not. Then \
            call host_job with wait true. It never restarts. A command that deletes or wipes \
            needs approval, as in your shell.",
        "inputSchema": { "type": "object", "properties": {
            "command": { "type": "string", "minLength": 1, "maxLength": 8000 },
            "purpose": { "type": "string", "minLength": 1, "maxLength": 200,
                "description": "What the job does, in plain words, e.g. Roll out v2.4 to the \
                    fleet repos. The owner sees it while you wait." },
            "max_minutes": { "type": "integer", "minimum": 1, "maximum": MAX_MINUTES,
                "description": "Ends the job after this long. Default 60, at most 1440." } },
            "required": ["command", "purpose"], "additionalProperties": false },
        "annotations": { "readOnlyHint": false, "destructiveHint": true,
                         "idempotentHint": false, "openWorldHint": true },
    })
}

pub(super) fn job_schema() -> Value {
    json!({
        "description": "Status, exit code, and output tail of a host job; omit job_id to list \
            yours. wait: true parks this request on a running job instead of polling: end the \
            attempt and else.bot continues it with the outcome however the job ends.",
        "inputSchema": { "type": "object", "properties": {
            "job_id": job_id(),
            "wait": { "type": "boolean",
                      "description": "Park until the job ends. A job that already ended returns its result." } },
            "additionalProperties": false },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
                         "idempotentHint": true, "openWorldHint": false },
    })
}

pub(super) fn cancel_schema() -> Value {
    json!({
        "description": "Stop a host job and the processes in its group.",
        "inputSchema": { "type": "object", "properties": { "job_id": job_id() },
            "required": ["job_id"], "additionalProperties": false },
        "annotations": { "readOnlyHint": false, "destructiveHint": true,
                         "idempotentHint": true, "openWorldHint": false },
    })
}

fn job_id() -> Value {
    json!({ "type": "string", "format": "uuid" })
}

pub(super) async fn start(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let (Some(command), Some(purpose)) = (text(args, "command"), text(args, "purpose")) else {
        return Err(Refusal::text("command and purpose are required."));
    };
    let minutes = args["max_minutes"]
        .as_u64()
        .unwrap_or(60)
        .clamp(1, MAX_MINUTES);
    if command.len() > MAX_COMMAND_BYTES || purpose.len() > MAX_PURPOSE_BYTES {
        return Err(Refusal::text(format!(
            "TOO_LONG: command is limited to {MAX_COMMAND_BYTES} bytes and purpose to \
             {MAX_PURPOSE_BYTES}; put a long script in a file in your project and run that."
        )));
    }
    let jobs = &state.host_jobs;
    let started = match jobs
        .occupied(grant.bot_id, &command)
        .await
        .map_err(unavailable)?
    {
        Some(taken) => taken,
        None => {
            let project = jobs.project_path(grant.bot_id);
            if let Some(reason) =
                super::host_hook::gate(state, Some(grant), &command, Some(&project)).await
            {
                return Err(Refusal::text(reason).logged("host_job_start blocked"));
            }
            jobs.start(crate::host_jobs::Start {
                bot_id: grant.bot_id,
                turn_id: grant.turn_id,
                command: &command,
                purpose: &purpose,
                max_duration: Duration::from_secs(minutes * 60),
            })
            .await
            .map_err(unavailable)?
        }
    };
    match started {
        Started::Job(job) => {
            let log = format!("host job {} started: {}", job.id, cut(&command, 200));
            Ok(Done::json(job_json(&job, Asked::Start)).logged(log))
        }
        Started::Existing(job) => {
            let mut value = job_json(&job, Asked::AlreadyStarted);
            value["already_started"] = json!(true);
            Ok(Done::json(value).logged(format!("host job {} already started", job.id)))
        }
        Started::TooMany => Err(Refusal::text(format!(
            "JOB_LIMIT: {} host jobs already run; wait on or cancel one.",
            crate::host_jobs::MAX_JOBS
        ))),
        Started::Stopped => Err(Refusal::text(
            "STOPPED: this turn was stopped; no job was started.",
        )),
        Started::Unavailable(error) => Err(Refusal::text(format!(
            "HOST_JOB_UNAVAILABLE: else.bot could not start a supervised process ({error}). No \
             job was started."
        ))),
    }
}

/// What `host_job` was asked.
enum JobRequest {
    List,
    Read(Uuid),
    Wait(Uuid),
}

impl JobRequest {
    fn parse(args: &Value) -> Result<Self, Refusal> {
        Ok(match (parse_job_id(args)?, args["wait"] == true) {
            (None, false) => Self::List,
            (None, true) => {
                return Err(Refusal::text(
                    "wait needs the job_id of the job to wait on.",
                ));
            }
            (Some(id), false) => Self::Read(id),
            (Some(id), true) => Self::Wait(id),
        })
    }
}

pub(super) async fn job(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let id = match JobRequest::parse(args)? {
        JobRequest::List => return list(state, grant).await,
        JobRequest::Read(id) => id,
        JobRequest::Wait(id) => {
            return park_on_job(state, grant, id, "host_job", || async {
                match state.host_jobs.job(grant.bot_id, id).await {
                    Ok(Some(job)) if job.status.is_ended() => Ok(Seen::Ended {
                        status: job.status,
                        result: job_json(&job, Asked::Read),
                    }),
                    Ok(Some(_)) => Ok(Seen::Running),
                    Ok(None) => Ok(Seen::Missing),
                    Err(error) => Err(unavailable(error)),
                }
            })
            .await;
        }
    };
    found("host_job", id, state.host_jobs.job(grant.bot_id, id).await)
}

async fn list(state: &AppState, grant: &Grant) -> ToolResult {
    let jobs = state
        .host_jobs
        .list(grant.bot_id)
        .await
        .map_err(unavailable)?;
    let listed: Vec<Value> = jobs
        .iter()
        .map(|job| {
            json!({ "job_id": job.id, "status": job.status, "purpose": job.purpose,
                    "started_at": job.started_at, "exit_code": job.exit_code })
        })
        .collect();
    Ok(Done::json(json!({ "jobs": listed })).logged(format!("host_job list: {}", jobs.len())))
}

pub(super) async fn cancel(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let Some(id) = parse_job_id(args)? else {
        return Err(Refusal::text("job_id must be a job ID."));
    };
    found(
        "host_job_cancel",
        id,
        state.host_jobs.cancel(grant.bot_id, id).await,
    )
}

/// `job_id`, absent or a job ID.
fn parse_job_id(args: &Value) -> Result<Option<Uuid>, Refusal> {
    match &args["job_id"] {
        Value::Null => Ok(None),
        id => id
            .as_str()
            .and_then(|s| s.trim().parse::<Uuid>().ok())
            .map(Some)
            .ok_or_else(|| Refusal::text("job_id must be a job ID.")),
    }
}

fn found(tool: &str, id: Uuid, job: Result<Option<JobState>, HostJobError>) -> ToolResult {
    match job.map_err(unavailable)? {
        Some(job) => {
            let log = format!("{tool} {id}: {}", job.status);
            Ok(Done::json(job_json(&job, Asked::Read)).logged(log))
        }
        None => Err(Refusal::text("No such job.")),
    }
}

/// What the tool call did with the job it returns.
#[derive(Clone, Copy)]
enum Asked {
    Start,
    AlreadyStarted,
    Read,
}

fn job_json(job: &JobState, asked: Asked) -> Value {
    let mut value = json!({
        "job_id": job.id,
        "status": job.status,
        "exit_code": job.exit_code,
        "purpose": job.purpose,
        "command": cut(&job.command, 500),
        "started_at": job.started_at,
        "deadline": job.deadline,
        "output_tail": cut_start(&job.output_tail, TAIL_BYTES),
    });
    if let Some(error) = &job.error {
        value["error"] = json!(error);
    }
    if let Some(next) = next(job.status, asked) {
        value["next"] = json!(next);
    }
    value
}

/// What the bot should do next with a job in `status`, after `asked`.
fn next(status: JobStatus, asked: Asked) -> Option<String> {
    let asked = match asked {
        Asked::Start => Some(
            "It keeps running after this attempt. To continue when it ends, call host_job with \
             this job_id and wait true. For more output than the tail, have the command tee \
             its output into your project.",
        ),
        Asked::AlreadyStarted => Some(
            "This exact command already runs as this job; no second one was started. Wait on \
             it with host_job.",
        ),
        Asked::Read => None,
    };
    let state = match status {
        JobStatus::Cancelling => {
            Some("Its processes have not exited yet. Call host_job to see when it has ended.")
        }
        JobStatus::Lost => Some(
            "Its supervisor is gone without a record; the command may have finished or may \
             still run. Check its effects before you run it again.",
        ),
        JobStatus::Starting
        | JobStatus::Running
        | JobStatus::Completed
        | JobStatus::Failed
        | JobStatus::Cancelled => None,
    };
    match (state, asked) {
        (Some(state), Some(asked)) => Some(format!("{state} {asked}")),
        (one, other) => one.or(other).map(str::to_owned),
    }
}

fn unavailable(error: HostJobError) -> Refusal {
    tracing::warn!(%error, "host job tool failed");
    Refusal::text("UNAVAILABLE: else.bot could not read its host jobs; try again.")
}

fn text(args: &Value, key: &str) -> Option<String> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn cut(text: &str, max: usize) -> &str {
    super::tool_result::slice(text, 0, max).1
}

fn cut_start(text: &str, max: usize) -> &str {
    let mut start = text.len().saturating_sub(max);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}
