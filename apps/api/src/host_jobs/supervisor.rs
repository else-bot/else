//! The detached process that runs one host job: the API binary started
//! with [`WORKER_ARG`] and the job's directory. It owns the command's
//! process group; the API owns the record. They never signal each other
//! and share only the directory (`files.rs`). The supervisor enforces
//! cancel and the deadline itself, so both hold while the API is down.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::process::{Pid, Signal};
use uuid::Uuid;

use super::files::{Exit, JobDir};

/// The first argument that turns the API binary into a job supervisor.
pub const WORKER_ARG: &str = "--else-host-job";
const POLL: Duration = Duration::from_millis(500);
const TERM_GRACE: Duration = Duration::from_secs(10);

static WORKER: OnceLock<PathBuf> = OnceLock::new();

/// Name the executable that starts with [`WORKER_ARG`] and calls
/// [`run_worker`].
pub fn use_worker(executable: PathBuf) {
    let _ = WORKER.set(executable);
}

/// Use the running API binary. Its path, not `/proc/self/exe`: a service
/// manager starts the supervisor in its own process.
pub fn use_this_executable() {
    if let Ok(executable) = std::env::current_exe() {
        use_worker(executable);
    }
}

/// How a supervisor is started so it outlives the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// In its own transient systemd user unit: a unit's stop ends its whole
    /// cgroup, so a child of the API would die with every API restart.
    SystemdUnit,
    /// As a child that starts a new session at once. launchd and a plain
    /// process kill only their own process group.
    Session,
}

impl Launch {
    /// `SystemdUnit` when this process runs as a systemd unit.
    pub fn detect() -> Self {
        if cfg!(target_os = "linux") && std::env::var_os("INVOCATION_ID").is_some() {
            Self::SystemdUnit
        } else {
            Self::Session
        }
    }
}

/// Start a supervisor for `dir`. `Err` only when it certainly did not
/// start.
pub(super) async fn launch(launch: Launch, id: Uuid, dir: &JobDir) -> Result<(), String> {
    let executable = WORKER
        .get()
        .filter(|path| path.exists())
        .ok_or("else.bot's own executable is missing; it may have just been updated")?
        .clone();
    match launch {
        Launch::SystemdUnit => {
            let output = tokio::process::Command::new("systemd-run")
                .args(["--user", "--quiet", "--collect", "--property=Type=exec"])
                .arg(format!("--unit=else-host-job-{id}"))
                .arg("--")
                .arg(&executable)
                .arg(WORKER_ARG)
                .arg(dir.path())
                .env_clear()
                .envs(std::env::vars_os().filter(|(name, _)| {
                    matches!(
                        name.to_str(),
                        Some("HOME" | "PATH" | "XDG_RUNTIME_DIR" | "DBUS_SESSION_BUS_ADDRESS")
                    )
                }))
                .stdin(Stdio::null())
                .output()
                .await
                .map_err(|err| format!("systemd-run: {err}"))?;
            if output.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "systemd-run: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            }
        }
        Launch::Session => {
            let mut child = std::process::Command::new(&executable)
                .arg(WORKER_ARG)
                .arg(dir.path())
                .env_clear()
                .current_dir("/")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|err| format!("{}: {err}", executable.display()))?;
            std::thread::spawn(move || child.wait());
            Ok(())
        }
    }
}

/// Run the job in the directory named by the next argument, and exit.
pub fn run_worker() -> ! {
    let _ = rustix::process::setsid();
    let Some(path) = std::env::args_os().nth(2) else {
        std::process::exit(2);
    };
    let dir = JobDir::at(path.into());
    let Ok(Some(claim)) = dir.claim() else {
        std::process::exit(0);
    };
    let exit = supervise(&dir);
    if dir.record(&exit).is_err() {
        std::process::exit(1);
    }
    drop(claim);
    std::process::exit(0)
}

fn supervise(dir: &JobDir) -> Exit {
    let spec = match dir.spec() {
        Ok(spec) => spec,
        Err(err) => {
            return Exit::Unstartable {
                error: format!("its spec is unreadable: {err}"),
            };
        }
    };
    if dir.stop_requested() {
        return Exit::Cancelled;
    }
    let (reader, writer) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(err) => {
            return Exit::Unstartable {
                error: format!("no output pipe: {err}"),
            };
        }
    };
    let shell = if std::path::Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "/bin/sh"
    };
    let spawned = {
        use std::os::unix::process::CommandExt as _;
        let stderr = writer.try_clone();
        let mut command = std::process::Command::new(shell);
        command
            .arg("-c")
            .arg(&spec.command)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(writer)
            .process_group(0);
        match stderr {
            Ok(stderr) => command.stderr(stderr).spawn(),
            Err(err) => Err(err),
        }
    };
    let mut child = match spawned {
        Ok(child) => child,
        Err(err) => {
            return Exit::Unstartable {
                error: format!("{shell}: {err}"),
            };
        }
    };
    let Some(group) = Pid::from_raw(child.id() as i32) else {
        let _ = child.kill();
        let _ = child.wait();
        return Exit::Unstartable {
            error: "it started without a process ID".into(),
        };
    };
    let copier = {
        let dir = JobDir::at(dir.path().to_owned());
        std::thread::spawn(move || dir.copy_output(reader))
    };
    let stopped = loop {
        if exited(group) {
            break None;
        }
        if dir.stop_requested() {
            terminate(group);
            break Some(Exit::Cancelled);
        }
        if now_unix() >= spec.deadline_unix {
            terminate(group);
            break Some(Exit::Deadline);
        }
        std::thread::sleep(POLL);
    };
    // Its leader is still unreaped, so the group ID is still this job's.
    let _ = rustix::process::kill_process_group(group, Signal::KILL);
    let status = child.wait();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !copier.is_finished() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    stopped.unwrap_or_else(|| Exit::Exited {
        code: status.map_or(128, code),
    })
}

/// Whether the group's leader has exited, leaving it unreaped.
fn exited(leader: Pid) -> bool {
    use rustix::process::{WaitId, WaitIdOptions};
    rustix::process::waitid(
        WaitId::Pid(leader),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .map_or(true, |status| status.is_some())
}

/// TERM the group, then KILL it after [`TERM_GRACE`] unless its leader
/// exited.
fn terminate(group: Pid) {
    let _ = rustix::process::kill_process_group(group, Signal::TERM);
    let deadline = std::time::Instant::now() + TERM_GRACE;
    while std::time::Instant::now() < deadline {
        if exited(group) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = rustix::process::kill_process_group(group, Signal::KILL);
}

fn code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt as _;
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(128)
}

pub(super) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_jobs::files::Spec;

    #[test]
    fn a_job_asked_to_stop_before_its_supervisor_took_it_never_runs() {
        let root = tempfile::tempdir().unwrap();
        let dir = JobDir::of(root.path(), Uuid::new_v4());
        dir.create(&Spec {
            command: "echo > ran".into(),
            cwd: root.path().into(),
            env: vec![],
            deadline_unix: now_unix() + 60,
        })
        .unwrap();
        dir.request_stop().unwrap();
        let _claim = dir.claim().unwrap().expect("the late supervisor takes it");

        assert_eq!(supervise(&dir), Exit::Cancelled);
        assert!(!root.path().join("ran").exists(), "the command never ran");
    }
}
