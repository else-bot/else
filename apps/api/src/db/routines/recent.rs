//! A routine's latest runs and what each cost: its check's outcome, how long
//! its check and turn ran, and the tokens and tool calls its turn recorded.

use chrono::{DateTime, Utc};
use sqlx::SqliteConnection;
use uuid::Uuid;

use super::{CheckColumns, LastCheck, Report, RunState, Skip, check_columns};
use crate::db::turns::TurnStatus;

/// Runs listed per routine.
const RECENT_RUNS: i64 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentRun {
    pub due_at: DateTime<Utc>,
    pub state: RunState,
    pub check: Option<LastCheck>,
    pub duration_ms: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub tool_calls: Option<i64>,
}

impl From<&RecentRun> for else_wire::routines::RecentRun {
    fn from(run: &RecentRun) -> Self {
        Self {
            due_at: run.due_at,
            status: run.state.into(),
            skip_reason: match run.state {
                RunState::Skipped(skip) => Some(skip.into()),
                _ => None,
            },
            check: run.check.as_ref().map(Into::into),
            duration_ms: run.duration_ms,
            input_tokens: run.input_tokens,
            output_tokens: run.output_tokens,
            tool_calls: run.tool_calls,
        }
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    due_at: DateTime<Utc>,
    skip_reason: Option<Skip>,
    report: Report,
    turn_status: Option<TurnStatus>,
    #[sqlx(flatten)]
    check: CheckColumns,
    admitted_at: DateTime<Utc>,
    check_finished_at: Option<DateTime<Utc>>,
    turn_finished_at: Option<DateTime<Utc>>,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    tool_calls: Option<i64>,
}

impl From<Row> for RecentRun {
    fn from(row: Row) -> Self {
        let state = RunState::of(row.turn_status, row.skip_reason, Some(row.report));
        let check = row.check.last();
        // From admission, so the time a turn spent parked on a job, and
        // every attempt, counts.
        let ended_at = match state {
            RunState::Turn(_) | RunState::NoNews => row.turn_finished_at,
            RunState::Checking => None,
            RunState::Skipped(_) => Some(row.check_finished_at.unwrap_or(row.admitted_at)),
        };
        let duration_ms = ended_at.map(|ended| (ended - row.admitted_at).num_milliseconds().max(0));
        let skipped = matches!(state, RunState::Skipped(_));
        let cost = |value: Option<i64>| if skipped { Some(0) } else { value };
        Self {
            due_at: row.due_at,
            state,
            check,
            duration_ms,
            input_tokens: cost(row.input_tokens),
            output_tokens: cost(row.output_tokens),
            tool_calls: cost(row.tool_calls),
        }
    }
}

/// The latest [`RECENT_RUNS`] runs of the bot's current routine, newest
/// first; `None` when the bot has no such routine.
pub async fn recent_runs(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    routine_id: Uuid,
) -> Result<Option<Vec<RecentRun>>, sqlx::Error> {
    let current: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM routines WHERE id = ?1 AND bot_id = ?2 AND deleted_at IS NULL",
    )
    .bind(routine_id)
    .bind(bot_id)
    .fetch_optional(&mut *conn)
    .await?;
    if current.is_none() {
        return Ok(None);
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT rr.due_at, rr.skip_reason, rr.report, t.status AS turn_status, ",
        check_columns!(),
        ",
            rr.created_at AS admitted_at, lj.finished_at AS check_finished_at,
            t.finished_at AS turn_finished_at,
            t.input_tokens, t.output_tokens, t.tool_calls
         FROM routine_runs rr
         LEFT JOIN turns t ON t.id = rr.turn_id
         LEFT JOIN guest_jobs lj ON lj.id = rr.check_job_id
         LEFT JOIN guest_job_outputs lo ON lo.job_id = lj.id
         WHERE rr.routine_id = ?1
         ORDER BY rr.due_at DESC
         LIMIT ?2"
    ))
    .bind(routine_id)
    .bind(RECENT_RUNS)
    .fetch_all(conn)
    .await?;
    Ok(Some(rows.into_iter().map(Into::into).collect()))
}
