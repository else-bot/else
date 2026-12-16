//! A routine's check runs: admission reserves the check job, settlement
//! reads how it ended and queues the run's turn or skips the run, and Stop,
//! or deleting, pausing or removing the check of a routine, skips the runs
//! still checking.

use sqlx::types::Json;
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use super::UNSETTLED;
use super::admit::{Admit, RunOn, Skip, queue_saved_task, skip};
use crate::app::routines::{
    AfterCheck, CHECK_DURATION, CHECK_OUTPUT_BYTES, CheckEnd, CheckSkip, RoutineCheck,
    RoutineModel, run_prompt,
};
use crate::computers::ComputerManager;
use crate::computers::jobs::JobStatus;
use crate::db::{events, task_secrets};
use crate::providers::Registry;

/// A reserved check job to launch with
/// [`ComputerManager::launch_reserved`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub bot_id: Uuid,
    pub job_id: Uuid,
    pub command: String,
    /// Vault entry names the check gets in its environment.
    pub secrets: Vec<String>,
}

#[derive(sqlx::FromRow)]
pub(super) struct CheckedJob {
    check_job: Option<Uuid>,
    check_status: Option<JobStatus>,
    check_exit: Option<i32>,
    check_output: Option<String>,
    check_leased: Option<bool>,
    check_error: Option<String>,
}

impl CheckedJob {
    /// Read from `guest_jobs j` and its [`Self::OUTPUT`].
    pub(super) const COLUMNS: &str =
        "j.id AS check_job, j.status AS check_status, j.exit_code AS check_exit,
        coalesce(o.output, j.output_tail) AS check_output, j.lease_id IS NOT NULL AS check_leased,
        j.error AS check_error";
    pub(super) const OUTPUT: &str = "LEFT JOIN guest_job_outputs o ON o.job_id = j.id";

    /// How the check ended, and where its computer keeps its whole output.
    pub(super) fn end(self) -> Option<(CheckEnd, String)> {
        let leased = self.check_leased.unwrap_or(false);
        let unreadable = self
            .check_error
            .filter(|e| !leased && e.starts_with(crate::computers::jobs::SECRETS_UNREADABLE));
        let end = match unreadable {
            Some(error) => CheckEnd::SecretsUnreadable(error),
            None => CheckEnd::of(
                self.check_status?,
                self.check_exit,
                self.check_output,
                leased,
            )?,
        };
        Some((end, crate::computers::jobs::output_file(self.check_job?)))
    }
}

/// Reserve a due run's check job in `computers` and record the run as
/// checking, inside the admission's immediate transaction. Without
/// computers, or without a free job slot, the run is skipped as
/// `check_unavailable`.
#[allow(clippy::too_many_arguments)] // one admitted run's identity, split by column
pub(super) async fn admit_check(
    mut tx: sqlx::Transaction<'_, sqlx::Sqlite>,
    computers: Option<&ComputerManager>,
    bot_id: Uuid,
    routine_id: Uuid,
    run_id: Uuid,
    due_at: &str,
    name: &str,
    check: &RoutineCheck,
) -> Result<Admit, sqlx::Error> {
    let reserved = match computers {
        Some(computers) => {
            computers
                .reserve_job(
                    &mut tx,
                    bot_id,
                    None,
                    check.command(),
                    None,
                    CHECK_DURATION,
                    check.secrets(),
                    None,
                    CHECK_OUTPUT_BYTES,
                )
                .await?
        }
        None => None,
    };
    let Some(job_id) = reserved else {
        return skip(
            tx,
            bot_id,
            routine_id,
            run_id,
            due_at,
            name,
            Skip::CheckUnavailable,
        )
        .await;
    };
    sqlx::query(
        "INSERT INTO routine_runs (id, routine_id, due_at, name, check_job_id)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(run_id)
    .bind(routine_id)
    .bind(due_at)
    .bind(name)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    events::bot_updated(&mut tx, bot_id).await?;
    tx.commit().await?;
    let has_project = computers
        .and_then(|c| c.project_mounts(bot_id).ok())
        .is_some_and(|mounts| !mounts.is_empty());
    let command = if has_project {
        crate::mcp::with_check_spool(job_id, check.command())
    } else {
        check.command().to_owned()
    };
    Ok(Admit::Checking(Check {
        bot_id,
        job_id,
        command,
        secrets: check.secrets().to_vec(),
    }))
}

/// A routine's check job that runs, and so may make local shared MCP calls
/// through `else-mcp` for its run.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct RunningCheck {
    pub bot_id: Uuid,
    pub conversation_id: Uuid,
    pub routine_id: Uuid,
    pub run_id: Uuid,
    pub job_id: Uuid,
}

/// Stop, and deleting, pausing or removing the check of a routine, settle
/// the run in their own transactions; see [`cancel_checks`].
const LIVE: &str = "rr.check_job_id = j.id AND j.status = 'running' AND r.deleted_at IS NULL
    AND b.status = 'active' AND NOT b.cancel_pending";

/// Every routine check job that runs now.
pub async fn running_checks(pool: &SqlitePool) -> Result<Vec<RunningCheck>, sqlx::Error> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT r.bot_id, r.conversation_id, r.id AS routine_id, rr.id AS run_id,
                j.id AS job_id
         FROM routine_runs rr JOIN routines r ON r.id = rr.routine_id
         JOIN bots b ON b.id = r.bot_id JOIN guest_jobs j ON j.id = rr.check_job_id
         WHERE {UNSETTLED} AND {LIVE}"
    )))
    .fetch_all(pool)
    .await
}

impl RunningCheck {
    /// Whether it still acts for its run; see [`LIVE`].
    pub async fn live(&self, pool: &SqlitePool) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT EXISTS (SELECT 1 FROM routine_runs rr JOIN routines r ON r.id = rr.routine_id
                 JOIN bots b ON b.id = r.bot_id JOIN guest_jobs j ON j.id = ?2
                 WHERE rr.id = ?1 AND {UNSETTLED} AND {LIVE})"
        )))
        .bind(self.run_id)
        .bind(self.job_id)
        .fetch_one(pool)
        .await
    }
}

/// A Vault entry in `secrets` that no longer exists, if any.
pub(super) async fn missing_secret(
    conn: &mut SqliteConnection,
    secrets: &[String],
) -> Result<Option<String>, sqlx::Error> {
    if let Some(name) = secrets
        .iter()
        .find(|name| task_secrets::provider_only(name))
    {
        return Ok(Some(name.clone()));
    }
    if secrets.is_empty() {
        return Ok(None);
    }
    sqlx::query_scalar(
        "SELECT s.value FROM json_each(?1) s
         WHERE s.value NOT IN (SELECT name FROM task_secrets) LIMIT 1",
    )
    .bind(Json(secrets))
    .fetch_optional(conn)
    .await
}

/// Checking runs settled per scheduler scan.
pub const SETTLE_BATCH: i64 = 8;

/// Settle up to `limit` checking runs whose check job has ended, per
/// [`CheckEnd::after`]: skip the run, or queue its turn with the routine's
/// current prompt and what the check reported. A run whose bot stopped or
/// left, or whose routine was deleted, is skipped as `check_cancelled`;
/// Stop, deletion, pausing and removing the check settle their runs
/// themselves, see [`stop_checks`] and [`cancel_checks`]. Returns how many
/// turns were queued. The caller holds a maintenance admission.
pub async fn settle_checks(
    pool: &SqlitePool,
    registry: &Registry,
    limit: i64,
) -> Result<usize, sqlx::Error> {
    let ended: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT rr.id FROM routine_runs rr JOIN guest_jobs j ON j.id = rr.check_job_id
         WHERE {UNSETTLED} AND j.status IN ('completed', 'failed', 'cancelled', 'lost')
         ORDER BY rr.due_at, rr.id LIMIT ?1"
    )))
    .bind(limit)
    .fetch_all(pool)
    .await?;
    if !ended.is_empty() {
        crate::providers::recheck_unavailable(registry).await;
    }
    let mut queued = 0;
    for id in ended {
        if settle_check(pool, registry, id).await? {
            queued += 1;
        }
    }
    Ok(queued)
}

/// Latest runs of each routine whose check output is kept.
const KEPT_OUTPUTS: i64 = 20;

/// Prune the check output of every run that is not among its routine's
/// latest [`KEPT_OUTPUTS`] runs, or whose routine was deleted, once the run
/// has settled and its turn, if any, has been reviewed: nothing reads the
/// output after that. A retry shares its run's check job, so the output
/// stays while either needs it. Each condition, once met, stays met, so
/// the read needs no write lock. Returns how many were pruned.
pub async fn prune_outputs(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    let jobs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT o.job_id FROM guest_job_outputs o
         WHERE NOT o.pruned
           AND EXISTS (SELECT 1 FROM routine_runs rr WHERE rr.check_job_id = o.job_id)
           AND NOT EXISTS (
               SELECT 1 FROM routine_runs rr JOIN routines r ON r.id = rr.routine_id
               WHERE rr.check_job_id = o.job_id
                 AND (NOT (rr.skip_reason IS NOT NULL OR rr.reviewed)
                      OR (r.deleted_at IS NULL
                          AND (SELECT count(*) FROM (SELECT 1 FROM routine_runs x
                                                     WHERE x.routine_id = rr.routine_id
                                                       AND x.due_at > rr.due_at LIMIT ?1)) < ?1)))",
    )
    .bind(KEPT_OUTPUTS)
    .fetch_all(pool)
    .await?;
    if jobs.is_empty() {
        return Ok(0);
    }
    crate::computers::jobs::prune_outputs(&mut *pool.acquire().await?, &jobs).await
}

#[derive(sqlx::FromRow)]
struct Checked {
    routine_id: Uuid,
    bot_id: Uuid,
    conversation_id: Uuid,
    prompt: String,
    prompt_revision: i64,
    model: Option<Json<RoutineModel>>,
    live: bool,
    #[sqlx(flatten)]
    check: CheckedJob,
}

async fn settle_check(
    pool: &SqlitePool,
    registry: &Registry,
    run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row: Option<Checked> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT rr.routine_id, r.bot_id, r.conversation_id, r.prompt, r.prompt_revision, r.model,
                b.status = 'active' AND NOT b.cancel_pending AND r.deleted_at IS NULL AS live,
                {checked}
         FROM routine_runs rr JOIN routines r ON r.id = rr.routine_id
         JOIN bots b ON b.id = r.bot_id JOIN guest_jobs j ON j.id = rr.check_job_id {output}
         WHERE rr.id = ?1 AND {UNSETTLED}",
        checked = CheckedJob::COLUMNS,
        output = CheckedJob::OUTPUT
    )))
    .bind(run_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(run) = row else {
        return Ok(false);
    };
    let Some((end, output_file)) = run.check.end() else {
        return Ok(false);
    };
    let after = if run.live {
        end.after(&output_file)
    } else {
        AfterCheck::Skip(CheckSkip::Cancelled)
    };
    let queued = match after {
        AfterCheck::Skip(reason) => Err(Skip::from(reason)),
        AfterCheck::Wake(note) => queue_saved_task(
            &mut tx,
            registry,
            run.bot_id,
            run.conversation_id,
            run_id,
            b"routine-run\0",
            &run_prompt(&run.prompt, Some(&note)),
            RunOn::routine(run.routine_id, &run.model),
        )
        .await?
        .map_err(Skip::from),
    };
    let (turn_id, reason) = match queued {
        Ok(turn_id) => (Some(turn_id), None),
        Err(reason) => (None, Some(reason)),
    };
    let settled = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE routine_runs AS rr SET turn_id = ?2, skip_reason = ?3, prompt_revision = ?4
         WHERE rr.id = ?1 AND {UNSETTLED}"
    )))
    .bind(run_id)
    .bind(turn_id)
    .bind(reason)
    .bind(turn_id.map(|_| run.prompt_revision))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if settled != 1 {
        return Ok(false);
    }
    match turn_id {
        Some(turn_id) => events::turn_accepted(&mut tx, run.bot_id, turn_id).await?,
        None => events::bot_updated(&mut tx, run.bot_id).await?,
    }
    tx.commit().await?;
    Ok(turn_id.is_some())
}

/// Skip every unsettled check run of the bot as `check_cancelled`, inside a
/// Stop's immediate transaction, so a check that already ended cannot queue
/// its turn after the stop. Stop cancels the bot's jobs itself.
pub(crate) async fn stop_checks(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
) -> Result<(), sqlx::Error> {
    skip_checks(conn, bot_id, None).await.map(drop)
}

/// Skip the routine's unsettled check runs as `check_cancelled` and ask
/// their jobs to stop, so a check the routine no longer stands behind
/// cannot queue its turn or make another `else-mcp` call.
pub(super) async fn cancel_checks(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    routine_id: Uuid,
) -> Result<(), sqlx::Error> {
    for job in skip_checks(conn, bot_id, Some(routine_id)).await? {
        crate::computers::jobs::request_cancel(&mut *conn, bot_id, Some(job)).await?;
    }
    Ok(())
}

/// Skip the unsettled check runs of the bot, or of one of its routines, as
/// `check_cancelled`. Returns the check jobs of the runs it skipped.
async fn skip_checks(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    routine_id: Option<Uuid>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let jobs: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "UPDATE routine_runs AS rr SET skip_reason = 'check_cancelled'
         WHERE {UNSETTLED} AND rr.check_job_id IS NOT NULL
           AND rr.routine_id IN (SELECT id FROM routines WHERE bot_id = ?1)
           AND (?2 IS NULL OR rr.routine_id = ?2)
         RETURNING check_job_id"
    )))
    .bind(bot_id)
    .bind(routine_id)
    .fetch_all(&mut *conn)
    .await?;
    if !jobs.is_empty() {
        events::bot_updated(conn, bot_id).await?;
    }
    Ok(jobs)
}
