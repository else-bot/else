//! Commands and background jobs in a bot's computer.
//!
//! A foreground command runs under the caller's lease. Its output goes to
//! files in the guest and only bounded tails come back, so neither the
//! runtime nor the API buffers unbounded output. A background job gets an
//! ID, a slot (at most `MAX_JOBS` per bot, reserved atomically), its own
//! `job:<id>` lease (so it keeps the computer running after the provider
//! turn that started it), a deadline, and guest-side files under
//! `/var/lib/elsebot/jobs/<id>` (`pid`, `exit`, `out`). Maintenance polls
//! running jobs, records their outcome, enforces deadlines, and releases
//! their leases; cancellation is recorded only once the job's process group
//! is gone. Commands run as the guest's unprivileged user, which has
//! passwordless sudo.

mod commands;
mod files;
mod start;

use std::time::Duration;

use sqlx::Row as _;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{Acquire, ComputerError, ComputerManager, ExecOutput, Observed};
use crate::db::job_waits;
use crate::db::task_secrets::{Env, redact};

/// Running background jobs per bot.
pub const MAX_JOBS: i64 = 4;
pub const MAX_JOB_DURATION: Duration = Duration::from_secs(6 * 3600);
/// Bytes of a command's stdout and of its stderr returned (the end).
pub const TAIL_BYTES: usize = 6_000;
const JOBS_DIR: &str = "/var/lib/elsebot/jobs";
const STALE_START: Duration = Duration::from_secs(120);

const ENV_FROM_STDIN: &str = r#"r=""
while IFS=' ' read -r n v; do [ -n "$n" ] || continue; x=$(printf %s "$v" | /usr/bin/base64 -d; echo .); export "$n=${x%.}"; r="$r $n"; done
export ELSE_REDACT_VARS="$r""#;

pub(crate) const FILTER: &str = r#"import os, sys
names = os.environ.get("ELSE_REDACT_VARS", "").split()
vals = sorted(((os.environb.get(n.encode(), b""), n) for n in names), key=lambda v: -len(v[0]))
vals = [(v, ("[secret %s]" % n).encode()) for v, n in vals if len(v) >= 4]
keep = max((len(v) for v, _ in vals), default=1) - 1
out = sys.stdout.buffer
buf = b""
def clean(b):
    for v, m in vals:
        b = b.replace(v, m)
    return b
while True:
    chunk = os.read(0, 65536)
    if not chunk:
        break
    buf = clean(buf + chunk)
    if len(buf) > keep:
        cut = len(buf) - keep
        out.write(buf[:cut]); out.flush(); buf = buf[cut:]
out.write(clean(buf)); out.flush()"#;

const RUN: &str = r#"cd "$HOME/work" 2>/dev/null || cd "$HOME"
@ENV@
mkdir -p "$3"; cat /proc/sys/kernel/random/boot_id > "$3/boot" 2>/dev/null
o=$(mktemp); e=$(mktemp); k=$(@OOM_KILLS@)
if [ -n "$ELSE_REDACT_VARS" ]; then
  mkfifo "$3/o" "$3/e"
  /usr/bin/setsid /bin/sh -c '/usr/bin/python3 -I -S -c "$4" < "$1/o" > "$2" & /usr/bin/python3 -I -S -c "$4" < "$1/e" > "$3" & PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH" /bin/sh -c "$5" > "$1/o" 2> "$1/e" < /dev/null; c=$?; wait; exit $c' sh "$3" "$o" "$e" "$4" "$1" < /dev/null &
else
  PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH" /usr/bin/setsid /bin/sh -c "$1" > "$o" 2> "$e" < /dev/null &
fi
pg=$!; echo $pg > "$3/pid"
wait $pg; c=$?; k=$(( $(@OOM_KILLS@) - $k ))
/usr/bin/kill -s KILL -- "-$pg" 2>/dev/null
printf '%s %s\n%s\n%s\n' "$c" "$k" "$(wc -c < "$o")" "$(wc -c < "$e")"
tail -c "$2" "$o"; printf '\n\000\n'; tail -c "$2" "$e"
rm -f "$o" "$e"; rm -rf "$3""#;

/// Prints how many processes the guest kernel's OOM killer has ended since
/// boot (0 when unknown); a rise across a command means it ran out of
/// memory.
const OOM_KILLS: &str = r#"k=$(sed -n 's/^oom_kill //p' /proc/vmstat 2>/dev/null); echo "${k:-0}""#;

/// What a failed command's own output says when an allocation failed
/// without the kernel killing it.
const OOM_MESSAGES: [&str; 7] = [
    "Cannot allocate memory",
    "MemoryError",
    "out of memory",
    "Out of memory",
    "memory allocation of",
    "std::bad_alloc",
    "JavaScript heap out of memory",
];

/// Whether a command that ended with `exit_code` likely ran out of memory:
/// it failed and the guest kernel's OOM killer ran meanwhile, or its output
/// reports a failed allocation.
fn ran_out_of_memory(exit_code: Option<i32>, oom_kills: u64, output: &[&str]) -> bool {
    exit_code != Some(0)
        && (oom_kills > 0
            || output
                .iter()
                .any(|text| OOM_MESSAGES.iter().any(|m| text.contains(m))))
}

const RUNS_DIR: &str = "/var/lib/elsebot/runs";
const REDACT_MARGIN: usize = crate::db::task_secrets::MAX_VALUE + 64;
/// Bytes of a job's output its row keeps; one reserved to keep more keeps
/// that in `guest_job_outputs` too.
pub const JOB_TAIL: usize = 4000;

const PROBE: &str = r#"b=$(cat "$1/boot" 2>/dev/null) && [ "$b" != "$(cat /proc/sys/kernel/random/boot_id)" ] && [ ! -f "$1/exit" ] && { echo lost; exit 0; }
running_tail=$2; ended_tail=$3; n=$ended_tail
if [ -f "$1/exit" ]; then k=0; k0=$(cat "$1/oom" 2>/dev/null) && k=$(( $(@OOM_KILLS@) - k0 )); echo "done $(cat "$1/exit") $k"; elif [ -f "$1/pid" ] && kill -0 "$(cat "$1/pid")" 2>/dev/null; then echo running; n=$running_tail; else echo lost; fi; tail -c "$n" "$1/out" 2>/dev/null"#;

/// Stop a job's whole process group and confirm it is gone. procps `kill`
/// takes a negative process group (the shell builtin does not). Once it is
/// gone, the browser work of any script that no longer runs is reconciled
/// (`else-browser reconcile` closes the tabs it opened and halts code in
/// those it attached to) and any key or button an input batch held is
/// released (`else-input --release-all`). Prints `stopped` or `alive`.
const KILL: &str = r#"settled() { [ -x /usr/local/bin/else-browser ] && /usr/local/bin/else-browser reconcile > /dev/null 2>&1; [ -x /usr/local/bin/else-input ] && DISPLAY=:99 /usr/local/bin/else-input --release-all > /dev/null 2>&1; echo stopped; exit 0; }
b=$(cat "$1/boot" 2>/dev/null) && [ "$b" != "$(cat /proc/sys/kernel/random/boot_id)" ] && settled
pg=$(cat "$1/pid" 2>/dev/null) || settled
alive() { pgrep -g "$pg" > /dev/null 2>&1; }
alive || settled
/usr/bin/kill -s TERM -- "-$pg" 2>/dev/null
for i in 1 2 3 4 5 6 7 8 9 10; do alive || break; sleep 0.3; done
alive && /usr/bin/kill -s KILL -- "-$pg" 2>/dev/null
for i in 1 2 3 4 5 6 7 8 9 10; do alive || break; sleep 0.2; done
if alive; then echo alive; else [ -f "$1/exit" ] || echo 130 > "$1/exit"; settled; fi"#;

/// Where a job is in its life, as stored in `guest_jobs.status`. A job is
/// `starting` until the guest acknowledges the launch, and `cancelling`
/// from a cancel request until the guest confirms its process group is
/// gone. The last four are terminal.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    sqlx::Type,
    strum::IntoStaticStr,
    strum::Display,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum JobStatus {
    Starting,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    Lost,
}

impl JobStatus {
    pub fn is_ended(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Lost
        )
    }

    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// How a launched job ended, with the exit code each outcome records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Exited {
        code: Option<i32>,
        out_of_memory: bool,
    },
    Cancelled,
    Lost,
}

impl Outcome {
    fn status(self) -> JobStatus {
        match self {
            Self::Exited { code: Some(0), .. } => JobStatus::Completed,
            Self::Exited { .. } => JobStatus::Failed,
            Self::Cancelled => JobStatus::Cancelled,
            Self::Lost => JobStatus::Lost,
        }
    }

    fn exit_code(self) -> Option<i32> {
        match self {
            Self::Exited { code, .. } => code,
            Self::Cancelled => Some(130),
            Self::Lost => None,
        }
    }

    fn out_of_memory(self) -> bool {
        matches!(
            self,
            Self::Exited {
                out_of_memory: true,
                ..
            }
        )
    }
}

/// A job's terminal write: each variant names the states it may end from.
#[derive(Debug, Clone, Copy)]
enum End<'a> {
    /// The launch failed before the guest ran the job.
    StartFailed(&'a str),
    /// Maintenance found a job still `starting` with no lease: its
    /// launcher was interrupted before it held the computer.
    Unlaunched,
    /// A cancel reached a job before it held the computer.
    CancelledUnlaunched,
    /// The guest reported how a launched job ended.
    Ended { outcome: Outcome, output: &'a str },
}

impl End<'_> {
    /// The source states the write is allowed from, as a JSON array, and
    /// whether the job must not hold a lease yet.
    fn sources(self) -> (&'static str, bool) {
        match self {
            Self::StartFailed(_) => (r#"["starting"]"#, false),
            Self::Unlaunched => (r#"["starting"]"#, true),
            Self::CancelledUnlaunched => (r#"["starting","cancelling"]"#, true),
            Self::Ended { .. } => (r#"["starting","running","cancelling"]"#, false),
        }
    }

    fn status(self) -> JobStatus {
        match self {
            Self::StartFailed(_) | Self::Unlaunched => JobStatus::Failed,
            Self::CancelledUnlaunched => JobStatus::Cancelled,
            Self::Ended { outcome, .. } => outcome.status(),
        }
    }
}

/// Ask for a job's process group to be stopped: one job, or with `job_id`
/// `None` every active job of the bot. The request is recorded before any
/// kill is attempted, so maintenance retries the kill until the guest
/// confirms it. Returns each job now `cancelling` with its lease.
pub async fn request_cancel<'c>(
    conn: impl sqlx::SqliteExecutor<'c>,
    bot_id: Uuid,
    job_id: Option<Uuid>,
) -> Result<Vec<(Uuid, Option<Uuid>)>, sqlx::Error> {
    sqlx::query_as(
        "UPDATE guest_jobs SET status = 'cancelling'
         WHERE bot_id = ?1 AND (?2 IS NULL OR id = ?2) AND status IN ('starting', 'running', 'cancelling')
         RETURNING id, lease_id",
    )
    .bind(bot_id)
    .bind(job_id)
    .fetch_all(conn)
    .await
}

/// [`request_cancel`] for every active job of the bot that no turn waits
/// on: the owner's Stop leaves a waited-on job to its wait and a watcher's
/// check to its watcher.
pub async fn request_cancel_unwaited<'c>(
    conn: impl sqlx::SqliteExecutor<'c>,
    bot_id: Uuid,
) -> Result<Vec<(Uuid, Option<Uuid>)>, sqlx::Error> {
    sqlx::query_as(
        "UPDATE guest_jobs SET status = 'cancelling'
         WHERE bot_id = ?1 AND status IN ('starting', 'running', 'cancelling')
           AND id NOT IN (SELECT job_id FROM computer_job_waits WHERE status = 'pending')
           AND id NOT IN (SELECT job_id FROM watcher_checks)
         RETURNING id, lease_id",
    )
    .bind(bot_id)
    .fetch_all(conn)
    .await
}

/// What a tool learns about a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobState {
    pub id: Uuid,
    pub status: JobStatus,
    pub exit_code: Option<i32>,
    pub output_tail: String,
    pub command: String,
    /// The job likely ran out of the computer's memory.
    pub out_of_memory: bool,
}

/// What a failed job needs to run again exactly as it was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rerun {
    pub status: JobStatus,
    pub command: String,
    pub purpose: Option<String>,
    /// Vault entry names whose variables it got.
    pub secrets: Vec<String>,
    pub webhook: Option<Uuid>,
    pub max_duration: Duration,
}

/// How the error of a check job whose Vault entries could not be read
/// starts.
pub const SECRETS_UNREADABLE: &str = "its Vault entries could not be read";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Started {
    Job(Uuid),
    /// The computer could not be held (queued, owner-stopped, ...).
    NotReady(Acquire),
    /// Too many jobs already run on this computer.
    TooMany,
    /// The turn that asked was stopped (or a bot-wide stop is pending).
    Stopped,
}

enum Inspect {
    Out(ExecOutput),
    Gone,
    Paused,
    Unknown,
}

/// A foreground command's result with bounded output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_code: Option<i32>,
    /// The last `TAIL_BYTES` of each stream.
    pub stdout: String,
    pub stderr: String,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    /// The command likely ran out of the computer's memory.
    pub out_of_memory: bool,
}

/// Where the computer keeps a job's whole output, masked like its tail.
pub fn output_file(job_id: Uuid) -> String {
    format!("{JOBS_DIR}/{job_id}/out")
}

/// Drop the saved output of the ended jobs `ids`. Their computer removes
/// their directories, output file included, at its next job launch.
/// Returns how many were pruned.
pub async fn prune_outputs(
    conn: &mut sqlx::SqliteConnection,
    ids: &[Uuid],
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE guest_job_outputs SET output = NULL, pruned = true
         WHERE NOT pruned AND {}
           AND EXISTS (SELECT 1 FROM guest_jobs j WHERE j.id = job_id
                         AND j.status IN ('completed', 'failed', 'cancelled', 'lost'))",
        crate::db::in_ids("job_id", "?1")
    )))
    .bind(sqlx::types::Json(ids))
    .execute(conn)
    .await?
    .rows_affected())
}

fn tail(text: &str, max: usize) -> String {
    text[text.ceil_char_boundary(text.len().saturating_sub(max))..].to_owned()
}

fn with_env(script: &str) -> String {
    script
        .replace("@ENV@", ENV_FROM_STDIN)
        .replace("@OOM_KILLS@", OOM_KILLS)
}

fn env_input(env: &Env) -> Vec<u8> {
    use base64::Engine;
    let mut input = Vec::new();
    for (name, value) in &env.vars {
        input.extend_from_slice(name.as_bytes());
        input.push(b' ');
        input.extend_from_slice(
            base64::engine::general_purpose::STANDARD
                .encode(value.as_bytes())
                .as_bytes(),
        );
        input.push(b'\n');
    }
    input
}

#[derive(Clone)]
pub(super) struct Foreground {
    bot_id: Uuid,
    turn_id: Option<Uuid>,
    runtime_name: String,
    dir: String,
    alive: crate::actor::Actor<bool>,
}

fn parse_run(out: &ExecOutput) -> Option<CommandOutput> {
    let mut lines = out.stdout.splitn(4, '\n');
    let mut status = lines.next()?.split_whitespace();
    let exit_code = status.next().and_then(|code| code.parse::<i32>().ok());
    let oom_kills = status.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    let stdout_bytes = lines.next()?.trim().parse().ok()?;
    let stderr_bytes = lines.next()?.trim().parse().ok()?;
    let rest = lines.next().unwrap_or_default();
    let (stdout, stderr) = rest.split_once("\n\0\n").unwrap_or((rest, ""));
    Some(CommandOutput {
        exit_code,
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
        stdout_bytes,
        stderr_bytes,
        out_of_memory: ran_out_of_memory(exit_code, oom_kills, &[stdout, stderr]),
    })
}

impl ComputerManager {
    pub(super) fn as_guest_user(&self, script: &str) -> (String, Vec<String>) {
        if self.config.desktop {
            (
                "/usr/sbin/runuser".into(),
                vec![
                    "-u".into(),
                    "elsebot".into(),
                    "--".into(),
                    "/bin/sh".into(),
                    "-c".into(),
                    script.into(),
                    "sh".into(),
                ],
            )
        } else {
            (
                "/bin/sh".into(),
                vec!["-c".into(), script.into(), "sh".into()],
            )
        }
    }

    async fn guest(
        &self,
        lease: Uuid,
        script: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<ExecOutput, ComputerError> {
        let (program, mut all) = self.as_guest_user(script);
        all.extend(args.iter().map(|a| (*a).to_owned()));
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        self.exec(lease, &program, &all, timeout).await
    }

    /// A job of this bot, refreshed from the guest while it runs.
    pub async fn job(&self, bot_id: Uuid, job_id: Uuid) -> Result<Option<JobState>, ComputerError> {
        let found: Option<(JobStatus, Option<Uuid>)> =
            sqlx::query_as("SELECT status, lease_id FROM guest_jobs WHERE id = ?1 AND bot_id = ?2")
                .bind(job_id)
                .bind(bot_id)
                .fetch_optional(&self.pool)
                .await?;
        let Some((status, lease)) = found else {
            return Ok(None);
        };
        if let (JobStatus::Running, Some(lease)) = (status, lease) {
            self.probe_job(bot_id, job_id, lease).await?;
        }
        self.load_job(bot_id, job_id).await
    }

    /// How a job of this bot was started, to run it again.
    pub async fn rerun(&self, bot_id: Uuid, job_id: Uuid) -> Result<Option<Rerun>, ComputerError> {
        type Found = (
            JobStatus,
            String,
            Option<String>,
            sqlx::types::Json<Vec<String>>,
            Option<Uuid>,
            f64,
        );
        let found: Option<Found> = sqlx::query_as(
            "SELECT status, command, purpose, secrets, webhook_id,
                    (julianday(deadline) - julianday(started_at)) * 86400.0
             FROM guest_jobs WHERE id = ?1 AND bot_id = ?2",
        )
        .bind(job_id)
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(found.map(
            |(status, command, purpose, secrets, webhook, seconds)| Rerun {
                status,
                command,
                purpose,
                secrets: secrets.0,
                webhook,
                max_duration: Duration::from_secs_f64(seconds.max(60.0)),
            },
        ))
    }

    async fn load_job(
        &self,
        bot_id: Uuid,
        job_id: Uuid,
    ) -> Result<Option<JobState>, ComputerError> {
        let row = sqlx::query(
            "SELECT id, status, exit_code, coalesce(output_tail, '') AS tail, command, out_of_memory
             FROM guest_jobs WHERE id = ?1 AND bot_id = ?2",
        )
        .bind(job_id)
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| JobState {
            id: r.get("id"),
            status: r.get("status"),
            exit_code: r.get("exit_code"),
            output_tail: r.get("tail"),
            command: r.get("command"),
            out_of_memory: r.get("out_of_memory"),
        }))
    }

    async fn inspect_held(
        &self,
        bot_id: Uuid,
        script: &str,
        args: &[&str],
    ) -> Result<Inspect, ComputerError> {
        let row: Option<(String, Observed)> = sqlx::query_as(
            "SELECT runtime_name, observed_state FROM bot_computers WHERE bot_id = ?1",
        )
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some((name, state)) = row else {
            return Ok(Inspect::Gone);
        };
        match state {
            Observed::Running => {}
            Observed::Absent | Observed::Stopped | Observed::Missing => return Ok(Inspect::Gone),
            Observed::Paused => return Ok(Inspect::Paused),
            Observed::Creating
            | Observed::Starting
            | Observed::Pausing
            | Observed::Resuming
            | Observed::Stopping
            | Observed::Error => return Ok(Inspect::Unknown),
        }
        let (program, mut all) = self.as_guest_user(script);
        all.extend(args.iter().map(|a| (*a).to_owned()));
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        match self
            .runtime
            .exec(&name, &program, &all, Duration::from_secs(30))
            .await
        {
            Ok(out) => Ok(Inspect::Out(out)),
            Err(err) => {
                tracing::warn!(bot = %bot_id, error = %err, "inspecting a guest job failed");
                Ok(Inspect::Unknown)
            }
        }
    }

    async fn probe_job(
        &self,
        bot_id: Uuid,
        job_id: Uuid,
        lease: Uuid,
    ) -> Result<(), ComputerError> {
        let dir = format!("{JOBS_DIR}/{job_id}");
        let (names, kept): (Option<sqlx::types::Json<Vec<String>>>, Option<i64>) = sqlx::query_as(
            "SELECT j.secrets, o.keep_bytes FROM guest_jobs j
             LEFT JOIN guest_job_outputs o ON o.job_id = j.id WHERE j.id = ?1",
        )
        .bind(job_id)
        .fetch_one(&self.pool)
        .await?;
        let kept = kept
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(JOB_TAIL);
        let op = self.op(bot_id).await;
        let running = (JOB_TAIL + REDACT_MARGIN).to_string();
        let ended = (kept + REDACT_MARGIN).to_string();
        let out = match self
            .inspect_held(bot_id, &with_env(PROBE), &[&dir, &running, &ended])
            .await?
        {
            Inspect::Out(out) => out,
            Inspect::Gone => {
                drop(op);
                return self.finish_job(job_id, Outcome::Lost, "", lease).await;
            }
            Inspect::Paused | Inspect::Unknown => return Ok(()),
        };
        drop(op);
        let (first, rest) = out
            .stdout
            .split_once('\n')
            .unwrap_or((out.stdout.as_str(), ""));
        let output = self.redact_job(job_id, names, rest).await;
        let output = tail(&output, if first == "running" { JOB_TAIL } else { kept });
        if let Some(done) = first.strip_prefix("done ") {
            let mut done = done.split_whitespace();
            let code = done.next().and_then(|code| code.parse::<i32>().ok());
            let kills = done.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            let outcome = Outcome::Exited {
                code,
                out_of_memory: ran_out_of_memory(code, kills, &[&output]),
            };
            self.finish_job(job_id, outcome, &output, lease).await
        } else if first == "lost" {
            self.finish_job(job_id, Outcome::Lost, &output, lease).await
        } else {
            sqlx::query(
                "UPDATE guest_jobs SET output_tail = ?2 WHERE id = ?1 AND status = 'running'",
            )
            .bind(job_id)
            .bind(output)
            .execute(&self.pool)
            .await?;
            Ok(())
        }
    }

    /// `output` with the values of the job's Vault entries `names` masked.
    async fn redact_job(
        &self,
        job_id: Uuid,
        names: Option<sqlx::types::Json<Vec<String>>>,
        output: &str,
    ) -> String {
        let Some(names) = names.filter(|n| !n.is_empty()) else {
            return output.to_owned();
        };
        match crate::db::task_secrets::resolve(&self.pool, self.secret_key.as_deref(), &names.0)
            .await
        {
            Ok(env) => redact(output, &env.redaction()),
            Err(err) => {
                tracing::warn!(job = %job_id, error = %err, "a job's secrets were not available for redaction");
                output.to_owned()
            }
        }
    }

    /// Record a job's end and wake the waits on it, in one transaction. A
    /// job already past the variant's source states is left as it is.
    async fn end_job(&self, id: Uuid, end: End<'_>) -> Result<(), ComputerError> {
        let (exit_code, output, error) = match end {
            End::StartFailed(error) => (None, None, Some(super::bounded(error, 2000))),
            End::Unlaunched => (None, None, Some("interrupted before launch".to_owned())),
            End::CancelledUnlaunched => (None, None, None),
            End::Ended { outcome, output } => (outcome.exit_code(), Some(output), None),
        };
        let out_of_memory = matches!(end, End::Ended { outcome, .. } if outcome.out_of_memory());
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (states, unleased) = end.sources();
        let kept = output;
        let output = output.map(|output| tail(output, JOB_TAIL));
        let ended = sqlx::query(
            "UPDATE guest_jobs SET status = ?2, exit_code = ?3,
                 output_tail = COALESCE(?4, output_tail), error = COALESCE(?5, error),
                 out_of_memory = ?8,
                 finished_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
             WHERE id = ?1 AND status IN (SELECT value FROM json_each(?6))
               AND (NOT ?7 OR lease_id IS NULL)",
        )
        .bind(id)
        .bind(end.status())
        .bind(exit_code)
        .bind(output)
        .bind(error)
        .bind(states)
        .bind(unleased)
        .bind(out_of_memory)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if let (1, Some(kept)) = (ended, kept) {
            sqlx::query("UPDATE guest_job_outputs SET output = ?2 WHERE job_id = ?1")
                .bind(id)
                .bind(kept)
                .execute(&mut *tx)
                .await?;
        }
        job_waits::publish_settled(&mut tx, id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn finish_job(
        &self,
        job_id: Uuid,
        outcome: Outcome,
        output: &str,
        lease: Uuid,
    ) -> Result<(), ComputerError> {
        self.end_job(job_id, End::Ended { outcome, output }).await?;
        self.release(lease).await
    }

    /// Stop a job (its whole process group). Recorded as cancelled only
    /// once the guest confirms nothing of it runs, or `lost` once its
    /// computer is confirmed stopped; otherwise it stays `cancelling` with
    /// its lease, the error says why, and maintenance retries the kill. A
    /// revoked lease is not evidence.
    pub async fn cancel_job(
        &self,
        bot_id: Uuid,
        job_id: Uuid,
    ) -> Result<Option<JobState>, ComputerError> {
        let requested = request_cancel(&self.pool, bot_id, Some(job_id)).await?;
        if let Some(&(_, lease)) = requested.first() {
            self.kill_job(bot_id, job_id, lease).await?;
        }
        self.load_job(bot_id, job_id).await
    }

    async fn kill_job(
        &self,
        bot_id: Uuid,
        job_id: Uuid,
        lease: Option<Uuid>,
    ) -> Result<(), ComputerError> {
        let op = self.op(bot_id).await;
        let Some(lease) = lease else {
            return self.end_job(job_id, End::CancelledUnlaunched).await;
        };
        let dir = format!("{JOBS_DIR}/{job_id}");
        let mut resumed = false;
        let note = loop {
            break match self.inspect_held(bot_id, KILL, &[&dir]).await? {
                Inspect::Out(out) if out.stdout.trim_end().ends_with("stopped") => {
                    drop(op);
                    return self.finish_job(job_id, Outcome::Cancelled, "", lease).await;
                }
                Inspect::Out(out) => format!("cancellation not confirmed: {}", out.stdout.trim()),
                Inspect::Gone => {
                    drop(op);
                    return self.finish_job(job_id, Outcome::Lost, "", lease).await;
                }
                Inspect::Paused if self.bot_stopping(bot_id).await? => {
                    if self.stop_held(bot_id, super::Reason::ForJobs).await? {
                        return self.settle_stopped(bot_id, job_id).await;
                    }
                    "the computer is paused and could not be stopped".into()
                }
                Inspect::Paused if !resumed => match self.resume_to_kill(bot_id).await? {
                    None => {
                        resumed = true;
                        continue;
                    }
                    Some(note) => note,
                },
                Inspect::Paused => "the computer is paused".into(),
                Inspect::Unknown => "the computer did not answer".into(),
            };
        };
        sqlx::query("UPDATE guest_jobs SET error = ?2 WHERE id = ?1")
            .bind(job_id)
            .bind(super::bounded(&note, 2000))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn bot_stopping(&self, bot_id: Uuid) -> Result<bool, ComputerError> {
        let active: Option<bool> = sqlx::query_scalar(
            "SELECT status = 'active' AND NOT cancel_pending FROM bots WHERE id = ?1",
        )
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(active != Some(true))
    }

    /// Record the job and every `cancelling` job of the bot as cancelled
    /// once its computer is confirmed stopped.
    async fn settle_stopped(&self, bot_id: Uuid, job_id: Uuid) -> Result<(), ComputerError> {
        let jobs: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT id, lease_id FROM guest_jobs
             WHERE bot_id = ?1 AND lease_id IS NOT NULL AND (id = ?2 OR status = 'cancelling')
               AND status IN ('starting', 'running', 'cancelling')",
        )
        .bind(bot_id)
        .bind(job_id)
        .fetch_all(&self.pool)
        .await?;
        for (job, lease) in jobs {
            self.finish_job(job, Outcome::Cancelled, "", lease).await?;
        }
        Ok(())
    }

    /// Resume a paused computer so one job's process group can be killed
    /// without stopping the computer, which would end the bot's other jobs.
    /// Returns why it was not resumed. The caller holds the operation lock.
    async fn resume_to_kill(&self, bot_id: Uuid) -> Result<Option<String>, ComputerError> {
        let name: Option<String> = sqlx::query_scalar(
            "SELECT runtime_name FROM bot_computers
             WHERE bot_id = ?1 AND observed_state = 'paused' AND desired_state = 'auto'
               AND NOT EXISTS (SELECT 1 FROM computer_upgrades WHERE bot_id = ?1 AND state = 'started')",
        )
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(name) = name else {
            return Ok(Some("the computer is paused".into()));
        };
        match self.resume_held(bot_id, &name).await {
            Ok(()) => {
                self.stop_held(bot_id, super::Reason::MustStop).await?;
                Ok(None)
            }
            Err(err) => {
                let note = format!("resuming the computer failed: {err}");
                self.observe_after_failure(bot_id, Observed::Paused, &note)
                    .await?;
                Ok(Some(note))
            }
        }
    }

    /// Retry the kill of each of the bot's `cancelling` jobs, for the
    /// offline upgrade command, which runs no maintenance loop.
    pub(super) async fn confirm_cancels(&self, bot_id: Uuid) -> Result<(), ComputerError> {
        let jobs: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
            "SELECT id, lease_id FROM guest_jobs WHERE bot_id = ?1 AND status = 'cancelling'",
        )
        .bind(bot_id)
        .fetch_all(&self.pool)
        .await?;
        for (job, lease) in jobs {
            self.kill_job(bot_id, job, lease).await?;
        }
        Ok(())
    }

    pub(super) async fn poll_jobs(&self, cancel: &CancellationToken) -> Result<(), ComputerError> {
        let jobs: Vec<(Uuid, Uuid, Option<Uuid>, JobStatus, bool)> = sqlx::query_as(
            "SELECT id, bot_id, lease_id, status, deadline < strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
             FROM guest_jobs
             WHERE status IN ('running', 'cancelling')
                OR (status = 'starting' AND started_at < strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', printf('%+f seconds', -?1)))",
        )
        .bind(STALE_START.as_secs_f64())
        .fetch_all(&self.pool)
        .await?;
        for (job, bot, lease, status, overdue) in jobs {
            if cancel.is_cancelled() {
                return Ok(());
            }
            let result = async {
                if status == JobStatus::Cancelling {
                    return self.kill_job(bot, job, lease).await;
                }
                let Some(lease) = lease else {
                    return self.end_job(job, End::Unlaunched).await;
                };
                if overdue {
                    sqlx::query("UPDATE guest_jobs SET error = 'deadline exceeded' WHERE id = ?1")
                        .bind(job)
                        .execute(&self.pool)
                        .await?;
                    self.kill_job(bot, job, Some(lease)).await
                } else {
                    if status == JobStatus::Starting {
                        sqlx::query(
                            "UPDATE guest_jobs SET status = 'running' WHERE id = ?1 AND status = 'starting'",
                        )
                        .bind(job)
                        .execute(&self.pool)
                        .await?;
                    }
                    self.probe_job(bot, job, lease).await
                }
            }
            .await;
            if let Err(err) = result {
                tracing::warn!(job = %job, error = %err, "polling a guest job failed");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    const TOKEN: &str = "gho_dummy0123456789abcdefDUMMY";

    fn filtered(writes: &[Vec<u8>]) -> String {
        let mut filter = Command::new("python3")
            .args(["-I", "-S", "-c", FILTER])
            .env_clear()
            .env("ELSE_REDACT_VARS", " ELSE_GITHUB_TOKEN")
            .env("ELSE_GITHUB_TOKEN", TOKEN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = filter.stdin.take().unwrap();
        let out = std::thread::scope(|scope| {
            scope.spawn(move || {
                for write in writes {
                    stdin.write_all(write).unwrap();
                    stdin.flush().unwrap();
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            filter.wait_with_output().unwrap()
        });
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn the_guest_filter_masks_a_secret_split_across_reads() {
        let (head, rest) = TOKEN.split_at(9);
        let cases: Vec<Vec<Vec<u8>>> = vec![
            vec![format!("a {head}").into(), format!("{rest} b\n").into()],
            TOKEN.bytes().map(|byte| vec![byte]).collect(),
            vec![[vec![b'x'; 65_530], TOKEN.as_bytes().to_vec()].concat()],
            vec![format!("{TOKEN}{TOKEN}").into()],
            vec![format!("end {head}").into(), rest.into()],
        ];
        for writes in cases {
            let out = filtered(&writes);
            assert!(!out.contains(head), "{}", tail(&out, 200));
            assert!(out.contains("[secret ELSE_GITHUB_TOKEN]"));
        }
    }

    #[test]
    fn command_output_is_parsed_from_the_run_script_format() {
        let out = ExecOutput {
            status: Some(0),
            stdout: "3\n12\n4\nhello world\n\n\0\nwarn".into(),
            stderr: String::new(),
            truncated: false,
        };
        let parsed = parse_run(&out).unwrap();
        assert_eq!(parsed.exit_code, Some(3));
        assert_eq!((parsed.stdout_bytes, parsed.stderr_bytes), (12, 4));
        assert_eq!(parsed.stdout, "hello world\n");
        assert_eq!(parsed.stderr, "warn");
        assert!(!parsed.out_of_memory);
    }

    #[test]
    fn a_failed_command_is_out_of_memory_when_the_oom_killer_ran_or_it_says_so() {
        let run = |status: &str, stderr: &str| {
            parse_run(&ExecOutput {
                status: Some(0),
                stdout: format!("{status}\n0\n{}\n\n\0\n{stderr}", stderr.len()),
                stderr: String::new(),
                truncated: false,
            })
            .unwrap()
            .out_of_memory
        };
        assert!(run("137 1", ""), "killed by the OOM killer");
        assert!(run("101 0", "memory allocation of 4096 bytes failed"));
        assert!(run("1 0", "MemoryError"));
        assert!(!run("137 0", ""), "a SIGKILL without the OOM killer");
        assert!(!run("0 1", ""), "another process was killed");
        assert!(!run("137", ""), "an older guest script reports no count");
    }
}
