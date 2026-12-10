//! A bot's wait on a long-running job in an installed MCP (`mcp_wait`).
//!
//! The attempt names a read-only status tool and the status values that
//! mean the job still runs. It then ends and its turn waits with no
//! provider process. The watcher repeats the status call on the API host
//! and settles the wait once the status leaves those values, the checks
//! keep failing or report no status, or the deadline passes; settling
//! requeues the turn as a continuation that receives the last result.
//! A new owner message joins the waiting turn and keeps the wait on it;
//! the owner may stop it ([`stop_by_owner`]), which the bot receives like
//! any other result. The bot may cancel it ([`cancel_by_bot`]), which it
//! never receives; any other end of the turn withdraws a pending wait (a
//! trigger), except the owner's Stop of the attempt alone.
//!
//! A wait may also watch an MCP event that means the job stopped. A matching
//! event before the deadline settles the wait as `finished` without waiting
//! for the next status call. Status calls never pause for the event: a
//! server can accept a subscription and still never send it, such as T3
//! Code for a thread on a linked environment.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::types::Json;
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use super::holds::Created;
use super::{events, in_ids};

pub use crate::app::providers::McpWaitOutcome as Outcome;

pub const MIN_INTERVAL_SECONDS: u32 = 15;
pub const MAX_INTERVAL_SECONDS: u32 = 3600;
pub const MAX_TIMEOUT_MINUTES: u32 = 1440;
/// Consecutive failed checks that end a wait.
pub const MAX_FAILURES: i64 = 3;
/// Bytes of the last status result kept for the continuation.
pub const MAX_RESULT: usize = 16 * 1024;

/// A wait's lifecycle, as stored in `mcp_waits.status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, strum::IntoStaticStr)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum Status {
    Pending,
    Finished,
    Failed,
    Expired,
    /// Withdrawn with its turn or by the bot; never delivered.
    Cancelled,
    /// The owner stopped it; delivered like a result.
    Stopped,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// The status call to repeat and when to stop.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub mcp_id: String,
    pub tool: String,
    pub arguments: Value,
    pub status_pointer: String,
    pub running_values: Vec<Value>,
    pub purpose: String,
    pub interval_seconds: u32,
    pub timeout_minutes: u32,
    pub event: Option<EventSpec>,
}

/// An MCP event that means the job stopped: its type, subscription
/// arguments, and the values JSON pointers into its data must hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventSpec {
    pub name: String,
    pub arguments: Value,
    #[serde(rename = "match")]
    pub matching: Map<String, Value>,
}

/// A wait's event lifecycle, as stored in `mcp_waits.event_status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum EventStatus {
    Watching,
    /// The server skipped events, so status calls go on until one sees the
    /// job still running.
    Gap,
    /// The server refused the subscription for good; only status calls
    /// check the job.
    Dropped,
}

#[derive(Debug, Clone)]
pub struct Watched {
    pub id: Uuid,
    pub mcp_id: String,
    pub event: EventSpec,
    pub cursor: Option<String>,
}

/// A pending wait the watcher should check now.
#[derive(Debug, Clone)]
pub struct Due {
    pub id: Uuid,
    pub mcp_id: String,
    pub tool: String,
    pub arguments: Value,
    pub status_pointer: String,
    pub running_values: Vec<Value>,
    /// The event gap open when this check was chosen, which a check that
    /// sees the job running closes.
    pub gap: Option<String>,
}

/// The result of one status call.
#[derive(Debug, Clone, PartialEq)]
pub enum Check {
    Running(String),
    Finished(String),
    /// A result with no status at the pointer, so whether the job still
    /// runs is unknown. It counts as a failed check, never as finished.
    Unreadable(String),
    /// A failed call; `permanent` ends the wait at once.
    Failed {
        message: String,
        permanent: bool,
    },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CreateError {
    #[error("this attempt already waits or asked; end it and wait for the result")]
    AttemptParked,
    #[error("the request is no longer running")]
    NotRunning,
    #[error("database error")]
    Db,
}

impl From<sqlx::Error> for CreateError {
    fn from(err: sqlx::Error) -> Self {
        tracing::warn!(error = %err, "MCP wait failed");
        CreateError::Db
    }
}

pub fn bounded(text: &str) -> String {
    text[..text.floor_char_boundary(MAX_RESULT)].to_owned()
}

/// The running attempt of `turn_id` that may wait, read before any remote
/// call so a slow call cannot park a later attempt.
pub async fn caller(pool: &SqlitePool, turn_id: Uuid) -> Result<super::turns::Caller, CreateError> {
    super::turns::running_caller(pool, turn_id)
        .await?
        .ok_or(CreateError::NotRunning)
}

/// Park `attempt` of `turn_id` on `spec`, whose first check returned
/// `first` and found the job running. `subscribed` holds where the event's
/// subscription starts, or `None` when it could not start, which stores the
/// event as dropped. A retry of the same wait in this attempt returns its
/// id, and a pending wait on the same status from an earlier attempt
/// returns [`Created::Carried`]; either counts as the same only when it
/// names the same event or none.
pub async fn create(
    pool: &SqlitePool,
    turn_id: Uuid,
    attempt: i32,
    spec: &Spec,
    first: &str,
    subscribed: Option<Option<&str>>,
) -> Result<Created, CreateError> {
    type Row = (
        Uuid,
        i32,
        String,
        String,
        Json<Value>,
        String,
        Option<Json<EventSpec>>,
    );
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let caller = super::turns::asking_caller(&mut tx, turn_id)
        .await?
        .filter(|caller| caller.attempt == attempt)
        .ok_or(CreateError::NotRunning)?;
    let waits: Vec<Row> = sqlx::query_as(
        "SELECT id, attempt, mcp_id, tool, arguments, status_pointer, event FROM mcp_waits
         WHERE turn_id = ?1 AND (attempt = ?2 OR status = 'pending')",
    )
    .bind(turn_id)
    .bind(caller.attempt)
    .fetch_all(&mut *tx)
    .await?;
    let same = |(_, _, mcp_id, tool, Json(arguments), pointer, event): &&Row| {
        *mcp_id == spec.mcp_id
            && *tool == spec.tool
            && *arguments == spec.arguments
            && *pointer == spec.status_pointer
            && event.as_ref().map(|Json(event)| event) == spec.event.as_ref()
    };
    if let Some(own) = waits.iter().find(|wait| wait.1 == caller.attempt) {
        return if same(&own) {
            Ok(Created::Waiting(own.0))
        } else {
            Err(CreateError::AttemptParked)
        };
    }
    if super::turns::attempt_parked(&mut tx, turn_id, caller.attempt).await? {
        return Err(CreateError::AttemptParked);
    }
    if let Some(carried) = waits.iter().find(same) {
        return Ok(Created::Carried(carried.0));
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO mcp_waits (id, bot_id, turn_id, attempt, mcp_id, tool, arguments,
             status_pointer, running_values, purpose, interval_seconds, deadline_at,
             next_check_at, checked_at, last_result, event, event_status, event_cursor)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
             strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '+' || ?12 || ' minutes'),
             strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '+' || ?11 || ' seconds'),
             strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), ?13,
             ?14, CASE WHEN ?14 IS NULL THEN NULL WHEN ?16 THEN 'watching' ELSE 'dropped' END,
             ?15)",
    )
    .bind(id)
    .bind(caller.bot_id)
    .bind(turn_id)
    .bind(caller.attempt)
    .bind(&spec.mcp_id)
    .bind(&spec.tool)
    .bind(Json(&spec.arguments))
    .bind(&spec.status_pointer)
    .bind(Json(&spec.running_values))
    .bind(&spec.purpose)
    .bind(spec.interval_seconds)
    .bind(spec.timeout_minutes)
    .bind(bounded(first))
    .bind(spec.event.as_ref().map(Json))
    .bind(subscribed.flatten())
    .bind(subscribed.is_some())
    .execute(&mut *tx)
    .await?;
    events::turn_changed(&mut tx, caller.bot_id, turn_id).await?;
    tx.commit().await?;
    Ok(Created::Waiting(id))
}

/// Pending waits whose next check is due: the oldest of each package not
/// in `busy`, at most `limit` packages, so one package with many waits
/// cannot hide another.
pub async fn due(
    pool: &SqlitePool,
    busy: &[String],
    limit: usize,
) -> Result<Vec<Due>, sqlx::Error> {
    type Row = (
        Uuid,
        String,
        String,
        Json<Value>,
        String,
        Json<Vec<Value>>,
        Option<EventStatus>,
        Option<String>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, mcp_id, tool, arguments, status_pointer, running_values, event_status,
             event_gap FROM (
             SELECT *, row_number() OVER (PARTITION BY mcp_id ORDER BY next_check_at, id) AS rank
             FROM mcp_waits
             WHERE status = 'pending'
               AND next_check_at <= strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
               AND deadline_at > strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
               AND mcp_id NOT IN (SELECT value FROM json_each(?1))
         ) WHERE rank = 1 ORDER BY next_check_at, id LIMIT ?2",
    )
    .bind(Json(busy))
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                mcp_id,
                tool,
                Json(arguments),
                status_pointer,
                Json(running_values),
                event_status,
                event_gap,
            )| Due {
                id,
                mcp_id,
                tool,
                arguments,
                status_pointer,
                running_values,
                gap: event_gap.filter(|_| event_status == Some(EventStatus::Gap)),
            },
        )
        .collect())
}

/// Record one check of a pending wait and settle it when the job left its
/// running values, failed for good, or ran out of time. Transient failures
/// end a wait only when no event is watched for it, since the event can
/// still say the job stopped while its status tool is out. Settling requeues
/// the waiting turn. A wait no longer pending is left as it is, so a check
/// that races a cancellation changes nothing. A check that sees the job
/// running closes `wait.gap`; a check chosen before a newer gap leaves that
/// gap and its due time alone. True when it settled.
pub async fn record(pool: &SqlitePool, wait: &Due, check: &Check) -> Result<bool, sqlx::Error> {
    let (result, finished, failed, permanent) = match check {
        Check::Running(result) => (result.as_str(), false, false, false),
        Check::Finished(result) => (result.as_str(), true, false, false),
        Check::Unreadable(message) => (message.as_str(), false, true, false),
        Check::Failed { message, permanent } => (message.as_str(), false, true, *permanent),
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let settled: Option<(Uuid, Uuid, Status)> = sqlx::query_as(
        "UPDATE mcp_waits SET
             checks = checks + 1,
             checked_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'),
             failures = CASE WHEN ?3 THEN failures + 1 ELSE 0 END,
             last_result = ?2,
             status = CASE
                 WHEN ?4 THEN 'finished'
                 WHEN ?3 AND (?5 OR (failures + 1 >= ?6
                     AND coalesce(event_status = 'dropped', 1))) THEN 'failed'
                 WHEN deadline_at <= strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now') THEN 'expired'
                 ELSE 'pending' END,
             next_check_at = CASE WHEN event_status = 'gap' AND event_gap IS NOT ?7
                 THEN next_check_at
                 ELSE strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now',
                     '+' || interval_seconds || ' seconds') END,
             event_status = CASE WHEN NOT ?3 AND NOT ?4 AND event_gap = ?7
                 THEN 'watching' ELSE event_status END,
             event_gap = CASE WHEN NOT ?3 AND NOT ?4 AND event_gap = ?7
                 THEN NULL ELSE event_gap END
         WHERE id = ?1 AND status = 'pending'
         RETURNING turn_id, bot_id, status",
    )
    .bind(wait.id)
    .bind(bounded(result))
    .bind(failed)
    .bind(finished)
    .bind(permanent)
    .bind(MAX_FAILURES)
    .bind(wait.gap.as_deref())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((turn_id, bot_id, status)) = settled else {
        return Ok(false);
    };
    if status == Status::Pending {
        // The owner's row shows each check's status as it lands.
        events::turn_changed(&mut tx, bot_id, turn_id).await?;
        tx.commit().await?;
        return Ok(false);
    }
    sqlx::query(
        "UPDATE mcp_waits SET settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE id = ?1",
    )
    .bind(wait.id)
    .execute(&mut *tx)
    .await?;
    super::turns::lifecycle::continue_waiting(&mut tx, turn_id).await?;
    events::turn_changed(&mut tx, bot_id, turn_id).await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn watching(pool: &SqlitePool) -> Result<Vec<Watched>, sqlx::Error> {
    type Row = (Uuid, String, Json<EventSpec>, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, mcp_id, event, event_cursor FROM mcp_waits
         WHERE status = 'pending' AND event_status IN ('watching', 'gap')
         ORDER BY created_at, id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, mcp_id, Json(event), cursor)| Watched {
            id,
            mcp_id,
            event,
            cursor,
        })
        .collect())
}

pub async fn event_status(pool: &SqlitePool, id: Uuid) -> Result<Option<EventStatus>, sqlx::Error> {
    sqlx::query_scalar("SELECT event_status FROM mcp_waits WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventChange {
    Applied(EventStatus),
    /// The wait no longer waits, no longer watches its event, or is past
    /// its deadline, so its subscription should end.
    Ended,
}

impl From<Option<EventStatus>> for EventChange {
    fn from(status: Option<EventStatus>) -> Self {
        status.map_or(Self::Ended, Self::Applied)
    }
}

pub async fn advance(
    pool: &SqlitePool,
    id: Uuid,
    cursor: Option<&str>,
) -> Result<EventChange, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE mcp_waits SET event_cursor = ?2
         WHERE id = ?1 AND status = 'pending' AND event_status IN ('watching', 'gap')
         RETURNING event_status",
    )
    .bind(id)
    .bind(cursor)
    .fetch_optional(pool)
    .await
    .map(EventChange::from)
}

/// Save `cursor` after the server skipped events before it, and make wait
/// `id`'s status call due now. Status calls go on until one sees the job
/// running. `reset` replaces the cursor even with none, after the old one
/// stopped holding.
pub async fn open_gap(
    pool: &SqlitePool,
    id: Uuid,
    cursor: Option<&str>,
    reset: bool,
) -> Result<EventChange, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE mcp_waits SET
             event_cursor = CASE WHEN ?4 THEN ?2 ELSE coalesce(?2, event_cursor) END,
             event_status = 'gap',
             event_gap = ?3,
             next_check_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE id = ?1 AND status = 'pending' AND event_status IN ('watching', 'gap')
         RETURNING event_status",
    )
    .bind(id)
    .bind(cursor)
    .bind(Uuid::new_v4().to_string())
    .bind(reset)
    .fetch_optional(pool)
    .await
    .map(EventChange::from)
}

/// Stop watching wait `id`'s event after the server refused it for good.
pub async fn drop_event(pool: &SqlitePool, id: Uuid) -> Result<EventChange, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE mcp_waits SET event_status = 'dropped', event_gap = NULL
         WHERE id = ?1 AND status = 'pending' AND event_status IN ('watching', 'gap')
         RETURNING event_status",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map(EventChange::from)
}

/// Settle wait `id` as `finished` on a matching `event`, kept as its result,
/// and requeue its turn. A wait past its deadline is left to expire.
pub async fn settle_on_event(
    pool: &SqlitePool,
    id: Uuid,
    event: &str,
) -> Result<EventChange, sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let settled: Option<(Uuid, Uuid, EventStatus)> = sqlx::query_as(
        "UPDATE mcp_waits SET status = 'finished', last_result = ?2,
             settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE id = ?1 AND status = 'pending' AND event_status IN ('watching', 'gap')
           AND deadline_at > strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         RETURNING turn_id, bot_id, event_status",
    )
    .bind(id)
    .bind(bounded(event))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((turn_id, bot_id, status)) = settled else {
        return Ok(EventChange::Ended);
    };
    super::turns::lifecycle::continue_waiting(&mut tx, turn_id).await?;
    events::turn_changed(&mut tx, bot_id, turn_id).await?;
    tx.commit().await?;
    Ok(EventChange::Applied(status))
}

/// Settle every pending wait past its deadline without another status
/// call, and requeue its turn. Returns how many expired.
pub async fn expire(pool: &SqlitePool) -> Result<usize, sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let expired: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE mcp_waits SET status = 'expired',
             settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE status = 'pending' AND deadline_at <= strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         RETURNING turn_id, bot_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (turn_id, bot_id) in &expired {
        super::turns::lifecycle::continue_waiting(&mut tx, *turn_id).await?;
        events::turn_changed(&mut tx, *bot_id, *turn_id).await?;
    }
    tx.commit().await?;
    Ok(expired.len())
}

/// The pending waits of `turn_id`, oldest first, for the bot's context.
pub async fn in_progress(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
) -> Result<Vec<InProgress>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, mcp_id, tool, purpose, checks, checked_at, next_check_at FROM mcp_waits
         WHERE turn_id = ?1 AND status = 'pending'
         ORDER BY created_at, id",
    )
    .bind(turn_id)
    .fetch_all(&mut *conn)
    .await
}

pub use crate::app::providers::McpWaitInProgress as InProgress;

/// Bytes of the last result the owner's turn view shows.
const SHOWN_RESULT: usize = 2048;

/// A wait still checking its job, as the owner's turn view shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub id: Uuid,
    pub turn_id: Uuid,
    pub mcp_id: String,
    pub tool: String,
    pub purpose: String,
    pub status_pointer: String,
    pub interval_seconds: i64,
    pub deadline_at: String,
    pub checks: i64,
    /// The watched event's name and whether it is still watched.
    pub event: Option<(String, EventStatus)>,
    /// The job's status value in the last result, when it is readable.
    pub last_status: Option<String>,
    /// The start of the last status result.
    pub last_result: Option<String>,
    pub created_at: String,
}

impl From<&Pending> for else_wire::waits::McpWait {
    fn from(row: &Pending) -> Self {
        Self {
            id: row.id,
            mcp_id: row.mcp_id.clone(),
            tool: row.tool.clone(),
            purpose: row.purpose.clone(),
            status_pointer: row.status_pointer.clone(),
            interval_seconds: row.interval_seconds,
            deadline_at: Some(row.deadline_at.clone()),
            checks: row.checks,
            last_status: row.last_status.clone(),
            last_result: row.last_result.clone(),
            event: row.event.as_ref().map(|(name, status)| {
                use else_wire::waits::EventWatch;
                else_wire::waits::McpWaitEvent {
                    name: name.clone(),
                    status: match status {
                        EventStatus::Watching => EventWatch::Watching,
                        EventStatus::Gap => EventWatch::Gap,
                        EventStatus::Dropped => EventWatch::Dropped,
                    },
                }
            }),
            created_at: Some(row.created_at.clone()),
        }
    }
}

/// The status a tool result reports at `pointer`: from structuredContent,
/// or else from the JSON in its first text block that parses.
pub fn status_at(result: &Value, pointer: &str) -> Option<Value> {
    if let Some(found) = result
        .get("structuredContent")
        .and_then(|d| d.pointer(pointer))
    {
        return Some(found.clone());
    }
    result["content"].as_array()?.iter().find_map(|block| {
        let text = block["text"].as_str().filter(|_| block["type"] == "text")?;
        serde_json::from_str::<Value>(text)
            .ok()?
            .pointer(pointer)
            .cloned()
    })
}

/// The status a stored result reports at `pointer`, as short text.
fn shown_status(result: &str, pointer: &str) -> Option<String> {
    let result: Value = serde_json::from_str(result).ok()?;
    let text = match status_at(&result, pointer)? {
        Value::String(text) => text,
        Value::Null | Value::Array(_) | Value::Object(_) => return None,
        other => other.to_string(),
    };
    Some(text.chars().take(64).collect())
}

/// The pending waits of these turns.
pub async fn pending_for_turns(
    conn: &mut SqliteConnection,
    turn_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, Vec<Pending>>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        turn_id: Uuid,
        mcp_id: String,
        tool: String,
        purpose: String,
        interval_seconds: i64,
        deadline_at: String,
        checks: i64,
        status_pointer: String,
        last_result: Option<String>,
        event_name: Option<String>,
        event_status: Option<EventStatus>,
        created_at: String,
    }
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, turn_id, mcp_id, tool, purpose, interval_seconds, deadline_at, checks,
             status_pointer, last_result, json_extract(event, '$.name') AS event_name, event_status,
             created_at
         FROM mcp_waits
         WHERE status = 'pending'
           AND {}
         ORDER BY created_at, id",
        in_ids("turn_id", "?1")
    )))
    .bind(Json(turn_ids))
    .fetch_all(&mut *conn)
    .await?;
    let pending = rows.into_iter().map(|row| {
        let last_status = row
            .last_result
            .as_deref()
            .and_then(|result| shown_status(result, &row.status_pointer));
        Pending {
            id: row.id,
            turn_id: row.turn_id,
            mcp_id: row.mcp_id,
            tool: row.tool,
            purpose: row.purpose,
            interval_seconds: row.interval_seconds,
            deadline_at: row.deadline_at,
            checks: row.checks,
            event: row.event_name.zip(row.event_status),
            last_status,
            last_result: row
                .last_result
                .map(|result| result[..result.floor_char_boundary(SHOWN_RESULT)].to_owned()),
            created_at: row.created_at,
            status_pointer: row.status_pointer,
        }
    });
    Ok(super::holds::by_turn(pending, |wait| wait.turn_id))
}

/// The owner stops wait `id` of `bot_id`. A pending wait becomes `stopped`,
/// an outcome its turn receives, and the turn continues if nothing else
/// holds it. `None` when the bot has no such wait.
pub async fn stop_by_owner(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    id: Uuid,
) -> Result<Option<super::waits::Stop>, sqlx::Error> {
    use super::waits::Stop;
    let found: Option<(Status, Uuid)> =
        sqlx::query_as("SELECT status, turn_id FROM mcp_waits WHERE id = ?1 AND bot_id = ?2")
            .bind(id)
            .bind(bot_id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((status, turn_id)) = found else {
        return Ok(None);
    };
    Ok(Some(match status {
        Status::Stopped => Stop::Repeated { turn_id },
        Status::Pending => {
            sqlx::query(
                "UPDATE mcp_waits SET status = 'stopped',
                     settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
                 WHERE id = ?1 AND status = 'pending'",
            )
            .bind(id)
            .execute(&mut *conn)
            .await?;
            Stop::Stopped { turn_id }
        }
        Status::Finished | Status::Failed | Status::Expired | Status::Cancelled => Stop::Ended,
    }))
}

/// A wait's state when the bot's cancel returned.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Final {
    pub id: Uuid,
    pub mcp_id: String,
    pub tool: String,
    pub purpose: String,
    pub status: Status,
    pub checks: i64,
}

/// What the bot's own cancel of a wait did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cancel {
    /// It was pending and is now `cancelled`.
    Cancelled(Final),
    /// It had already ended, or this request cancelled it before; unchanged.
    Ended(Final),
    /// The request holds no such wait.
    NotFound,
    /// The request stopped running before the cancel landed, so a pending
    /// wait may be all that wakes it; the wait is left as it is.
    NotRunning,
}

/// The bot cancels wait `id` of its request `turn_id` while that request
/// runs. A pending wait becomes `cancelled`: the watcher stops checking it
/// and the turn never receives it.
pub async fn cancel_by_bot(
    pool: &SqlitePool,
    turn_id: Uuid,
    id: Uuid,
) -> Result<Cancel, sqlx::Error> {
    const COLUMNS: &str = "id, mcp_id, tool, purpose, status, checks";
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let found: Option<Final> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM mcp_waits WHERE id = ?1 AND turn_id = ?2"
    )))
    .bind(id)
    .bind(turn_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(found) = found else {
        return Ok(Cancel::NotFound);
    };
    if found.status != Status::Pending {
        return Ok(Cancel::Ended(found));
    }
    let Some(caller) = super::turns::asking_caller(&mut tx, turn_id).await? else {
        return Ok(Cancel::NotRunning);
    };
    let cancelled: Final = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE mcp_waits SET status = 'cancelled',
             settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE id = ?1 AND status = 'pending'
         RETURNING {COLUMNS}"
    )))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    events::turn_changed(&mut tx, caller.bot_id, turn_id).await?;
    tx.commit().await?;
    Ok(Cancel::Cancelled(cancelled))
}

/// Settled waits of `turn_id` that no attempt has received yet.
pub async fn undelivered(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
) -> Result<Vec<Outcome>, sqlx::Error> {
    type Row = (Uuid, String, String, String, Status, i64, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, mcp_id, tool, purpose, status, checks, last_result FROM mcp_waits
         WHERE turn_id = ?1 AND delivered_attempt IS NULL
           AND status IN ('finished', 'failed', 'expired', 'stopped')
         ORDER BY created_at, id",
    )
    .bind(turn_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, mcp_id, tool, purpose, status, checks, result)| Outcome {
                id,
                mcp_id,
                tool,
                purpose,
                status,
                checks,
                result,
            },
        )
        .collect())
}

/// Withdraw the pending waits of `turn_id`, whose turn ends without a
/// status change that the trigger would see.
pub async fn withdraw_for_turn(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE mcp_waits SET status = 'cancelled',
             settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE turn_id = ?1 AND status = 'pending'",
    )
    .bind(turn_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
