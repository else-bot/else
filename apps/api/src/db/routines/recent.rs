//! A routine's latest runs and what each cost: its check's outcome, how long
//! its check and turn ran, and the tokens and tool calls its turn recorded.

use std::collections::HashMap;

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
    routine_id: Uuid,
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

/// Whose runs to read.
pub(super) enum Of {
    /// Each current routine of the bot.
    Bot(Uuid),
    Routine(Uuid),
}

/// The latest [`RECENT_RUNS`] runs of each routine, newest first.
pub(super) async fn recent_runs(
    conn: &mut SqliteConnection,
    of: Of,
) -> Result<HashMap<Uuid, Vec<RecentRun>>, sqlx::Error> {
    let (filter, id) = match of {
        Of::Bot(bot_id) => ("r.bot_id = ?1 AND r.deleted_at IS NULL", bot_id),
        Of::Routine(routine_id) => ("r.id = ?1", routine_id),
    };
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        concat!(
            "SELECT rr.routine_id, rr.due_at, rr.skip_reason, rr.report,
                t.status AS turn_status, ",
            check_columns!(),
            ",
                rr.created_at AS admitted_at, lj.finished_at AS check_finished_at,
                t.finished_at AS turn_finished_at,
                t.input_tokens, t.output_tokens, t.tool_calls
         FROM routines r
         JOIN routine_runs rr ON rr.id IN (SELECT x.id FROM routine_runs x
                                           WHERE x.routine_id = r.id
                                           ORDER BY x.due_at DESC LIMIT ?2)
         LEFT JOIN turns t ON t.id = rr.turn_id
         LEFT JOIN guest_jobs lj ON lj.id = rr.check_job_id
         LEFT JOIN guest_job_outputs lo ON lo.job_id = lj.id
         WHERE {filter}
         ORDER BY rr.routine_id, rr.due_at DESC"
        ),
        filter = filter,
    )))
    .bind(id)
    .bind(RECENT_RUNS)
    .fetch_all(conn)
    .await?;
    let mut runs: HashMap<Uuid, Vec<RecentRun>> = HashMap::new();
    for row in rows {
        runs.entry(row.routine_id).or_default().push(row.into());
    }
    Ok(runs)
}
