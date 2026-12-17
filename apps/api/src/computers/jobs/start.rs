//! Starting a background job: reserve its slot, hold the computer under the
//! job's own lease, and launch it in the guest.

use std::time::Duration;

use uuid::Uuid;

use super::{
    End, FILTER, JOBS_DIR, MAX_JOB_DURATION, MAX_JOBS, SECRETS_UNREADABLE, Started, env_input,
    with_env,
};
use crate::computers::{Acquire, ComputerError, ComputerManager};
use crate::db::task_secrets::{Env, redact};

const LAUNCH: &str = r#"mkdir -p "$1" && { cd "$HOME/work" 2>/dev/null || cd "$HOME"; }
@ENV@
cat /proc/sys/kernel/random/boot_id > "$1/boot" 2>/dev/null; @OOM_KILLS@ > "$1/oom"
if [ -n "$ELSE_REDACT_VARS" ]; then
  /usr/bin/setsid /bin/sh -c '{ PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH" /bin/sh -c "$2" < /dev/null; echo $? > "$1/code"; } 2>&1 | /usr/bin/python3 -I -S -c "$3" > "$1/out"; mv "$1/code" "$1/exit"' sh "$1" "$2" "$3" > /dev/null 2>&1 < /dev/null &
else
  /usr/bin/setsid /bin/sh -c 'PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH" /bin/sh -c "$2" > "$1/out" 2>&1 < /dev/null; echo $? > "$1/exit"' sh "$1" "$2" > /dev/null 2>&1 < /dev/null &
fi
echo $! > "$1/pid"; shift 3; [ $# -gt 0 ] && rm -rf -- "$@" && echo removed; echo launched"#;

/// Directories of pruned outputs a launch removes.
const PRUNED_PER_LAUNCH: i64 = 64;

enum Launch {
    Launched,
    NotLaunched(String),
    Uncertain(String),
    Interrupted,
}

impl ComputerManager {
    /// Start a background job with its own lease and deadline. Admission
    /// is fenced against bot-wide Stop work and deletion: the slot is
    /// reserved inside the immediate transaction (which they hold exclusively) only
    /// while the bot is active and the originating turn still runs, and the
    /// launch happens under the bot's operation lock only while the job is
    /// still `starting`, so a stop either sees the job or the job sees the
    /// stop.
    pub async fn start_job(
        &self,
        bot_id: Uuid,
        turn_id: Option<Uuid>,
        command: &str,
        max_duration: Duration,
    ) -> Result<Started, ComputerError> {
        self.start_job_with(
            bot_id,
            turn_id,
            command,
            None,
            max_duration,
            &Env::default(),
            &[],
            None,
        )
        .await
    }

    /// [`Self::start_job`] with task-secret variables, exported to
    /// the job at launch over stdin, its output filtered in the guest. The
    /// job records which secrets it used (names), never their values. A
    /// job linked to one of the bot's live webhooks fires it when it exits 0.
    /// `purpose` is the bot's label for the job, the title of a wait on it.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_job_with(
        &self,
        bot_id: Uuid,
        turn_id: Option<Uuid>,
        command: &str,
        purpose: Option<&str>,
        max_duration: Duration,
        env: &Env,
        secret_names: &[String],
        webhook: Option<Uuid>,
    ) -> Result<Started, ComputerError> {
        let duration = max_duration.min(MAX_JOB_DURATION);
        let id = {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            let bot: Option<(bool, bool)> =
                sqlx::query_as("SELECT status = 'active', cancel_pending FROM bots WHERE id = ?1")
                    .bind(bot_id)
                    .fetch_optional(&mut *tx)
                    .await?;
            let Some((true, cancel_pending)) = bot else {
                return Ok(Started::NotReady(Acquire::BotInactive));
            };
            let current = match turn_id {
                Some(turn) => {
                    sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM turns WHERE id = ?1 AND bot_id = ?2
                                    AND status IN ('preparing', 'sending', 'running'))",
                    )
                    .bind(turn)
                    .bind(bot_id)
                    .fetch_one(&mut *tx)
                    .await?
                }
                None => !cancel_pending,
            };
            if !current {
                return Ok(Started::Stopped);
            }
            let Some(id) = self
                .reserve_job(
                    &mut tx,
                    bot_id,
                    turn_id,
                    command,
                    purpose,
                    duration,
                    secret_names,
                    webhook,
                    super::JOB_TAIL,
                )
                .await?
            else {
                return Ok(Started::TooMany);
            };
            tx.commit().await?;
            id
        };
        if crate::faults::hit("job.after_insert") {
            return Err(ComputerError::Interrupted);
        }
        self.launch_reserved(bot_id, id, command, env).await
    }

    /// Take a job slot inside the caller's immediate transaction: the job
    /// is recorded `starting`, without a lease, until [`Self::launch_reserved`]
    /// launches it. Maintenance fails a job still unlaunched after
    /// `STALE_START`. Returns `None` when `MAX_JOBS` already run. It keeps
    /// the last `tail_bytes` of its output once it ends, in
    /// `guest_job_outputs` past [`super::JOB_TAIL`]. The caller
    /// checks the bot is active and its work current.
    #[allow(clippy::too_many_arguments)]
    pub async fn reserve_job(
        &self,
        conn: &mut sqlx::SqliteConnection,
        bot_id: Uuid,
        turn_id: Option<Uuid>,
        command: &str,
        purpose: Option<&str>,
        duration: Duration,
        secret_names: &[String],
        webhook: Option<Uuid>,
        tail_bytes: usize,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let id = Uuid::new_v4();
        let duration = duration.min(MAX_JOB_DURATION);
        let running: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM guest_jobs
             WHERE bot_id = ?1 AND status IN ('starting', 'running', 'cancelling')",
        )
        .bind(bot_id)
        .fetch_one(&mut *conn)
        .await?;
        if running >= MAX_JOBS {
            return Ok(None);
        }
        self.ensure_row(conn, bot_id).await?;
        sqlx::query(
            "INSERT INTO guest_jobs (id, bot_id, turn_id, command, deadline, secrets, webhook_id, purpose)
             VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', printf('%+f seconds', ?5)), ?6,
                     (SELECT id FROM webhooks WHERE id = ?7 AND bot_id = ?2 AND deleted_at IS NULL), ?8)",
        )
        .bind(id)
        .bind(bot_id)
        .bind(turn_id)
        .bind(command)
        .bind(duration.as_secs_f64())
        .bind(sqlx::types::Json(secret_names))
        .bind(webhook)
        .bind(purpose)
        .execute(&mut *conn)
        .await?;
        if tail_bytes > super::JOB_TAIL {
            sqlx::query("INSERT INTO guest_job_outputs (job_id, keep_bytes) VALUES (?1, ?2)")
                .bind(id)
                .bind(i64::try_from(tail_bytes).unwrap_or(i64::MAX))
                .execute(&mut *conn)
                .await?;
        }
        Ok(Some(id))
    }

    /// Launch a reserved routine or watcher check with the Vault entries
    /// `secrets` in its environment. A check whose entries cannot be read,
    /// or that would run below the host disk's reserve, is failed before it
    /// starts.
    pub async fn launch_check(
        &self,
        bot_id: Uuid,
        id: Uuid,
        command: &str,
        secrets: &[String],
    ) -> Result<(), ComputerError> {
        if let Some(reason) = self.host_disk().await.and_then(|host| host.refusal()) {
            self.fail_start(id, &format!("HOST_DISK_FULL: {reason}"))
                .await?;
            return Ok(());
        }
        let env =
            match crate::db::task_secrets::resolve(&self.pool, self.secret_key.as_deref(), secrets)
                .await
            {
                Ok(env) => env,
                Err(err) => {
                    self.fail_start(id, &format!("{SECRETS_UNREADABLE}: {err}"))
                        .await?;
                    return Ok(());
                }
            };
        if !secrets.is_empty() {
            crate::db::task_secrets::record_use(
                &self.pool,
                secrets,
                bot_id,
                None,
                crate::db::task_secrets::Use::Job,
            )
            .await;
        }
        self.launch_reserved(bot_id, id, command, &env).await?;
        Ok(())
    }

    /// Hold the computer for a reserved job and launch it. A job stopped
    /// before it holds the computer is not launched.
    pub async fn launch_reserved(
        &self,
        bot_id: Uuid,
        id: Uuid,
        command: &str,
        env: &Env,
    ) -> Result<Started, ComputerError> {
        let acquired = self.acquire(bot_id, &format!("job:{id}")).await?;
        let Acquire::Ready { lease_id, .. } = acquired else {
            self.fail_start(id, "the computer was not available")
                .await?;
            return Ok(Started::NotReady(acquired));
        };
        let attached = sqlx::query(
            "UPDATE guest_jobs SET lease_id = ?2 WHERE id = ?1 AND status = 'starting'",
        )
        .bind(id)
        .bind(lease_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if attached == 0 {
            self.release(lease_id).await?;
            return Ok(Started::Stopped);
        }
        match self.launch(lease_id, id, command, env).await {
            Launch::Launched => {
                sqlx::query(
                    "UPDATE guest_jobs SET status = 'running' WHERE id = ?1 AND status = 'starting'",
                )
                .bind(id)
                .execute(&self.pool)
                .await?;
            }
            Launch::NotLaunched(error) => {
                self.fail_start(id, &error).await?;
                self.release(lease_id).await?;
            }
            Launch::Uncertain(error) => {
                sqlx::query("UPDATE guest_jobs SET error = ?2 WHERE id = ?1")
                    .bind(id)
                    .bind(crate::computers::bounded(
                        &format!("launch unconfirmed: {error}"),
                        2000,
                    ))
                    .execute(&self.pool)
                    .await?;
            }
            Launch::Interrupted => return Err(ComputerError::Interrupted),
        }
        Ok(Started::Job(id))
    }

    async fn launch(&self, lease: Uuid, id: Uuid, command: &str, env: &Env) -> Launch {
        let checked = match self.checked(lease).await {
            Ok(checked) => checked,
            Err(err @ (ComputerError::LeaseEnded | ComputerError::NotRunning)) => {
                return Launch::NotLaunched(err.to_string());
            }
            Err(err) => return Launch::Uncertain(err.to_string()),
        };
        let (_, name, _op) = checked;
        let starting: Result<bool, sqlx::Error> = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM guest_jobs WHERE id = ?1 AND status = 'starting')",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await;
        match starting {
            Ok(true) => {}
            Ok(false) => return Launch::NotLaunched("stopped before launch".into()),
            Err(err) => return Launch::Uncertain(err.to_string()),
        }
        let pruned = self.pruned_outputs(id).await;
        let dir = format!("{JOBS_DIR}/{id}");
        let (program, mut all) = self.as_guest_user(&with_env(LAUNCH));
        all.push(dir);
        all.push(command.to_owned());
        all.push(FILTER.to_owned());
        all.extend(pruned.iter().map(|job| format!("{JOBS_DIR}/{job}")));
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let launched = if env.vars.is_empty() {
            self.runtime
                .exec(&name, &program, &all, Duration::from_secs(30))
                .await
        } else {
            self.runtime
                .exec_input(
                    &name,
                    &program,
                    &all,
                    &env_input(env),
                    Duration::from_secs(30),
                )
                .await
        };
        if crate::faults::hit("job.after_launch") {
            return Launch::Interrupted;
        }
        // The launch script's own errors bypass the guest filter.
        let masked = |text: &str| redact(text, &env.redaction());
        match launched {
            Ok(out) if out.stdout.contains("launched") => {
                if out.stdout.contains("removed") {
                    self.forget_pruned(&pruned).await;
                }
                Launch::Launched
            }
            Ok(out) => Launch::Uncertain(masked(&out.stderr)),
            Err(err) => Launch::Uncertain(masked(&err.to_string())),
        }
    }

    /// Ended jobs of the same bot as job `id` whose output was pruned while
    /// their directories may remain.
    async fn pruned_outputs(&self, id: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT o.job_id FROM guest_job_outputs o
             WHERE o.pruned
               AND EXISTS (SELECT 1 FROM guest_jobs j WHERE j.id = o.job_id
                             AND j.bot_id = (SELECT bot_id FROM guest_jobs WHERE id = ?1))
             LIMIT ?2",
        )
        .bind(id)
        .bind(PRUNED_PER_LAUNCH)
        .fetch_all(&self.pool)
        .await
        .inspect_err(
            |err| tracing::warn!(job = %id, error = %err, "listing pruned job outputs failed"),
        )
        .unwrap_or_default()
    }

    /// Forget pruned outputs whose directories a launch removed.
    async fn forget_pruned(&self, jobs: &[Uuid]) {
        let forgotten = sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM guest_job_outputs WHERE pruned AND {}",
            crate::db::in_ids("job_id", "?1")
        )))
        .bind(sqlx::types::Json(jobs))
        .execute(&self.pool)
        .await;
        if let Err(err) = forgotten {
            tracing::warn!(error = %err, "forgetting removed job outputs failed");
        }
    }

    async fn fail_start(&self, id: Uuid, error: &str) -> Result<(), ComputerError> {
        self.end_job(id, End::StartFailed(error)).await
    }
}
