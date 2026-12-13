//! Long commands on the owner's machine that outlive the turn that started
//! them and the API (`host_job_start`). Processes a bot starts from its
//! own host shell carry the turn's marker and end with the turn; a host
//! job is started by else.bot itself, under a detached supervisor
//! (`supervisor.rs`), so nothing sweeps it.
//!
//! This module owns `host_jobs.status`: every transition is a function
//! here or the `host_jobs_settle_waits` trigger, which settles the turns
//! waiting on a job when it ends. The API and a supervisor share only the
//! job's directory (`files.rs`). One loop reconciles every active job with
//! its directory through [`step`]; after an API restart its first tick is
//! the recovery.

mod files;
pub mod supervisor;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sqlx::SqlitePool;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub use crate::computers::jobs::JobStatus;
use files::{Exit, JobDir, Observed, Spec};

/// Active host jobs per bot.
pub const MAX_JOBS: i64 = 4;
pub const DEFAULT_DURATION: Duration = Duration::from_secs(60 * 60);
pub const MAX_DURATION: Duration = Duration::from_secs(24 * 3600);
/// The `host_jobs` table's limits, in UTF-8 bytes.
pub const MAX_COMMAND_BYTES: usize = 8000;
pub const MAX_PURPOSE_BYTES: usize = 800;
/// Bytes of output a job's record and its tool results keep (the end).
pub const TAIL_BYTES: usize = 4000;
/// A job no supervisor took this long after it was recorded never started.
const STALE_START: Duration = Duration::from_secs(120);
const TICK: Duration = Duration::from_secs(5);
/// The card's output refreshes at most this often.
const TAIL_EVERY: Duration = Duration::from_secs(15);
const CONFIRM_START: Duration = Duration::from_secs(3);
const CONFIRM_CANCEL: Duration = Duration::from_secs(12);
/// An ended job's directory, with its full output, is kept this long.
const KEEP_LOGS: Duration = Duration::from_secs(7 * 24 * 3600);
/// A directory no job owns, as one whose record was never written, is
/// removed this long after it last changed.
const KEEP_ORPHANS: Duration = Duration::from_secs(24 * 3600);
const SWEEP_EVERY: Duration = Duration::from_secs(3600);

#[derive(Debug, thiserror::Error)]
pub enum HostJobError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

pub struct HostJobs {
    pool: SqlitePool,
    /// `<data dir>/host-jobs`.
    root: PathBuf,
    /// Where each bot's project directory is.
    bots_dir: PathBuf,
    launch: supervisor::Launch,
    kick: Notify,
}

pub struct Start<'a> {
    pub bot_id: Uuid,
    pub turn_id: Uuid,
    pub command: &'a str,
    pub purpose: &'a str,
    /// At most [`MAX_DURATION`]; a longer one is shortened to it.
    pub max_duration: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Started {
    Job(JobState),
    /// This command already runs for this bot; nothing new was started.
    Existing(JobState),
    TooMany,
    /// The command is over [`MAX_COMMAND_BYTES`] or the purpose over
    /// [`MAX_PURPOSE_BYTES`].
    TooLong,
    /// The turn that asked is not running, or the bot is not active.
    Stopped,
    /// No supervisor could be started; the job is recorded `failed`.
    Unavailable(String),
}

/// What a tool learns about a job.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct JobState {
    pub id: Uuid,
    pub status: JobStatus,
    pub exit_code: Option<i32>,
    #[sqlx(default)]
    pub output_tail: String,
    pub command: String,
    pub purpose: String,
    /// Why else.bot ended it, such as `deadline exceeded`.
    pub error: Option<String>,
    pub started_at: String,
    pub deadline: String,
    pub finished_at: Option<String>,
}

const SELECT_JOB: &str = "SELECT id, status, exit_code, coalesce(output_tail, '') AS output_tail,
         command, purpose, error, started_at, deadline, finished_at FROM host_jobs";

impl HostJobs {
    pub fn new(
        pool: SqlitePool,
        data_dir: &Path,
        bots_dir: &Path,
        launch: supervisor::Launch,
    ) -> Arc<Self> {
        Arc::new(Self {
            pool,
            root: data_dir.join("host-jobs"),
            bots_dir: bots_dir.to_owned(),
            launch,
            kick: Notify::new(),
        })
    }

    /// What [`Self::start`] would return without starting anything: a
    /// command or purpose too long, the job already running the command,
    /// or the job limit. `None` when a new job may start, so the caller
    /// spends no approval on a refused start.
    pub async fn occupied(&self, start: &Start<'_>) -> Result<Option<Started>, HostJobError> {
        if too_long(start) {
            return Ok(Some(Started::TooLong));
        }
        let mut conn = self.pool.acquire().await?;
        let taken = occupied(&mut conn, start.bot_id, start.command).await?;
        drop(conn);
        Ok(match taken {
            Some(taken) => Some(self.refused(start.bot_id, taken).await?),
            None => None,
        })
    }

    /// Record the job, write its spec, launch its supervisor, and wait
    /// briefly for the supervisor to take it. A launch not confirmed in
    /// time stays `starting` for the loop. The caller has passed the host
    /// gate for `command`.
    pub async fn start(&self, start: Start<'_>) -> Result<Started, HostJobError> {
        if too_long(&start) {
            return Ok(Started::TooLong);
        }
        let duration = start.max_duration.min(MAX_DURATION);
        let id = match self.reserve(&start, duration).await? {
            Reserved::New(id) => id,
            Reserved::Taken(taken) => return self.refused(start.bot_id, taken).await,
            Reserved::Stopped => return Ok(Started::Stopped),
        };
        let dir = JobDir::of(&self.root, id);
        let spec = Spec {
            command: start.command.to_owned(),
            cwd: self.project(start.bot_id)?,
            env: crate::providers::host::passed_env()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect(),
            deadline_unix: supervisor::now_unix() + duration.as_secs(),
        };
        let launched = match dir.create(&spec) {
            Ok(()) => supervisor::launch(self.launch, id, &dir).await,
            Err(err) => Err(format!("its directory could not be written: {err}")),
        };
        if let Err(error) = launched {
            self.end(id, End::StartFailed(error.clone()), "").await?;
            return Ok(Started::Unavailable(error));
        }
        let deadline = tokio::time::Instant::now() + CONFIRM_START;
        while matches!(dir.observe(), Ok(Observed::Unclaimed))
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.reconcile(id).await?;
        Ok(match self.load(start.bot_id, id).await? {
            Some(job) => Started::Job(job),
            None => Started::Stopped,
        })
    }

    /// What a start refused for `taken` returns. A job deleted meanwhile
    /// went with its bot.
    async fn refused(&self, bot_id: Uuid, taken: Taken) -> Result<Started, HostJobError> {
        Ok(match taken {
            Taken::Existing(id) => match self.job(bot_id, id).await? {
                Some(job) => Started::Existing(job),
                None => Started::Stopped,
            },
            Taken::TooMany => Started::TooMany,
        })
    }

    /// A job of this bot, reconciled with its directory first.
    pub async fn job(&self, bot_id: Uuid, id: Uuid) -> Result<Option<JobState>, HostJobError> {
        if self.load(bot_id, id).await?.is_none() {
            return Ok(None);
        }
        self.reconcile(id).await?;
        self.load(bot_id, id).await
    }

    /// The bot's active jobs and those that ended within [`KEEP_LOGS`],
    /// newest first, at most 20.
    pub async fn list(&self, bot_id: Uuid) -> Result<Vec<JobState>, HostJobError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SELECT_JOB} WHERE bot_id = ?1
               AND (finished_at IS NULL
                    OR finished_at > strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now',
                                              printf('-%d seconds', ?2)))
             ORDER BY started_at DESC, id LIMIT 20"
        )))
        .bind(bot_id)
        .bind(KEEP_LOGS.as_secs() as i64)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Record the cancel, deliver it, and wait briefly for the supervisor's
    /// record. An ended job is returned as it is.
    pub async fn cancel(&self, bot_id: Uuid, id: Uuid) -> Result<Option<JobState>, HostJobError> {
        request_cancel(&self.pool, bot_id, Some(id)).await?;
        let deadline = tokio::time::Instant::now() + CONFIRM_CANCEL;
        loop {
            self.reconcile(id).await?;
            let job = self.load(bot_id, id).await?;
            if job.as_ref().is_none_or(|job| job.status.is_ended())
                || tokio::time::Instant::now() >= deadline
            {
                return Ok(job);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// Reconcile active jobs now rather than at the next tick, as after
    /// the owner stops a wait.
    pub fn kick(&self) {
        self.kick.notify_one();
    }

    /// Reconcile every active job once.
    pub async fn tick(&self) -> Result<(), HostJobError> {
        let active: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM host_jobs WHERE status IN ('starting', 'running', 'cancelling')",
        )
        .fetch_all(&self.pool)
        .await?;
        for id in active {
            if let Err(error) = self.reconcile(id).await {
                tracing::warn!(%id, %error, "host job not reconciled");
            }
        }
        Ok(())
    }

    /// Tick every few seconds, or when kicked, and remove old job
    /// directories hourly, until cancelled.
    pub async fn run(self: Arc<Self>, cancel: CancellationToken) {
        let mut swept = None::<tokio::time::Instant>;
        loop {
            if let Err(error) = self.tick().await {
                tracing::warn!(%error, "host jobs tick failed");
            }
            if swept.is_none_or(|at| at.elapsed() >= SWEEP_EVERY) {
                if let Err(error) = self.sweep_logs().await {
                    tracing::warn!(%error, "host job logs not swept");
                }
                swept = Some(tokio::time::Instant::now());
            }
            tokio::select! {
                () = cancel.cancelled() => return,
                () = self.kick.notified() => {}
                () = tokio::time::sleep(TICK) => {}
            }
        }
    }

    /// The bot's project directory, where its jobs run.
    pub fn project_path(&self, bot_id: Uuid) -> PathBuf {
        self.bots_dir.join(bot_id.to_string())
    }

    fn project(&self, bot_id: Uuid) -> std::io::Result<PathBuf> {
        crate::providers::host::project_dir(&self.bots_dir, bot_id)
    }

    async fn load(&self, bot_id: Uuid, id: Uuid) -> Result<Option<JobState>, HostJobError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SELECT_JOB} WHERE id = ?1 AND bot_id = ?2"
        )))
        .bind(id)
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Take a slot for `start` in one immediate transaction.
    async fn reserve(
        &self,
        start: &Start<'_>,
        duration: Duration,
    ) -> Result<Reserved, sqlx::Error> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(caller) = crate::db::turns::asking_caller(&mut tx, start.turn_id).await? else {
            return Ok(Reserved::Stopped);
        };
        if caller.bot_id != start.bot_id {
            return Ok(Reserved::Stopped);
        }
        if let Some(taken) = occupied(&mut tx, start.bot_id, start.command).await? {
            return Ok(Reserved::Taken(taken));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO host_jobs (id, bot_id, turn_id, attempt, command, purpose, deadline)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6,
                     strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', printf('%+d seconds', ?7)))",
        )
        .bind(id)
        .bind(start.bot_id)
        .bind(start.turn_id)
        .bind(caller.attempt)
        .bind(start.command)
        .bind(start.purpose)
        .bind(duration.as_secs() as i64)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Reserved::New(id))
    }

    /// One job's reconciliation: deliver a pending cancel, observe its
    /// directory, and apply [`step`].
    async fn reconcile(&self, id: Uuid) -> Result<(), HostJobError> {
        let row: Option<(JobStatus, f64)> = sqlx::query_as(
            "SELECT status, (julianday('now') - julianday(started_at)) * 86400.0
             FROM host_jobs WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some((status, age)) = row else {
            return Ok(());
        };
        let Some(active) = Active::of(status) else {
            return Ok(());
        };
        let dir = JobDir::of(&self.root, id);
        if active == Active::Cancelling {
            dir.request_stop()?;
        }
        let age = Duration::from_secs_f64(age.max(0.0));
        match step(active, dir.observe()?, age) {
            Step::Nothing => {}
            Step::MarkRunning => {
                let marked = sqlx::query(
                    "UPDATE host_jobs SET status = 'running' WHERE id = ?1 AND status = 'starting'",
                )
                .bind(id)
                .execute(&self.pool)
                .await?;
                if marked.rows_affected() == 0 {
                    // A cancel or an end won the row since it was read; the
                    // next reconcile starts from that state.
                    tracing::debug!(%id, "host job left starting before it was marked running");
                }
            }
            Step::RefreshTail => self.refresh_tail(id, &dir.tail(TAIL_BYTES)).await?,
            Step::GiveUpStart => {
                dir.request_stop()?;
                if dir.observe()? == Observed::Unclaimed {
                    self.end(id, End::NeverStarted, "").await?;
                }
            }
            Step::End(end) => self.end(id, end, &dir.tail(TAIL_BYTES)).await?,
        }
        Ok(())
    }

    /// Store a running job's newer output, at most every [`TAIL_EVERY`],
    /// and show it on the cards of the turns waiting on it.
    async fn refresh_tail(&self, id: Uuid, tail: &str) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let changed = sqlx::query(
            "UPDATE host_jobs SET output_tail = ?2,
                 tail_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
             WHERE id = ?1 AND status = 'running' AND output_tail IS NOT ?2
               AND (tail_at IS NULL
                    OR (julianday('now') - julianday(tail_at)) * 86400.0 >= ?3)",
        )
        .bind(id)
        .bind(tail)
        .bind(TAIL_EVERY.as_secs_f64())
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() == 1 {
            crate::db::job_waits::publish_progress(&mut tx, id).await?;
        }
        tx.commit().await
    }

    /// Record the end and wake the turns waiting on it, in one immediate
    /// transaction. A job already past the variant's sources is left as it
    /// is.
    async fn end(&self, id: Uuid, end: End, tail: &str) -> Result<(), sqlx::Error> {
        let terminal = end.terminal();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let ended = sqlx::query(
            "UPDATE host_jobs SET status = ?2, exit_code = ?3, error = ?4,
                 output_tail = CASE WHEN ?5 = '' THEN output_tail ELSE ?5 END,
                 finished_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
             WHERE id = ?1 AND status IN (SELECT value FROM json_each(?6))",
        )
        .bind(id)
        .bind(terminal.status)
        .bind(terminal.exit_code)
        .bind(terminal.error)
        .bind(tail)
        .bind(sqlx::types::Json(terminal.from))
        .execute(&mut *tx)
        .await?;
        if ended.rows_affected() == 1 {
            crate::db::job_waits::publish_settled(&mut tx, id).await?;
        }
        tx.commit().await
    }

    /// Remove the directory of each job that ended more than a week ago,
    /// and of each directory no job owns.
    async fn sweep_logs(&self) -> Result<(), HostJobError> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<Uuid>().ok())
            else {
                continue;
            };
            let finished: Option<Option<f64>> = sqlx::query_scalar(
                "SELECT (julianday('now') - julianday(finished_at)) * 86400.0
                 FROM host_jobs WHERE id = ?1",
            )
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
            let old = |age: f64| age >= KEEP_LOGS.as_secs_f64();
            let remove = match finished {
                Some(Some(age)) => old(age),
                Some(None) => false,
                None => entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|at| at.elapsed().ok())
                    .is_some_and(|age| age >= KEEP_ORPHANS),
            };
            if remove {
                JobDir::of(&self.root, id).remove()?;
            }
        }
        Ok(())
    }
}

/// Why a start takes no new slot.
enum Taken {
    /// This bot's active job with the same command.
    Existing(Uuid),
    /// The bot has [`MAX_JOBS`] active jobs.
    TooMany,
}

enum Reserved {
    New(Uuid),
    Taken(Taken),
    Stopped,
}

fn too_long(start: &Start<'_>) -> bool {
    start.command.len() > MAX_COMMAND_BYTES || start.purpose.len() > MAX_PURPOSE_BYTES
}

/// Ask for jobs to stop: one, or with `job_id` `None` every active job of
/// the bot. Recorded before anything is delivered; the loop delivers it.
/// Returns the jobs now `cancelling`.
pub async fn request_cancel<'c>(
    conn: impl sqlx::SqliteExecutor<'c>,
    bot_id: Uuid,
    job_id: Option<Uuid>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE host_jobs SET status = 'cancelling'
         WHERE bot_id = ?1 AND (?2 IS NULL OR id = ?2)
           AND status IN ('starting', 'running', 'cancelling')
         RETURNING id",
    )
    .bind(bot_id)
    .bind(job_id)
    .fetch_all(conn)
    .await
}

/// The running job of this bot with `command`, or the job limit.
async fn occupied(
    conn: &mut sqlx::SqliteConnection,
    bot_id: Uuid,
    command: &str,
) -> Result<Option<Taken>, sqlx::Error> {
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM host_jobs
         WHERE bot_id = ?1 AND command = ?2
           AND status IN ('starting', 'running', 'cancelling')",
    )
    .bind(bot_id)
    .bind(command)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        return Ok(Some(Taken::Existing(id)));
    }
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM host_jobs
         WHERE bot_id = ?1 AND status IN ('starting', 'running', 'cancelling')",
    )
    .bind(bot_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok((active >= MAX_JOBS).then_some(Taken::TooMany))
}

/// The states a job is reconciled from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Active {
    Starting,
    Running,
    Cancelling,
}

impl Active {
    fn of(status: JobStatus) -> Option<Self> {
        match status {
            JobStatus::Starting => Some(Self::Starting),
            JobStatus::Running => Some(Self::Running),
            JobStatus::Cancelling => Some(Self::Cancelling),
            JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled | JobStatus::Lost => {
                None
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Nothing,
    MarkRunning,
    RefreshTail,
    /// No supervisor took it in time: make sure none ever runs it, then
    /// end it.
    GiveUpStart,
    End(End),
}

/// A job's terminal write: each variant names the states it may end from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum End {
    /// The supervisor could not be launched. From `starting`.
    StartFailed(String),
    /// No supervisor took it in time. From `starting`.
    NeverStarted,
    /// The supervisor recorded the end. From any active state.
    Recorded(Exit),
    /// It was cancelled before any supervisor took it. From `cancelling`.
    CancelledUnstarted,
    /// The supervisor is gone without a record. From any active state.
    Lost,
}

/// The row an [`End`] writes, and the states it may be written from.
struct Terminal {
    from: &'static [JobStatus],
    status: JobStatus,
    exit_code: Option<i32>,
    error: Option<String>,
}

const STARTING: &[JobStatus] = &[JobStatus::Starting];
const CANCELLING: &[JobStatus] = &[JobStatus::Cancelling];
const ACTIVE: &[JobStatus] = &[
    JobStatus::Starting,
    JobStatus::Running,
    JobStatus::Cancelling,
];

impl End {
    fn terminal(self) -> Terminal {
        let (from, status, exit_code, error) = match self {
            Self::StartFailed(error) => (STARTING, JobStatus::Failed, None, Some(error)),
            Self::NeverStarted => (
                STARTING,
                JobStatus::Failed,
                None,
                Some("it never started".into()),
            ),
            Self::CancelledUnstarted => (CANCELLING, JobStatus::Cancelled, Some(130), None),
            Self::Recorded(exit) => match exit {
                Exit::Exited { code: 0 } => (ACTIVE, JobStatus::Completed, Some(0), None),
                Exit::Exited { code } => (ACTIVE, JobStatus::Failed, Some(code), None),
                Exit::Unstartable { error } => (ACTIVE, JobStatus::Failed, None, Some(error)),
                Exit::Cancelled => (ACTIVE, JobStatus::Cancelled, Some(130), None),
                Exit::Deadline => (
                    ACTIVE,
                    JobStatus::Cancelled,
                    Some(130),
                    Some("deadline exceeded".into()),
                ),
            },
            Self::Lost => (
                ACTIVE,
                JobStatus::Lost,
                None,
                Some(
                    "its supervisor is gone without a record (the machine may have restarted); \
                     it may have finished or may still run"
                        .into(),
                ),
            ),
        };
        Terminal {
            from,
            status,
            exit_code,
            error,
        }
    }
}

/// The lifecycle's decision table: what the loop does for a job in
/// `status` whose directory shows `observed`, `age` after it was recorded.
fn step(status: Active, observed: Observed, age: Duration) -> Step {
    match (status, observed) {
        (_, Observed::Exited(exit)) => Step::End(End::Recorded(exit)),
        (_, Observed::Abandoned) => Step::End(End::Lost),
        (Active::Starting, Observed::Supervised) => Step::MarkRunning,
        (Active::Running, Observed::Supervised) => Step::RefreshTail,
        (Active::Cancelling, Observed::Supervised) => Step::Nothing,
        (Active::Starting, Observed::Unclaimed) if age < STALE_START => Step::Nothing,
        (Active::Starting, Observed::Unclaimed) => Step::GiveUpStart,
        (Active::Running, Observed::Unclaimed) => Step::End(End::Lost),
        (Active::Cancelling, Observed::Unclaimed) => Step::End(End::CancelledUnstarted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decision_table() {
        let young = Duration::from_secs(5);
        let old = Duration::from_secs(600);
        let exited = Observed::Exited(Exit::Exited { code: 2 });
        let cases = [
            (
                Active::Starting,
                exited.clone(),
                young,
                Step::End(End::Recorded(Exit::Exited { code: 2 })),
            ),
            (
                Active::Cancelling,
                exited,
                young,
                Step::End(End::Recorded(Exit::Exited { code: 2 })),
            ),
            (
                Active::Starting,
                Observed::Supervised,
                young,
                Step::MarkRunning,
            ),
            (
                Active::Running,
                Observed::Supervised,
                old,
                Step::RefreshTail,
            ),
            (Active::Cancelling, Observed::Supervised, old, Step::Nothing),
            (Active::Starting, Observed::Unclaimed, young, Step::Nothing),
            (
                Active::Starting,
                Observed::Unclaimed,
                old,
                Step::GiveUpStart,
            ),
            (
                Active::Running,
                Observed::Unclaimed,
                old,
                Step::End(End::Lost),
            ),
            (
                Active::Cancelling,
                Observed::Unclaimed,
                young,
                Step::End(End::CancelledUnstarted),
            ),
            (
                Active::Running,
                Observed::Abandoned,
                old,
                Step::End(End::Lost),
            ),
            (
                Active::Starting,
                Observed::Abandoned,
                young,
                Step::End(End::Lost),
            ),
        ];
        for (status, observed, age, expected) in cases {
            assert_eq!(
                step(status, observed.clone(), age),
                expected,
                "{status:?} {observed:?}"
            );
        }
    }
}
