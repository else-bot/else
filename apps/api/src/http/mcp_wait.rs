//! `mcp_wait`: park a request on a long-running job in an installed MCP,
//! and the watcher that repeats its status call until the job stops, or
//! wakes on an MCP event that says it did.

mod events;

use crate::app::tools::ToolId;
use crate::http::tool_result::{Done, Refusal, ToolResult};
use std::sync::Arc;
use std::time::Duration;

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::AppState;
use super::guest_tools::approval::approve_card;
use super::shared_mcp::{PURPOSE_MAX, oversized_purpose};
use crate::app::questions::{ApprovalKind, Effect};
use crate::db::mcp_waits::{self, Check, CreateError, Due, EventSpec, EventStatus, Spec};
use crate::grants::Grant;
use crate::http::waits::{Next, waited};
use crate::mcp::{Error, Guard, Library, PackageId};
use uuid::Uuid;

const NAME: &str = ToolId::McpWait.def().name;

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const CONCURRENT_CHECKS: usize = 4;
/// Event subscriptions held at once; other event waits use status calls.
const MAX_SUBSCRIPTIONS: usize = 32;
const MAX_MATCHES: usize = 8;

pub fn schema() -> Value {
    json!({
        "description": "Park until a job you started through mcp_request stops; never poll or block \
            (such as t3_thread_wait). Name the MCP's read-only status tool (such as task_status), \
            its arguments, a JSON pointer to the status and the values meaning it still runs. \
            Call events/list first and pass an event meaning the job stopped, such as \
            thread.run_settled. Works in delegated tasks. Other tools fail NOT_REPEATABLE.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": { "type": "string", "pattern": "^[a-z][a-z0-9-]{0,63}$",
                        "description": "The installed MCP's id, such as t3-code; not a name for the wait." },
                "tool": { "type": "string", "minLength": 1, "maxLength": 200,
                          "description": "The MCP's read-only status tool, such as task_status." },
                "arguments": { "type": "object",
                               "description": "The status tool's arguments, such as the job id." },
                "status_pointer": { "type": "string", "maxLength": 200,
                                    "description": "JSON pointer to the status in the result, such as /workState." },
                "running_values": { "type": "array", "minItems": 1, "maxItems": 16,
                                    "description": "Status values that mean the job still runs, such as [\"working\"]." },
                "effect": { "type": "string", "enum": ["local", "destructive", "external"],
                            "description": "What the first status call does, as for mcp_request: local for \
                                a read or routine reversible work; destructive or external asks the \
                                owner to approve this exact call first and returns parked." },
                "purpose": { "type": "string", "minLength": 1, "maxLength": 300,
                             "description": "A short label for the job, such as \"Review of PR 42\"; at most 300 bytes." },
                "interval_seconds": { "type": "integer",
                                      "minimum": mcp_waits::MIN_INTERVAL_SECONDS,
                                      "maximum": mcp_waits::MAX_INTERVAL_SECONDS,
                                      "description": "Seconds between status calls; default 60." },
                "timeout_minutes": { "type": "integer", "minimum": 1,
                                     "maximum": mcp_waits::MAX_TIMEOUT_MINUTES,
                                     "description": "When to stop waiting; default 240." },
                "event": {
                    "type": "object",
                    "description": "An event type from mcp_request events/list that means the job \
                        stopped, such as T3 Code's thread.run_settled. else.bot wakes on it; the \
                        status tool stays the fallback.",
                    "properties": {
                        "name": { "type": "string", "minLength": 1, "maxLength": 200 },
                        "arguments": { "type": "object",
                                       "description": "Subscription arguments per the event's inputSchema, such as {\"threadIds\":[\"...\"]}." },
                        "match": { "type": "object", "maxProperties": MAX_MATCHES,
                                   "description": "JSON pointers into the event's data and the values they must equal, such as {\"/threadId\":\"...\"}." },
                    },
                    "required": ["name"],
                    "additionalProperties": false,
                },
            },
            "required": ["id", "tool", "status_pointer", "running_values", "effect", "purpose"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false },
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    id: PackageId,
    tool: String,
    arguments: Option<Value>,
    status_pointer: String,
    running_values: Vec<Value>,
    effect: Effect,
    purpose: String,
    interval_seconds: Option<u32>,
    timeout_minutes: Option<u32>,
    event: Option<EventArgs>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventArgs {
    name: String,
    arguments: Option<Value>,
    #[serde(rename = "match")]
    matching: Option<serde_json::Map<String, Value>>,
}

/// The spec, and the approval its first call needs, if any.
fn parse(args: &Value) -> Result<(Spec, Option<ApprovalKind>), String> {
    let args: Args = serde_json::from_value(args.clone())
        .map_err(|_| "Use id, tool, status_pointer, running_values, effect and purpose, with optional arguments, interval_seconds, timeout_minutes and event.".to_owned())?;
    let approval = args.effect.approval();
    let text = |s: &str, max: usize| !s.trim().is_empty() && s.len() <= max && !s.contains('\0');
    if !text(&args.tool, 200) {
        return Err("tool is the status tool's name.".into());
    }
    if let Some(error) = oversized_purpose(&args.purpose) {
        return Err(error);
    }
    if !text(&args.purpose, PURPOSE_MAX) {
        return Err("purpose is a short label of text.".into());
    }
    if !(args.status_pointer.is_empty() || args.status_pointer.starts_with('/'))
        || args.status_pointer.len() > 200
    {
        return Err("status_pointer is a JSON pointer such as /status.".into());
    }
    if !(1..=16).contains(&args.running_values.len()) {
        return Err("running_values lists 1 to 16 status values.".into());
    }
    let arguments = args.arguments.unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return Err("arguments is an object.".into());
    }
    let interval_seconds = args.interval_seconds.unwrap_or(60);
    if !(mcp_waits::MIN_INTERVAL_SECONDS..=mcp_waits::MAX_INTERVAL_SECONDS)
        .contains(&interval_seconds)
    {
        return Err("interval_seconds is 15 to 3600.".into());
    }
    let timeout_minutes = args.timeout_minutes.unwrap_or(240);
    if !(1..=mcp_waits::MAX_TIMEOUT_MINUTES).contains(&timeout_minutes) {
        return Err("timeout_minutes is 1 to 1440.".into());
    }
    let event = match args.event {
        None => None,
        Some(event) => {
            if !text(&event.name, 200) {
                return Err("event.name is an event type from events/list.".into());
            }
            let arguments = event.arguments.unwrap_or_else(|| json!({}));
            if !arguments.is_object() {
                return Err("event.arguments is an object.".into());
            }
            let matching = event.matching.unwrap_or_default();
            if matching.len() > MAX_MATCHES
                || matching
                    .keys()
                    .any(|p| !(p.is_empty() || p.starts_with('/')) || p.len() > 200)
            {
                return Err(
                    "event.match maps at most 8 JSON pointers such as /threadId to values.".into(),
                );
            }
            Some(EventSpec {
                name: event.name,
                arguments,
                matching,
            })
        }
    };
    let spec = Spec {
        mcp_id: args.id.into(),
        tool: args.tool,
        arguments,
        status_pointer: args.status_pointer,
        running_values: args.running_values,
        purpose: args.purpose.trim().to_owned(),
        interval_seconds,
        timeout_minutes,
        event,
    };
    Ok((spec, approval))
}

fn classify(result: &Value, pointer: &str, running: &[Value]) -> Check {
    let text = result.to_string();
    if result["isError"] == true {
        return Check::Failed {
            message: text,
            permanent: false,
        };
    }
    match crate::db::mcp_waits::status_at(result, pointer) {
        Some(status) if running.contains(&status) => Check::Running(text),
        None | Some(Value::Null) => Check::Unreadable(format!(
            "UNREADABLE_STATUS: the result has no status at {pointer}, so whether the job \
             still runs is unknown. Result: {text}"
        )),
        Some(_) => Check::Finished(text),
    }
}

/// One status call. `None` while the MCP library is paused for
/// maintenance, which does not count against the wait.
async fn check(
    library: &Library,
    guard: Guard,
    mcp_id: &str,
    tool: &str,
    arguments: &Value,
    pointer: &str,
    running: &[Value],
) -> Option<Check> {
    let id = match PackageId::try_from(mcp_id.to_owned()) {
        Ok(id) => id,
        Err(message) => {
            return Some(Check::Failed {
                message: message.into(),
                permanent: true,
            });
        }
    };
    let params = json!({ "name": tool, "arguments": arguments });
    match library
        .request(&id, "tools/call".into(), params, guard)
        .await
    {
        Ok(result) => Some(classify(&result, pointer, running)),
        Err(Error::Paused) => None,
        Err(error) => Some(Check::Failed {
            message: error.to_string(),
            permanent: !matches!(
                error,
                Error::Connection
                    | Error::Http(_)
                    | Error::Timeout
                    | Error::Io(_)
                    | Error::Refused
                    | Error::Replaced
            ),
        }),
    }
}

const MAX_TOOL_PAGES: usize = 20;

/// Whether repeating `tool` adds no effect by the server's own explicit
/// annotations: read-only, or non-destructive and idempotent. Missing
/// annotations default to unsafe in MCP, and so do they here.
fn repeatable(tool: &Value) -> bool {
    let hints = &tool["annotations"];
    hints["readOnlyHint"] == true
        || (hints["destructiveHint"] == false && hints["idempotentHint"] == true)
}

/// Find `tool` in the server's paginated tool list.
async fn listed_tool(
    library: &Library,
    guard: &Guard,
    id: &PackageId,
    tool: &str,
) -> Result<Option<Value>, Error> {
    let mut params = json!({});
    for _ in 0..MAX_TOOL_PAGES {
        let page = library
            .request(id, "tools/list".into(), params, guard.clone())
            .await?;
        if let Some(found) = page["tools"]
            .as_array()
            .and_then(|tools| tools.iter().find(|t| t["name"] == tool))
        {
            return Ok(Some(found.clone()));
        }
        match page["nextCursor"].as_str() {
            Some(cursor) if !cursor.is_empty() => params = json!({ "cursor": cursor }),
            _ => break,
        }
    }
    Ok(None)
}

/// Why a status tool may not be called now. `Paused` passes with the
/// maintenance window; `permanent` when asking again cannot help.
enum Unqualified {
    Paused,
    Refused { message: String, permanent: bool },
}

/// else.bot repeats the status call without the bot, so only a tool whose
/// server currently declares repeating it safe may be called. Checked when
/// the wait starts and before every repeat, since a package can be replaced
/// or its server upgraded while a wait is pending. Returns `guard` bound to
/// the connection the tool qualified on, for the status call: `approved`
/// when the owner approved the call on one, else the current one.
async fn qualify(
    library: &Library,
    guard: Guard,
    approved: Option<String>,
    mcp_id: &str,
    tool: &str,
) -> Result<Guard, Unqualified> {
    let refuse = |message: String, permanent: bool| Unqualified::Refused { message, permanent };
    let id = PackageId::try_from(mcp_id.to_owned()).map_err(|m| refuse(m.into(), true))?;
    let listed = match library.read(&id).await {
        Ok(package) => {
            let guard = guard.on_revision(approved.unwrap_or_else(|| package.revision()));
            listed_tool(library, &guard, &id, tool)
                .await
                .map(|found| (found, guard))
        }
        Err(error) => Err(error),
    };
    match listed {
        Ok((Some(found), guard)) if repeatable(&found) => Ok(guard),
        Ok((Some(_), _)) => Err(refuse(
            format!(
                "NOT_REPEATABLE: {mcp_id} does not declare {tool} read-only, or non-destructive \
                 and idempotent, so else.bot will not repeat it. Do not poll it yourself: \
                 reply with the job id and how to check it later."
            ),
            true,
        )),
        Ok((None, _)) => Err(refuse(format!("{mcp_id} has no tool named {tool}."), true)),
        Err(Error::Paused) => Err(Unqualified::Paused),
        Err(error) => Err(refuse(
            format!("Listing the MCP's tools failed: {error}"),
            !matches!(
                error,
                Error::Connection
                    | Error::Http(_)
                    | Error::Timeout
                    | Error::Io(_)
                    | Error::Refused
                    | Error::Replaced
            ),
        )),
    }
}

pub fn cancel_schema() -> Value {
    json!({
        "description": "Stop waiting on a job you parked on with mcp_wait. else.bot stops its \
            checks and no result arrives. The job itself keeps running; to stop it, call the \
            MCP's own cancel or interrupt tool with mcp_request. A wait that already ended \
            returns its final status unchanged.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "wait_id": { "type": "string", "format": "uuid",
                             "description": "The id of an mcp_wait in [else.bot MCP jobs in progress]." },
            },
            "required": ["wait_id"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
                         "idempotentHint": true, "openWorldHint": false },
    })
}

pub(crate) async fn cancel(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let Some(id) = args["wait_id"]
        .as_str()
        .and_then(|s| s.parse::<Uuid>().ok())
    else {
        return Err(Refusal::text(
            "wait_id is the id of an mcp_wait in [else.bot MCP jobs in progress].",
        ));
    };
    let result = |wait: &mcp_waits::Final, next: &str| {
        json!({
            "wait_id": wait.id,
            "status": wait.status.as_str(),
            "mcp": wait.mcp_id,
            "tool": wait.tool,
            "purpose": wait.purpose,
            "checks": wait.checks,
            "next": next,
        })
    };
    match mcp_waits::cancel_by_bot(&state.db, grant.turn_id, id).await {
        Ok(mcp_waits::Cancel::Cancelled(wait)) => Ok(Done::json(result(
            &wait,
            "No result will arrive. The job may still be running in the MCP.",
        ))
        .logged(format!("mcp_wait {id} cancelled"))),
        Ok(mcp_waits::Cancel::Ended(wait)) => Ok(Done::json(result(
            &wait,
            "This wait had already ended; nothing changed.",
        ))),
        Ok(mcp_waits::Cancel::NotFound) => Err(Refusal::text(
            "NOT_FOUND: this request has no mcp_wait with that id.",
        )),
        Ok(mcp_waits::Cancel::NotRunning) => Err(Refusal::text(
            "NOT_RUNNING: this request is no longer running; the wait was not cancelled.",
        )),
        Err(error) => {
            tracing::warn!(%error, "cancelling an MCP wait failed");
            Err(Refusal::text("The wait store failed. Try again."))
        }
    }
}

pub(crate) async fn call(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    park(state, grant, args).await.map_err(Refusal::enveloped)
}

async fn park(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let (spec, approval) = match parse(args) {
        Ok(parsed) => parsed,
        Err(message) => return Err(Refusal::text(message)),
    };
    let library = &state.mcps;
    let log = format!("{} {} on {}", NAME, spec.tool, spec.mcp_id);
    let caller = match mcp_waits::caller(&state.db, grant.turn_id).await {
        Ok(caller) => caller,
        Err(error) => return refused(error, &log),
    };
    let mut approved = None;
    let note = match approval {
        None => String::new(),
        Some(kind) => {
            // The approval holds only for this connection, so a replaced
            // MCP asks again.
            let revision = match PackageId::try_from(spec.mcp_id.clone()) {
                Ok(id) => match library.read(&id).await {
                    Ok(package) => package.revision(),
                    Err(error) => return Err(Refusal::text(error.to_string()).logged(log)),
                },
                Err(message) => return Err(Refusal::text(message).logged(log)),
            };
            let mut bound = args.clone();
            bound["connection_revision"] = json!(revision);
            approved = Some(revision);
            let title = format!("Check {} on {} until it finishes", spec.tool, spec.mcp_id);
            let context = format!(
                "{}\n\nMCP: {} / {} ({}). else.bot calls it now and then every {} seconds \
                 for up to {} minutes with these arguments:\n{}",
                spec.purpose,
                spec.mcp_id,
                spec.tool,
                kind.as_str(),
                spec.interval_seconds,
                spec.timeout_minutes,
                spec.arguments,
            );
            approve_card(
                state,
                grant,
                ToolId::McpWait.def(),
                &bound,
                kind,
                title,
                context,
            )
            .await?
            .map(|n| format!("; {n}"))
            .unwrap_or_default()
        }
    };
    let live = crate::http::shared_mcp::while_live(state, grant);
    let guard = match qualify(library, live, approved, &spec.mcp_id, &spec.tool).await {
        Ok(guard) => guard,
        Err(Unqualified::Paused) => {
            return Err(Refusal::text(Error::Paused.to_string()).logged(log));
        }
        Err(Unqualified::Refused { message, .. }) => {
            return Err(Refusal::text(format!("{message} Nothing waits."))
                .logged(format!("{log} refused{note}")));
        }
    };
    // The subscription's start comes before the first status call, so
    // when the server returns a cursor, an event between the two is replayed.
    let watch = match &spec.event {
        None => None,
        Some(event) => Some(events::start(library, &guard, &spec.mcp_id, event).await),
    };
    let first = check(
        library,
        guard,
        &spec.mcp_id,
        &spec.tool,
        &spec.arguments,
        &spec.status_pointer,
        &spec.running_values,
    )
    .await;
    let first = match first {
        None => return Err(Refusal::text(Error::Paused.to_string()).logged(log)),
        Some(Check::Failed { message, .. }) => {
            return Err(Refusal::text(format!(
                "The status call failed, so nothing waits: {}",
                mcp_waits::bounded(&message)
            ))
            .logged(format!("{log} failed{note}")));
        }
        Some(Check::Unreadable(message)) => {
            return Err(Refusal::text(format!(
                "{} Nothing waits. Point status_pointer at the status in this result and call \
                     mcp_wait again.",
                mcp_waits::bounded(&message)
            ))
            .logged(format!("{log} unreadable{note}")));
        }
        Some(Check::Finished(result)) => {
            let result = serde_json::from_str(&result).unwrap_or(Value::String(result));
            return Ok(Done::json(json!({
                "status": "finished",
                "result": result,
                "next": "The job is no longer running; nothing waits. Continue with this result.",
            }))
            .logged(format!("{log} already finished{note}")));
        }
        Some(Check::Running(result)) => result,
    };
    let subscribed = match &watch {
        Some(Ok(cursor)) => Some(cursor.as_deref()),
        Some(Err(_)) | None => None,
    };
    let created = match mcp_waits::create(
        &state.db,
        grant.turn_id,
        caller.attempt,
        &spec,
        &first,
        subscribed,
    )
    .await
    {
        Ok(created) => created,
        Err(error) => return refused(error, &log),
    };
    let mut value = waited(
        state,
        grant.turn_id,
        created,
        caller.owner_conversation,
        &NEXT,
    )
    .await;
    if spec.event.is_some() {
        let watching = mcp_waits::event_status(&state.db, created.id()).await;
        value["event"] = match (watching, &watch) {
            (Ok(Some(EventStatus::Watching | EventStatus::Gap)), _) => {
                json!({ "status": "watching" })
            }
            (watching, watch) => {
                let reason = match (watching, watch) {
                    (_, Some(Err(failure))) => failure.message().to_owned(),
                    (Ok(Some(EventStatus::Dropped)), _) => {
                        "The MCP server refused the event subscription.".to_owned()
                    }
                    _ => "This wait was parked without an event.".to_owned(),
                };
                json!({
                    "status": "unavailable",
                    "reason": mcp_waits::bounded(&reason),
                    "next": "else.bot checks the status tool instead; nothing else to do.",
                })
            }
        };
    }
    let log = format!("{log} {} {}{note}", created.status(), created.id());
    Ok(Done::json(value).parked(created.parked()).logged(log))
}

const NEXT: Next = Next {
    waiting_owner: "Tell the owner briefly what you are waiting for and end this attempt now. Do \
                    not poll or call more tools; else.bot checks the job and continues this \
                    request with its result.",
    waiting_task: "End this attempt now without a reply. Do not poll or call more tools; else.bot \
                   checks the job and continues this task with its result. The delegating bot \
                   keeps waiting and receives your reply only when the task ends.",
    carried_owner: "This request already waits on this job; no new wait was added. Answer the \
                    owner briefly and end this attempt now. Do not poll or call more tools; \
                    else.bot checks the job and continues this request with its result.",
    carried_task: "This task already waits on this job; no new wait was added. End this attempt \
                   now without a reply. Do not poll or call more tools; else.bot checks the job \
                   and continues this task with its result.",
};

fn refused(error: CreateError, log: &str) -> ToolResult {
    let code = match error {
        CreateError::AttemptParked => "ATTEMPT_PARKED",
        CreateError::NotRunning => "NOT_RUNNING",
        CreateError::Db => "UNAVAILABLE",
    };
    Err(Refusal::text(format!("{code}: {error}")).logged(format!("{log} refused")))
}

async fn check_and_record(state: Arc<AppState>, wait: Due) {
    let library = &state.mcps;
    let result = match qualify(library, Guard::unbound(), None, &wait.mcp_id, &wait.tool).await {
        Ok(guard) => {
            let checked = check(
                library,
                guard,
                &wait.mcp_id,
                &wait.tool,
                &wait.arguments,
                &wait.status_pointer,
                &wait.running_values,
            )
            .await;
            match checked {
                Some(result) => result,
                None => return,
            }
        }
        Err(Unqualified::Paused) => return,
        Err(Unqualified::Refused { message, permanent }) => Check::Failed { message, permanent },
    };
    match mcp_waits::record(&state.db, &wait, &result).await {
        Ok(true) => state.scheduler.wake(),
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(wait = %wait.id, %error, "recording an MCP wait check failed");
        }
    }
}

/// Check due waits until `stop`. Each package has at most one check in
/// flight, since its actor serves requests one at a time, so a slow server
/// holds one slot. Each event wait gets one subscription task, and a wait
/// whose subscription is live needs no status calls. Waits are durable: a
/// restart picks up where the last check or event left off, and stopping
/// abandons checks and subscriptions in flight.
pub async fn run(state: Arc<AppState>, stop: CancellationToken) {
    let mut checks = JoinSet::new();
    let mut busy: HashMap<tokio::task::Id, String> = HashMap::new();
    let mut subscriptions = JoinSet::new();
    let mut watched: HashMap<tokio::task::Id, Uuid> = HashMap::new();
    let mut by_wait: HashMap<Uuid, tokio::task::AbortHandle> = HashMap::new();
    let (report, mut reports) = mpsc::channel(64);
    let mut live: HashSet<Uuid> = HashSet::new();
    let mut scan = tokio::time::interval(SCAN_INTERVAL);
    scan.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            Some(done) = checks.join_next_with_id() => {
                let id = match done {
                    Ok((id, ())) => id,
                    Err(error) => error.id(),
                };
                busy.remove(&id);
                continue;
            }
            Some(ended) = subscriptions.join_next_with_id() => {
                let id = match ended {
                    Ok((id, ())) => id,
                    Err(error) => error.id(),
                };
                if let Some(wait) = watched.remove(&id) {
                    by_wait.remove(&wait);
                    live.remove(&wait);
                }
                continue;
            }
            Some(events::Liveness { task, live: now }) = reports.recv() => {
                if let Some(&wait) = watched.get(&task) {
                    if now {
                        live.insert(wait);
                    } else {
                        live.remove(&wait);
                    }
                }
                continue;
            }
            _ = scan.tick() => {}
        }
        match mcp_waits::expire(&state.db).await {
            Ok(0) => {}
            Ok(_) => state.scheduler.wake(),
            Err(error) => tracing::warn!(%error, "expiring MCP waits failed"),
        }
        match mcp_waits::watching(&state.db).await {
            Ok(waits) => {
                let current: HashSet<Uuid> = waits.iter().map(|w| w.id).collect();
                for (wait, task) in &by_wait {
                    if !current.contains(wait) {
                        task.abort();
                    }
                }
                for wait in waits {
                    let id = wait.id;
                    if by_wait.contains_key(&id) || by_wait.len() >= MAX_SUBSCRIPTIONS {
                        continue;
                    }
                    let task =
                        subscriptions.spawn(events::watch(state.clone(), wait, report.clone()));
                    watched.insert(task.id(), id);
                    by_wait.insert(id, task);
                }
            }
            Err(error) => tracing::warn!(%error, "listing MCP event waits failed"),
        }
        let free = CONCURRENT_CHECKS.saturating_sub(checks.len());
        if free == 0 {
            continue;
        }
        let busy_packages: Vec<String> = busy.values().cloned().collect();
        let live_waits: Vec<Uuid> = live.iter().copied().collect();
        let due = match mcp_waits::due(&state.db, &busy_packages, &live_waits, free).await {
            Ok(due) => due,
            Err(error) => {
                tracing::warn!(%error, "listing due MCP waits failed");
                continue;
            }
        };
        for wait in due {
            let mcp_id = wait.mcp_id.clone();
            let task = checks.spawn(check_and_record(state.clone(), wait));
            busy.insert(task.id(), mcp_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_comes_from_structured_content_or_the_first_json_text_block() {
        let running = [json!("working"), json!("waiting_for_children")];
        let structured = json!({ "structuredContent": { "workState": "working" },
                                 "content": [{ "type": "text", "text": "{\"workState\":\"result_available\"}" }] });
        assert!(matches!(
            classify(&structured, "/workState", &running),
            Check::Running(_)
        ));
        let text = json!({ "content": [{ "type": "text", "text": "Task state" },
                                       { "type": "text", "text": "{\"workState\":\"result_available\"}" }] });
        assert!(matches!(
            classify(&text, "/workState", &running),
            Check::Finished(_)
        ));
        for unreadable in [
            json!({ "content": [{ "type": "text", "text": "no json" }] }),
            json!({ "structuredContent": {} }),
            json!({ "structuredContent": { "workState": null } }),
            json!({ "structuredContent": { "work_state": "working" } }),
        ] {
            assert!(
                matches!(
                    classify(&unreadable, "/workState", &running),
                    Check::Unreadable(ref message) if message.starts_with("UNREADABLE_STATUS")
                ),
                "{unreadable}"
            );
        }
        let null_running = [Value::Null, json!("working")];
        assert!(matches!(
            classify(
                &json!({ "structuredContent": { "workState": null } }),
                "/workState",
                &null_running
            ),
            Check::Running(_)
        ));
        assert!(matches!(
            classify(
                &json!({ "structuredContent": {} }),
                "/workState",
                &null_running
            ),
            Check::Unreadable(_)
        ));
        let error = json!({ "isError": true, "content": [] });
        assert!(matches!(
            classify(&error, "/workState", &running),
            Check::Failed {
                permanent: false,
                ..
            }
        ));
    }

    #[test]
    fn only_tools_declared_safe_to_repeat_are_waited_on() {
        let t3_task_status = json!({ "annotations": { "readOnlyHint": false,
            "destructiveHint": false, "idempotentHint": true } });
        assert!(repeatable(&t3_task_status));
        assert!(repeatable(
            &json!({ "annotations": { "readOnlyHint": true } })
        ));
        for unsafe_tool in [
            json!({}),
            json!({ "annotations": { "idempotentHint": true } }),
            json!({ "annotations": { "destructiveHint": false } }),
            json!({ "annotations": { "destructiveHint": true, "idempotentHint": true } }),
        ] {
            assert!(!repeatable(&unsafe_tool), "{unsafe_tool}");
        }
    }

    #[test]
    fn bots_learn_the_attempt_deadline_and_what_to_use_instead_of_polling() {
        let wait = schema()["description"].as_str().unwrap().to_owned();
        for needle in [
            "t3_thread_wait",
            "task_status",
            "NOT_REPEATABLE",
            "delegated tasks",
        ] {
            assert!(wait.contains(needle), "mcp_wait lacks {needle}: {wait}");
        }
        let request = crate::http::tool_defs::definition(ToolId::McpRequest.def());
        assert!(
            request["description"]
                .as_str()
                .unwrap()
                .contains("mcp_wait")
        );
        // The deadline is stated once, in the instructions every turn gets.
        let mut input = crate::providers::cli::session::tests::input();
        input.delegation.origin = crate::app::providers::Origin::OwnerRequest;
        let rules = crate::providers::prompt::instructions(&input, "/p");
        let minutes = crate::providers::cli::attempt::TURN_DEADLINE.as_secs() / 60;
        assert!(
            rules.contains(&format!("ends after {minutes} minutes")),
            "{rules}"
        );
        assert!(rules.contains("mcp_wait"));
    }

    #[test]
    fn arguments_are_bounded() {
        let base = json!({ "id": "t3-code", "tool": "task_status", "arguments": { "taskId": "a" },
                           "status_pointer": "/workState", "running_values": ["working"],
                           "effect": "local", "purpose": "Review the PR when the task ends." });
        let (spec, approval) = parse(&base).unwrap();
        assert_eq!((spec.interval_seconds, spec.timeout_minutes), (60, 240));
        assert!(approval.is_none());
        for (field, value) in [
            ("interval_seconds", json!(5)),
            ("timeout_minutes", json!(0)),
            ("status_pointer", json!("workState")),
            ("running_values", json!([])),
            ("arguments", json!("a")),
            ("purpose", json!(" ")),
            ("extra", json!(true)),
            ("effect", json!("none")),
        ] {
            let mut args = base.clone();
            args[field] = value;
            assert!(parse(&args).is_err(), "{field}");
        }
        let mut args = base.clone();
        args["purpose"] = json!("p".repeat(940));
        assert_eq!(
            parse(&args).err().as_deref(),
            Some("purpose is 940 bytes; the limit is 300. Give a short label for the job.")
        );
    }
}
