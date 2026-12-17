//! A thin adapter over the pinned Microsandbox runtime (`msb` v0.7.13).
//!
//! else.bot keeps its own runtime home (`MSB_HOME` under the API data
//! directory), so the owner's own Microsandbox state is never touched. The
//! adapter only creates, starts, stops, pauses, resumes, inspects, and runs
//! commands in named computers, exports and restores their disks for
//! backups, and gives a stopped computer's freed disk blocks back to the
//! host. It never replaces, prunes, or removes a computer: those destroy
//! saved disks and belong to an explicit future operation.
//! `msb exec` starts a stopped computer as a side effect, so callers run
//! commands only after the manager has established the computer is running.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::process::Command;

/// Observed runtime state of a named computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeState {
    Running,
    Paused,
    Stopped,
    /// Any other status, such as msb's Draining; not usable.
    Failed,
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("the computer runtime is unavailable: {0}")]
    Unavailable(String),
    #[error("{operation} failed: {message}")]
    Failed { operation: String, message: String },
    /// A create could not bind the desktop's host port; another port may work.
    #[error("create failed: {0}")]
    PortInUse(String),
}

/// A running computer's live use, as the runtime last sampled it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Usage {
    /// Percent of one vCPU: 200 is two busy vCPUs.
    pub cpu_percent: f32,
    /// The vCPUs it runs with now, when the runtime knows.
    pub cpus: Option<u32>,
    /// Memory the guest uses, when it reported it.
    pub memory_bytes: Option<u64>,
    pub memory_limit_bytes: u64,
    /// The guest's writable disk, used and in all, when it reported them.
    pub disk: Option<(u64, u64)>,
}

/// Output of a command run in a computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// Output beyond the capture limit was discarded.
    pub truncated: bool,
}

/// Bytes kept from each of stdout and stderr; the rest is read and dropped
/// so a noisy guest cannot exhaust host memory.
pub const OUTPUT_LIMIT: usize = 1024 * 1024;

/// The runtime version whose behavior was verified.
pub const VERIFIED_VERSION: &str = "msb 0.7.13";

/// This host's CPU architecture as OCI image platforms name it.
pub fn host_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// An OCI image reference safe to pass as one positional argument.
pub fn valid_image(image: &str) -> bool {
    !image.is_empty()
        && image.len() <= 512
        && !image.starts_with('-')
        && image
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/:@+".contains(c))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub name: String,
    pub image: String,
    pub cpus: u32,
    pub memory_mib: u32,
    /// The vCPUs and memory a running computer may grow to (the boot size
    /// when it cannot grow).
    pub max_cpus: u32,
    pub max_memory_mib: u32,
    /// Microsandbox network profile (`public`: internet only, no host,
    /// private, or link-local networks).
    pub network: String,
    /// Published ports as `127.0.0.1:HOST:GUEST` (host loopback only).
    pub ports: Vec<(u16, u16)>,
    /// Host files copied into the guest at creation: (host path, guest path).
    pub files: Vec<(PathBuf, String)>,
    /// Host directories mounted live into the guest.
    pub mounts: Vec<Mount>,
    /// Another computer's disk, attached read-only.
    pub disk: Option<ReadOnlyDisk>,
    /// The size of the computer's own disk; `None` keeps the runtime's
    /// default.
    pub disk_bytes: Option<u64>,
}

/// The image format of a computer's writable disk file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskFormat {
    Raw,
    Qcow2,
}

/// What a computer's disk costs the host, and what its files take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskBytes {
    /// The bytes the host holds for the computer's files.
    pub host: u64,
    pub files: DiskFiles,
}

/// What is known of the files on a computer's disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskFiles {
    /// The disk is one raw file of its own, holding this many bytes of
    /// files. Exact only while the computer is stopped: a running guest
    /// updates the counts on its disk when it stops.
    Counted(u64),
    /// The computer was restored from a backup: its base is the imported
    /// backup's raw file, and its writes go to a qcow2 layer over it.
    /// Reclaiming it first merges both into a raw file of its own.
    Restored,
    Unknown,
}

/// A computer's writable disk file, attached read-only at `guest` in
/// another computer. The disk is the guest's overlayfs upper filesystem: its
/// `upper` directory holds every file the computer changed or added over its
/// image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyDisk {
    pub host: PathBuf,
    pub format: DiskFormat,
    pub guest: String,
}

/// A host directory mounted live into a computer, its files presented there
/// as owned by `uid` (and the group of the same ID).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub host: PathBuf,
    pub guest: String,
    pub uid: u32,
}

#[async_trait]
pub trait ComputerRuntime: Send + Sync {
    /// Every computer in this runtime home, without changing any.
    async fn list(&self) -> Result<Vec<(String, RuntimeState)>, RuntimeError>;
    /// Create and boot a new computer. Fails if the name exists.
    async fn create(&self, spec: &Spec) -> Result<(), RuntimeError>;
    async fn start(&self, name: &str) -> Result<(), RuntimeError>;
    async fn stop(&self, name: &str) -> Result<(), RuntimeError>;
    async fn pause(&self, name: &str) -> Result<(), RuntimeError>;
    async fn resume(&self, name: &str) -> Result<(), RuntimeError>;

    /// Grow a running computer's vCPUs and memory, within the maximums it
    /// booted with. The guest keeps the added memory until it stops.
    async fn grow(&self, name: &str, cpus: u32, memory_mib: u32) -> Result<(), RuntimeError> {
        let _ = (name, cpus, memory_mib);
        Err(RuntimeError::Unavailable(
            "this runtime cannot resize a computer".into(),
        ))
    }

    /// Set a stopped computer's boot vCPUs and memory and the maximums it
    /// may grow to, for its next start.
    async fn configure(
        &self,
        name: &str,
        cpus: u32,
        memory_mib: u32,
        max_cpus: u32,
        max_memory_mib: u32,
    ) -> Result<(), RuntimeError> {
        let _ = (name, cpus, memory_mib, max_cpus, max_memory_mib);
        Err(RuntimeError::Unavailable(
            "this runtime cannot resize a computer".into(),
        ))
    }
    /// Run a command in a running computer.
    async fn exec(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError>;

    /// Run a command with `input` on its standard input (task secrets are
    /// sent this way, never in arguments).
    async fn exec_input(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        input: &[u8],
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        let _ = (name, program, args, input, timeout);
        Err(RuntimeError::Unavailable(
            "this runtime cannot pass input to a command".into(),
        ))
    }

    /// Run a command with its standard output written to the host file
    /// `stdout`, so the output can outgrow both memory and the guest's disk.
    /// Only standard error is captured.
    async fn exec_to_file(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        stdout: &Path,
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        let _ = (name, program, args, stdout, timeout);
        Err(RuntimeError::Unavailable(
            "this runtime cannot stream a command's output".into(),
        ))
    }

    /// Run a command with the host file `stdin` on its standard input.
    async fn exec_from_file(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        stdin: &Path,
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        let _ = (name, program, args, stdin, timeout);
        Err(RuntimeError::Unavailable(
            "this runtime cannot stream a command's input".into(),
        ))
    }

    /// Copy a guest file to a host path.
    async fn copy_out(&self, name: &str, guest: &str, host: &Path) -> Result<(), RuntimeError>;

    /// Export a stopped computer's disk to an archive at `archive`, with its
    /// image when `with_image`. An archive without its image
    /// restores only where the image is already cached, such as after
    /// importing an archive that carries it. The computer is not started.
    async fn export_disk(
        &self,
        name: &str,
        archive: &Path,
        with_image: bool,
    ) -> Result<(), RuntimeError> {
        let _ = (name, archive, with_image);
        Err(RuntimeError::Unavailable(
            "disk export is not supported".into(),
        ))
    }

    /// Create computer `spec.name` from a standalone disk archive, with the
    /// spec's resources, ports, and network policy, and leave it stopped.
    async fn restore_disk(&self, archive: &Path, spec: &Spec) -> Result<(), RuntimeError> {
        let _ = (archive, spec);
        Err(RuntimeError::Unavailable(
            "disk restore is not supported".into(),
        ))
    }

    /// The file that holds a stopped computer's writable disk now, for
    /// reading it without booting the computer.
    async fn root_disk(&self, name: &str) -> Result<(PathBuf, DiskFormat), RuntimeError> {
        let _ = name;
        Err(RuntimeError::Unavailable(
            "reading a computer's disk is not supported".into(),
        ))
    }

    /// Resolve `image` from its registry again, for this host's platform,
    /// so new computers stop using a copy that a disk archive carried from
    /// a host of another architecture. Computers already created from that
    /// copy keep it.
    async fn refresh_image(&self, image: &str) -> Result<(), RuntimeError> {
        let _ = image;
        Err(RuntimeError::Unavailable(
            "refreshing an image is not supported".into(),
        ))
    }

    /// The host directories mounted into a computer, as it was created.
    async fn mounts(&self, name: &str) -> Result<Vec<Mount>, RuntimeError> {
        let _ = name;
        Ok(Vec::new())
    }

    /// Remove a stopped computer and its disk. Only used for a computer
    /// else.bot itself just created and never handed out (a failed image
    /// upgrade's replacement).
    async fn remove(&self, name: &str) -> Result<(), RuntimeError> {
        let _ = name;
        Err(RuntimeError::Unavailable("remove is not supported".into()))
    }

    /// Live use of each running computer, by name. The runtime samples it
    /// continuously, so reading it is cheap.
    async fn usage(&self) -> Result<HashMap<String, Usage>, RuntimeError> {
        Ok(HashMap::new())
    }

    /// The disk of each computer, stopped ones included, by name. This
    /// scans their files.
    async fn disks(&self) -> Result<HashMap<String, DiskBytes>, RuntimeError> {
        Ok(HashMap::new())
    }

    /// Give the blocks a stopped computer's files no longer use back to the
    /// host. The caller holds the computer stopped. Only a disk whose files
    /// are [`DiskFiles::Counted`] or [`DiskFiles::Restored`] can be
    /// reclaimed.
    async fn reclaim_disk(&self, name: &str) -> Result<(), RuntimeError> {
        let _ = name;
        Err(RuntimeError::Unavailable(
            "reclaiming disk space is not supported".into(),
        ))
    }

    /// Remove the files a failed conversion of the stopped computer
    /// `name`'s restored disk can leave beside it, none of which its disk
    /// uses. The caller holds the computer stopped. Returns each file found
    /// with the host bytes removing it freed, or why it stays.
    async fn remove_leftovers(
        &self,
        name: &str,
    ) -> Result<Vec<(PathBuf, Result<u64, RuntimeError>)>, RuntimeError> {
        let _ = name;
        Ok(Vec::new())
    }

    /// Remove the backups imported to restore computers that no longer read
    /// them: computers since deleted, and ones whose disk became a raw file
    /// of its own. Returns each such computer's name with the host bytes
    /// its import held, or why it stays.
    async fn forget_unused_imports(
        &self,
    ) -> Result<Vec<(String, Result<u64, RuntimeError>)>, RuntimeError> {
        Ok(Vec::new())
    }

    /// The host filesystem holding `path`, where the computers' disks live.
    async fn host_space(&self, path: &Path) -> std::io::Result<super::disk::Space> {
        super::disk::host_space(path)
    }

    async fn state(&self, name: &str) -> Result<Option<RuntimeState>, RuntimeError> {
        Ok(self
            .list()
            .await?
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, s)| s))
    }
}

/// `msb` with a private runtime home.
pub struct Msb {
    program: PathBuf,
    home: PathBuf,
    libkrunfw: Option<PathBuf>,
}

const CONTROL_TIMEOUT: Duration = Duration::from_secs(120);
/// Metrics are read from shared memory; the list that shows them is polled.
const METRICS_TIMEOUT: Duration = Duration::from_secs(10);
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(1800);
/// One `e2fsck` pass over a disk of up to 64 GiB.
const RECLAIM_TIMEOUT: Duration = Duration::from_secs(1800);

/// The network policy for a restored computer. `msb snapshot restore` does
/// not carry the source's policy (verified with v0.7.13: a restored sandbox
/// had none), so it is stated explicitly. `public` is the same policy
/// `create --net public` records: egress denied except DNS and public
/// destinations, ingress (published host-loopback ports) allowed.
pub fn restore_network_args(network: &str) -> Result<Vec<String>, RuntimeError> {
    let rules: &[&str] = match network {
        "public" => &[
            "--net-default",
            "deny",
            "--net-rule",
            "allow@dns",
            "--net-rule",
            "allow@public",
            "--net-rule",
            "allow:ingress@any",
        ],
        "none" => &["--no-net"],
        other => {
            return Err(RuntimeError::Failed {
                operation: "restore".into(),
                message: format!("no restore policy for network profile {other}"),
            });
        }
    };
    Ok(rules.iter().map(|r| (*r).to_owned()).collect())
}

impl Msb {
    /// Locate `msb` (explicit path, `PATH`, or `~/.microsandbox/bin`) and its
    /// firmware, with the runtime home under `data_dir`.
    pub fn detect(data_dir: &Path, explicit: Option<PathBuf>) -> Result<Self, RuntimeError> {
        let home_dir = std::env::var_os("HOME").map(PathBuf::from);
        let program = explicit
            .or_else(|| {
                std::env::var_os("PATH").and_then(|path| {
                    std::env::split_paths(&path)
                        .map(|dir| dir.join("msb"))
                        .find(|p| p.is_file())
                })
            })
            .or_else(|| {
                home_dir
                    .as_ref()
                    .map(|h| h.join(".microsandbox/bin/msb"))
                    .filter(|p| p.is_file())
            })
            .ok_or_else(|| RuntimeError::Unavailable("msb was not found".into()))?;
        let program = std::fs::canonicalize(&program).unwrap_or(program);
        let version = std::process::Command::new(&program)
            .arg("--version")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
        let allow = std::env::var("ELSE_MSB_ALLOW_UNVERIFIED").as_deref() == Ok("1");
        if version != VERIFIED_VERSION && !allow {
            return Err(RuntimeError::Unavailable(format!(
                "{} is not the verified runtime ({VERIFIED_VERSION}); set \
                 ELSE_MSB_ALLOW_UNVERIFIED=1 after checking it",
                if version.is_empty() {
                    "this msb"
                } else {
                    &version
                }
            )));
        }
        // The firmware ships next to the binary (`../lib/libkrunfw.so.*`, or
        // `libkrunfw.*.dylib` on macOS).
        let libkrunfw = program.parent().and_then(|bin| {
            let lib = bin.parent()?.join("lib");
            let mut found: Vec<PathBuf> = std::fs::read_dir(lib)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                        n.starts_with("libkrunfw.so.")
                            || (n.starts_with("libkrunfw.") && n.ends_with(".dylib"))
                    })
                })
                .collect();
            found.sort();
            found.pop()
        });
        if libkrunfw.is_none() {
            return Err(RuntimeError::Unavailable(
                "the libkrunfw firmware bundled with msb was not found".into(),
            ));
        }
        let home = data_dir.join("microsandbox");
        std::fs::create_dir_all(&home)
            .map_err(|e| RuntimeError::Unavailable(format!("runtime home: {e}")))?;
        Ok(Self {
            program,
            home,
            libkrunfw,
        })
    }

    /// Merge the stopped restored computer `name`'s disk, `head` over
    /// `base`, into a raw file of its own, once the merged file checks
    /// clean: by a full `e2fsck` where there is one, or else by its ext4
    /// checksums and clean unmount ([`super::ext4::free_runs`]). The snapshot imported for it goes first: the
    /// computer keeps its own link to the base, the backup set keeps its
    /// own archive, and nothing else uses the import. A crash or
    /// cancellation at any step leaves a disk that reads the same, and the
    /// next reclaim converts it again.
    async fn convert_restored(
        &self,
        name: &str,
        e2fsck: Option<&Path>,
        base: &Path,
        head: &Path,
    ) -> Result<(), RuntimeError> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let failed = |message: String| RuntimeError::Failed {
            operation: "convert restored disk".into(),
            message,
        };
        self.forget_import(name).await?;
        let root_disk = root_disk_json(&self.home, name)
            .ok_or_else(|| failed(format!("{name} is not a computer name")))?;
        let flat = base.with_file_name("upper.flat");
        match tokio::fs::remove_file(&flat).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(failed(format!("{}: {e}", flat.display())));
            }
            _ => {}
        }
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        // Ending early, dropped or failed, stops the merge and removes its
        // file. Once the file has replaced the base, its name is gone.
        let _abandon = std::mem::DropGuard::new((stop.clone(), flat.clone()), |(stop, flat)| {
            stop.store(true, Ordering::Relaxed);
            let _ = std::fs::remove_file(flat);
        });
        let (from, to, out) = (head.to_owned(), base.to_owned(), flat.clone());
        tokio::task::spawn_blocking(move || super::flatten::flatten(&from, &to, &out, &stop))
            .await
            .map_err(|e| failed(e.to_string()))?
            .map_err(|e| failed(format!("merging {}: {e}", head.display())))?;
        let unclean = |why: String| failed(format!("the merged disk is not clean: {why}"));
        match e2fsck {
            Some(e2fsck) => {
                let out = run_e2fsck(e2fsck, &["-f", "-n"], &flat)
                    .await
                    .map_err(failed)?;
                if out.status.code() != Some(0) {
                    return Err(unclean(last_line(
                        &String::from_utf8_lossy(&out.stderr),
                        &String::from_utf8_lossy(&out.stdout),
                    )));
                }
            }
            None => {
                let merged = flat.clone();
                let checked = tokio::task::spawn_blocking(move || {
                    std::fs::File::open(&merged)
                        .map_err(super::ext4::Error::Io)
                        .and_then(|file| super::ext4::free_runs(&file))
                })
                .await
                .map_err(|e| failed(e.to_string()))?;
                match checked {
                    Ok(_) => {}
                    Err(super::ext4::Error::Refused(why)) => {
                        return Err(RuntimeError::Unavailable(why));
                    }
                    Err(e) => return Err(unclean(e.to_string())),
                }
            }
        }
        // A few renames, run in place so no cancellation splits them from
        // the operation lock.
        adopt_flat(&flat, base, head, &root_disk)
            .map_err(|e| failed(format!("switching to the merged disk: {e}")))
    }

    /// Remove the snapshots imported to restore the computer `name`.
    async fn forget_import(&self, name: &str) -> Result<(), RuntimeError> {
        let group = self.home.join("snapshots").join(import_group(name));
        let failed = |e: std::io::Error| RuntimeError::Failed {
            operation: "snapshot remove".into(),
            message: format!("{}: {e}", group.display()),
        };
        let mut entries = match tokio::fs::read_dir(&group).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(failed(e)),
        };
        while let Some(entry) = entries.next_entry().await.map_err(failed)? {
            if entry.file_name().to_string_lossy().starts_with("snap_") {
                let member = entry.path().display().to_string();
                self.run_checked(
                    "snapshot remove",
                    &["snapshot", "remove", "--quiet", &member],
                )
                .await?;
            }
        }
        Ok(())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command
            .env("MSB_HOME", &self.home)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        if let Some(lib) = &self.libkrunfw {
            command.env("MSB_LIBKRUNFW_PATH", lib);
        }
        command
    }

    async fn run(
        &self,
        operation: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        self.run_io(operation, args, Stdin::Null, None, timeout)
            .await
    }

    /// Run `msb` with `stdin` as its input and its standard output captured,
    /// or written to `stdout` when given.
    async fn run_io(
        &self,
        operation: &str,
        args: &[&str],
        stdin: Stdin<'_>,
        stdout: Option<std::fs::File>,
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        use std::process::Stdio;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut command = self.command();
        command.args(args).stderr(Stdio::piped());
        command.stdout(stdout.map_or_else(Stdio::piped, Stdio::from));
        let input = match stdin {
            Stdin::Null => None,
            Stdin::Bytes(input) => {
                command.stdin(Stdio::piped());
                Some(input)
            }
            Stdin::File(file) => {
                command.stdin(Stdio::from(file));
                None
            }
        };
        let mut child = command
            .spawn()
            .map_err(|e| RuntimeError::Unavailable(e.to_string()))?;
        if let Some(input) = input {
            let mut stdin = child.stdin.take().expect("piped");
            let written = tokio::time::timeout(timeout, async {
                stdin.write_all(input).await?;
                stdin.shutdown().await
            })
            .await;
            drop(stdin);
            if !matches!(written, Ok(Ok(()))) {
                return Err(RuntimeError::Failed {
                    operation: operation.into(),
                    message: "the command's input could not be written".into(),
                });
            }
        }
        async fn capture(stream: Option<impl tokio::io::AsyncRead + Unpin>) -> (Vec<u8>, bool) {
            let mut kept = Vec::new();
            let mut truncated = false;
            let Some(mut stream) = stream else {
                return (kept, truncated);
            };
            let mut chunk = [0u8; 8192];
            while let Ok(n) = stream.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let room = OUTPUT_LIMIT.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..n.min(room)]);
                truncated |= n > room;
            }
            (kept, truncated)
        }
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let work = async {
            let (out, err, status) = tokio::join!(capture(stdout), capture(stderr), child.wait());
            (out, err, status)
        };
        let ((stdout, out_cut), (stderr, err_cut), status) = tokio::time::timeout(timeout, work)
            .await
            .map_err(|_| RuntimeError::Failed {
                operation: operation.into(),
                message: format!("timed out after {} s", timeout.as_secs()),
            })?;
        let status = status.map_err(|e| RuntimeError::Unavailable(e.to_string()))?;
        Ok(ExecOutput {
            status: status.code(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            truncated: out_cut || err_cut,
        })
    }

    async fn run_checked(&self, operation: &str, args: &[&str]) -> Result<(), RuntimeError> {
        let out = self.run(operation, args, SNAPSHOT_TIMEOUT).await?;
        if out.status == Some(0) {
            Ok(())
        } else {
            Err(RuntimeError::Failed {
                operation: operation.into(),
                message: last_line(&out.stderr, &out.stdout),
            })
        }
    }

    async fn control(&self, operation: &str, args: &[&str]) -> Result<(), RuntimeError> {
        let out = self.run(operation, args, CONTROL_TIMEOUT).await?;
        if out.status == Some(0) {
            Ok(())
        } else {
            Err(RuntimeError::Failed {
                operation: operation.into(),
                message: last_line(&out.stderr, &out.stdout),
            })
        }
    }
}

fn last_line(stderr: &str, stdout: &str) -> String {
    let text = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let line = text.trim().lines().last().unwrap_or("unknown error").trim();
    line.chars().take(500).collect()
}

#[derive(Deserialize)]
struct Listed {
    name: String,
    status: String,
}

/// `msb metrics --format json`: running computers only.
fn parse_metrics(json: &str) -> Option<HashMap<String, Usage>> {
    #[derive(Deserialize)]
    struct Sample {
        name: String,
        state: String,
        cpus: Option<u32>,
        cpu_percent: f32,
        memory_bytes: u64,
        memory_limit_bytes: u64,
        upper_used_bytes: Option<u64>,
        upper_free_bytes: Option<u64>,
    }
    let samples: Vec<Sample> = serde_json::from_str(json.trim()).ok()?;
    Some(
        samples
            .into_iter()
            .filter(|sample| sample.state == "running")
            .map(|sample| {
                let usage = Usage {
                    cpu_percent: sample.cpu_percent,
                    cpus: sample.cpus,
                    memory_bytes: (sample.memory_bytes > 0).then_some(sample.memory_bytes),
                    memory_limit_bytes: sample.memory_limit_bytes,
                    disk: sample
                        .upper_used_bytes
                        .zip(sample.upper_free_bytes)
                        .map(|(used, free)| (used, used + free)),
                };
                (sample.name, usage)
            })
            .collect(),
    )
}

/// `msb df --format json`: the blocks each computer's directory holds.
fn parse_disks(json: &str) -> Option<HashMap<String, u64>> {
    #[derive(Deserialize)]
    struct Storage {
        sandboxes: Category,
    }
    #[derive(Deserialize)]
    struct Category {
        items: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        name: String,
        logical_bytes: Option<u64>,
        allocated_bytes: Option<u64>,
    }
    let storage: Storage = serde_json::from_str(json.trim()).ok()?;
    Some(
        storage
            .sandboxes
            .items
            .into_iter()
            .filter_map(|item| Some((item.name, item.allocated_bytes.or(item.logical_bytes)?)))
            .collect(),
    )
}

pub fn parse_state(status: &str) -> RuntimeState {
    match status {
        "Running" => RuntimeState::Running,
        "Paused" => RuntimeState::Paused,
        // msb 0.7.13 reports a VM that exited without a clean stop, such as
        // across a host reboot, as Crashed. Its disk is intact and `start`,
        // `modify` and `snapshot create` work on it as on a stopped one.
        "Stopped" | "Crashed" => RuntimeState::Stopped,
        _ => RuntimeState::Failed,
    }
}

fn mount_arg(mount: &Mount, operation: &str) -> Result<String, RuntimeError> {
    // A colon in the host path would shift the fields.
    let host = mount
        .host
        .to_str()
        .filter(|h| !h.contains(':'))
        .ok_or_else(|| RuntimeError::Failed {
            operation: operation.into(),
            message: format!(
                "{} cannot be mounted (not UTF-8, or a ':')",
                mount.host.display()
            ),
        })?;
    let (guest, uid) = (&mount.guest, mount.uid);
    Ok(format!("{host}:{guest}:uid={uid},gid={uid}"))
}

fn disk_arg(disk: &ReadOnlyDisk) -> Result<String, RuntimeError> {
    let host = disk
        .host
        .to_str()
        .filter(|h| !h.contains([':', ',']))
        .ok_or_else(|| RuntimeError::Failed {
            operation: "create".into(),
            message: format!(
                "{} cannot be attached (not UTF-8, or a ':' or ',')",
                disk.host.display()
            ),
        })?;
    let format = match disk.format {
        DiskFormat::Raw => "raw",
        DiskFormat::Qcow2 => "qcow2",
    };
    Ok(format!(
        "{host}:{}:format={format},fstype=ext4,ro",
        disk.guest
    ))
}

/// The head of a computer's disk chain in its `root-disk.json`: the last
/// layer, which a restored computer writes to as a qcow2 file over the
/// snapshot's raw layer.
fn head_disk(json: &str) -> Option<(PathBuf, DiskFormat)> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    if value["schema"] != "microsandbox.runtime-root-disk/1" {
        return None;
    }
    let head = value["layers"].as_array()?.last()?;
    let format = match head["format"].as_str()? {
        "raw" => DiskFormat::Raw,
        "qcow2" => DiskFormat::Qcow2,
        _ => return None,
    };
    Some((PathBuf::from(head["path"].as_str()?), format))
}

/// A computer's disk files, as its `root-disk.json` lists them.
#[derive(Debug, PartialEq, Eq)]
enum Chain {
    /// One raw file that only this computer uses.
    Own(PathBuf),
    /// A restored computer's: a raw base, a hard link to the imported
    /// backup's layer until converted, under a qcow2 file holding the
    /// computer's writes, both in one directory.
    Restored { base: PathBuf, head: PathBuf },
}

fn root_disk_json(home: &Path, name: &str) -> Option<PathBuf> {
    (!name.is_empty() && !name.contains(['/', '\\']) && !name.starts_with('.'))
        .then(|| home.join("sandboxes").join(name).join("root-disk.json"))
}

fn chain(home: &Path, name: &str) -> Option<Chain> {
    use std::os::unix::fs::MetadataExt;
    let json = std::fs::read_to_string(root_disk_json(home, name)?).ok()?;
    let value: serde_json::Value = serde_json::from_str(&json).ok()?;
    if value["schema"] != "microsandbox.runtime-root-disk/1" {
        return None;
    }
    let layers = value["layers"]
        .as_array()?
        .iter()
        .map(|layer| {
            let path = PathBuf::from(layer["path"].as_str()?);
            let meta = std::fs::metadata(&path).ok()?;
            // A layer msb verifies against a recorded root must keep its bytes.
            (path.is_absolute() && meta.is_file() && layer["integrity_root"].is_null())
                .then(|| (path, layer["format"].as_str(), meta.nlink()))
        })
        .collect::<Option<Vec<_>>>()?;
    match layers.as_slice() {
        [(disk, Some("raw"), 1)] => Some(Chain::Own(disk.clone())),
        [(base, Some("raw"), _), (head, Some("qcow2"), _)] if base.parent() == head.parent() => {
            Some(Chain::Restored {
                base: base.clone(),
                head: head.clone(),
            })
        }
        _ => None,
    }
}

/// Make the flattened `flat` the restored disk's base and drop its qcow2
/// `head` from its chain. Each step leaves a chain that reads as the same
/// disk: `flat` holds what the head over the old base read, so the head
/// reads the same over it.
fn adopt_flat(flat: &Path, base: &Path, head: &Path, root_disk: &Path) -> std::io::Result<()> {
    let dir = base.parent().unwrap_or(Path::new("/"));
    let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(root_disk)?)?;
    let layers = value["layers"]
        .as_array_mut()
        .filter(|layers| {
            let path = |layer: &serde_json::Value| layer["path"].as_str().map(PathBuf::from);
            layers.len() == 2
                && path(&layers[0]).as_deref() == Some(base)
                && path(&layers[1]).as_deref() == Some(head)
        })
        .ok_or_else(|| std::io::Error::other("root-disk.json changed"))?;
    layers.truncate(1);
    std::fs::rename(flat, base)?;
    let staged = root_disk.with_extension("json.flat");
    std::fs::write(&staged, serde_json::to_vec(&value)?)?;
    std::fs::File::open(&staged)?.sync_all()?;
    std::fs::rename(&staged, root_disk)?;
    std::fs::File::open(dir)?.sync_all()?;
    std::fs::remove_file(head)
}

/// The snapshot group that [`ComputerRuntime::restore_disk`] imports a
/// computer's backup into.
fn import_group(name: &str) -> String {
    format!("{name}-restored")
}

/// The files [`Msb::convert_restored`] writes in the computer `name`'s
/// directory, and once its disk is a raw file of its own, the restore's
/// qcow2 head it dropped. A file that is one of the disk's layers stays,
/// whatever path names it. None when the disk cannot be read, so nothing is
/// touched.
fn leftovers(home: &Path, name: &str) -> Option<Vec<PathBuf>> {
    use std::os::unix::fs::MetadataExt;
    let (layers, converted) = match chain(home, name)? {
        Chain::Own(disk) => (vec![disk], true),
        Chain::Restored { base, head } => (vec![base, head], false),
    };
    let id = |meta: std::fs::Metadata| (meta.dev(), meta.ino());
    let used = layers
        .iter()
        .map(|layer| std::fs::metadata(layer).map(id))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let dir = root_disk_json(home, name)?.parent()?.to_owned();
    Some(
        std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter(|entry| {
                let file = entry.file_name();
                let file = file.to_string_lossy();
                file == "upper.flat"
                    || file == "root-disk.json.flat"
                    || (converted && file.starts_with("upper-restore-") && file.ends_with(".qcow2"))
            })
            .filter(|entry| {
                entry
                    .metadata()
                    .is_ok_and(|meta| meta.is_file() && !used.contains(&id(meta)))
            })
            .map(|entry| entry.path())
            .collect(),
    )
}

/// Remove the computer `name`'s [`leftovers`], each with the host bytes it
/// held or why it stays.
fn remove_leftovers(home: &Path, name: &str) -> Vec<(PathBuf, Result<u64, RuntimeError>)> {
    leftovers(home, name)
        .unwrap_or_default()
        .into_iter()
        .map(|path| {
            let bytes = held_bytes(&path);
            let removed =
                std::fs::remove_file(&path)
                    .map(|()| bytes)
                    .map_err(|e| RuntimeError::Failed {
                        operation: "remove leftovers".into(),
                        message: format!("{}: {e}", path.display()),
                    });
            (path, removed)
        })
        .collect()
}

/// The computers whose imported backups nothing reads: each `{name}-restored`
/// group in `home`'s snapshots that holds a snapshot and whose computer is
/// not among `computers`, or whose disk is a raw file of its own. A disk
/// still restored, or one that cannot be read, keeps its import.
fn unused_imports(home: &Path, computers: &[String]) -> Vec<String> {
    let Ok(groups) = std::fs::read_dir(home.join("snapshots")) else {
        return Vec::new();
    };
    groups
        .flatten()
        .filter_map(|group| {
            let held = std::fs::read_dir(group.path())
                .ok()?
                .flatten()
                .any(|member| member.file_name().to_string_lossy().starts_with("snap_"));
            let group = group.file_name().into_string().ok()?;
            let name = group.strip_suffix("-restored")?;
            let unused = held
                && root_disk_json(home, name).is_some()
                && (!computers.iter().any(|computer| computer == name)
                    || matches!(chain(home, name), Some(Chain::Own(_))));
            unused.then(|| name.to_owned())
        })
        .collect()
}

/// The host bytes under `path` that no other link keeps.
fn held_bytes(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| held_bytes(&entry.path()))
            .sum()
    } else if meta.is_file() && meta.nlink() == 1 {
        meta.blocks() * 512
    } else {
        0
    }
}

fn ext4_data(disk: &Path) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(disk).ok()?;
    file.seek(SeekFrom::Start(1024)).ok()?;
    let mut superblock = [0u8; 1024];
    file.read_exact(&mut superblock).ok()?;
    super::disk::ext4_data_bytes(&superblock)
}

/// Kill the command if this process dies first, so a disk check never
/// outlives the operation lock that keeps its computer stopped. The signal
/// follows the thread that spawned it, a runtime worker that lives as long
/// as the API's runtime.
fn die_with_parent(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        let parent = rustix::process::getpid();
        // SAFETY: prctl, getppid and kill are async-signal-safe, so they may
        // run between fork and exec.
        unsafe {
            command.pre_exec(move || {
                rustix::process::set_parent_process_death_signal(Some(
                    rustix::process::Signal::KILL,
                ))?;
                if rustix::process::getppid() != Some(parent) {
                    rustix::process::kill_process(
                        rustix::process::getpid(),
                        rustix::process::Signal::KILL,
                    )?;
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

/// `e2fsck` from `PATH`, or from the `sbin` directories a service's `PATH`
/// may leave out.
fn e2fsck() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/sbin", "/sbin"].map(PathBuf::from))
        .map(|dir| dir.join("e2fsck"))
        .find(|candidate| candidate.is_file())
}

fn reclaim_failed(message: String) -> RuntimeError {
    RuntimeError::Failed {
        operation: "reclaim".into(),
        message,
    }
}

async fn e2fsck_discard(e2fsck: &Path, disk: &Path) -> Result<(), RuntimeError> {
    // A run that repairs anything, such as creating lost+found, skips its
    // discard; the next run finds the disk clean and discards.
    for _ in 0..2 {
        let out = run_e2fsck(e2fsck, &["-f", "-p", "-E", "discard"], disk)
            .await
            .map_err(reclaim_failed)?;
        match out.status.code() {
            Some(0) => return Ok(()),
            Some(1 | 2) => continue,
            _ => {
                return Err(reclaim_failed(last_line(
                    &String::from_utf8_lossy(&out.stderr),
                    &String::from_utf8_lossy(&out.stdout),
                )));
            }
        }
    }
    Err(reclaim_failed("e2fsck repaired the disk twice".into()))
}

/// Punch the disk's free blocks on a blocking thread. Dropping this future,
/// which releases the caller's operation lock, stops the thread before its
/// next punch. One punch already in its syscall still finishes, as a dropped
/// `e2fsck` gets a moment before its kill lands; both only happen when the
/// API shuts down.
async fn punch_free(disk: PathBuf) -> Result<(), RuntimeError> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let cancel = Arc::new(AtomicBool::new(false));
    let _cancel = std::mem::DropGuard::new(cancel.clone(), |cancel| {
        cancel.store(true, Ordering::Relaxed)
    });
    let punched = tokio::task::spawn_blocking(move || super::ext4::punch_free(&disk, &cancel))
        .await
        .map_err(|e| reclaim_failed(e.to_string()))?;
    match punched {
        Ok(_) => Ok(()),
        Err(super::ext4::Error::Refused(why)) => Err(RuntimeError::Unavailable(why)),
        Err(e @ (super::ext4::Error::Corrupt(_) | super::ext4::Error::Io(_))) => {
            Err(reclaim_failed(e.to_string()))
        }
    }
}

/// Run `e2fsck` with `args` on `disk`, killed with the API or after
/// [`RECLAIM_TIMEOUT`].
async fn run_e2fsck(
    e2fsck: &Path,
    args: &[&str],
    disk: &Path,
) -> Result<std::process::Output, String> {
    let mut command = Command::new(e2fsck);
    command
        .args(args)
        .arg(disk)
        .env("LC_ALL", "C")
        .kill_on_drop(true);
    die_with_parent(&mut command);
    tokio::time::timeout(RECLAIM_TIMEOUT, command.output())
        .await
        .map_err(|_| "e2fsck timed out".to_owned())?
        .map_err(|e| format!("e2fsck: {e}"))
}

fn inspected_mounts(json: &str) -> Option<Vec<Mount>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let mounts = value["config"]["mounts"].as_array()?;
    Some(
        mounts
            .iter()
            .filter(|m| m["type"] == "Bind")
            .filter_map(|m| {
                Some(Mount {
                    host: PathBuf::from(m["host"].as_str()?),
                    guest: m["guest"].as_str()?.to_owned(),
                    uid: m["options"]["override_uid"].as_u64().unwrap_or(0) as u32,
                })
            })
            .collect(),
    )
}

#[async_trait]
impl ComputerRuntime for Msb {
    async fn list(&self) -> Result<Vec<(String, RuntimeState)>, RuntimeError> {
        let out = self
            .run("list", &["list", "--format", "json"], CONTROL_TIMEOUT)
            .await?;
        if out.status != Some(0) {
            return Err(RuntimeError::Failed {
                operation: "list".into(),
                message: last_line(&out.stderr, &out.stdout),
            });
        }
        let listed: Vec<Listed> =
            serde_json::from_str(out.stdout.trim()).map_err(|e| RuntimeError::Failed {
                operation: "list".into(),
                message: format!("unreadable output: {e}"),
            })?;
        Ok(listed
            .into_iter()
            .map(|l| (l.name, parse_state(&l.status)))
            .collect())
    }

    async fn usage(&self) -> Result<HashMap<String, Usage>, RuntimeError> {
        let out = self
            .run("metrics", &["metrics", "--format", "json"], METRICS_TIMEOUT)
            .await?;
        if out.status != Some(0) {
            return Err(RuntimeError::Failed {
                operation: "metrics".into(),
                message: last_line(&out.stderr, &out.stdout),
            });
        }
        parse_metrics(&out.stdout).ok_or_else(|| RuntimeError::Failed {
            operation: "metrics".into(),
            message: "unreadable output".into(),
        })
    }

    async fn disks(&self) -> Result<HashMap<String, DiskBytes>, RuntimeError> {
        let out = self
            .run("df", &["df", "--format", "json"], CONTROL_TIMEOUT)
            .await?;
        let failed = |message: String| RuntimeError::Failed {
            operation: "df".into(),
            message,
        };
        if out.status != Some(0) {
            return Err(failed(last_line(&out.stderr, &out.stdout)));
        }
        let hosts = parse_disks(&out.stdout).ok_or_else(|| failed("unreadable output".into()))?;
        let home = self.home.clone();
        tokio::task::spawn_blocking(move || {
            hosts
                .into_iter()
                .map(|(name, host)| {
                    let files = match chain(&home, &name) {
                        Some(Chain::Own(disk)) => {
                            ext4_data(&disk).map_or(DiskFiles::Unknown, DiskFiles::Counted)
                        }
                        Some(Chain::Restored { .. }) => DiskFiles::Restored,
                        None => DiskFiles::Unknown,
                    };
                    (name, DiskBytes { host, files })
                })
                .collect()
        })
        .await
        .map_err(|e| failed(e.to_string()))
    }

    /// Punch the blocks ext4 has free out of the computer's disk file. On
    /// Linux with e2fsprogs, `e2fsck -E discard` does it after a full check
    /// passes. Elsewhere, such as on macOS, [`super::ext4`] reads the free
    /// blocks from a cleanly unmounted disk whose checksums verify. A
    /// restored disk is first merged into a raw file of its own
    /// ([`Msb::convert_restored`]).
    async fn reclaim_disk(&self, name: &str) -> Result<(), RuntimeError> {
        let e2fsck = e2fsck().filter(|_| cfg!(target_os = "linux"));
        let (home, owned) = (self.home.clone(), name.to_owned());
        let disk = match tokio::task::spawn_blocking(move || chain(&home, &owned))
            .await
            .ok()
            .flatten()
        {
            Some(Chain::Own(disk)) => disk,
            Some(Chain::Restored { base, head }) => {
                self.convert_restored(name, e2fsck.as_deref(), &base, &head)
                    .await?;
                base
            }
            None => {
                return Err(reclaim_failed(format!(
                    "{name}'s disk is not a raw file of its own"
                )));
            }
        };
        match e2fsck {
            Some(e2fsck) => e2fsck_discard(&e2fsck, &disk).await,
            None => punch_free(disk).await,
        }
    }

    async fn remove_leftovers(
        &self,
        name: &str,
    ) -> Result<Vec<(PathBuf, Result<u64, RuntimeError>)>, RuntimeError> {
        let (home, owned) = (self.home.clone(), name.to_owned());
        tokio::task::spawn_blocking(move || remove_leftovers(&home, &owned))
            .await
            .map_err(|e| RuntimeError::Failed {
                operation: "remove leftovers".into(),
                message: e.to_string(),
            })
    }

    async fn forget_unused_imports(
        &self,
    ) -> Result<Vec<(String, Result<u64, RuntimeError>)>, RuntimeError> {
        let computers: Vec<String> = self.list().await?.into_iter().map(|(n, _)| n).collect();
        let home = self.home.clone();
        let unused = tokio::task::spawn_blocking(move || {
            unused_imports(&home, &computers)
                .into_iter()
                .map(|name| {
                    let bytes = held_bytes(&home.join("snapshots").join(import_group(&name)));
                    (name, bytes)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| RuntimeError::Failed {
            operation: "snapshot remove".into(),
            message: e.to_string(),
        })?;
        let mut forgotten = Vec::new();
        for (name, bytes) in unused {
            let removed = self.forget_import(&name).await.map(|()| bytes);
            forgotten.push((name, removed));
        }
        Ok(forgotten)
    }

    async fn create(&self, spec: &Spec) -> Result<(), RuntimeError> {
        if !valid_image(&spec.image) {
            return Err(RuntimeError::Failed {
                operation: "create".into(),
                message: "the image reference is not valid".into(),
            });
        }
        let cpus = spec.cpus.to_string();
        let memory = format!("{}M", spec.memory_mib);
        let mut args: Vec<String> = [
            "create",
            "--name",
            &spec.name,
            "--cpus",
            &cpus,
            "--memory",
            &memory,
            "--quiet",
            "--net",
            &spec.network,
        ]
        .iter()
        .map(|a| (*a).to_owned())
        .collect();
        if spec.max_cpus > spec.cpus {
            args.push("--max-cpus".into());
            args.push(spec.max_cpus.to_string());
        }
        if spec.max_memory_mib > spec.memory_mib {
            args.push("--max-memory".into());
            args.push(format!("{}M", spec.max_memory_mib));
        }
        for (host, guest) in &spec.ports {
            args.push("--port".into());
            args.push(format!("127.0.0.1:{host}:{guest}"));
        }
        for (host, guest) in &spec.files {
            args.push("--copy-file".into());
            args.push(format!("{}:{guest}", host.display()));
        }
        for mount in &spec.mounts {
            args.push("--mount-dir".into());
            args.push(mount_arg(mount, "create")?);
        }
        if let Some(disk) = &spec.disk {
            args.push("--mount-disk".into());
            args.push(disk_arg(disk)?);
        }
        if let Some(bytes) = spec.disk_bytes {
            args.push("--root-disk".into());
            args.push(format!("{}M", bytes.div_ceil(1 << 20)));
        }
        args.push("--".into());
        args.push(spec.image.clone());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match self.control("create", &args).await {
            Err(RuntimeError::Failed { message, .. })
                if !spec.ports.is_empty() && {
                    let lower = message.to_lowercase();
                    lower.contains("address") || lower.contains("in use")
                } =>
            {
                Err(RuntimeError::PortInUse(message))
            }
            other => other,
        }
    }

    async fn start(&self, name: &str) -> Result<(), RuntimeError> {
        self.control("start", &["start", name]).await
    }

    async fn stop(&self, name: &str) -> Result<(), RuntimeError> {
        self.control("stop", &["stop", name]).await
    }

    async fn pause(&self, name: &str) -> Result<(), RuntimeError> {
        self.control("pause", &["pause", name]).await
    }

    async fn resume(&self, name: &str) -> Result<(), RuntimeError> {
        self.control("resume", &["resume", name]).await
    }

    async fn grow(&self, name: &str, cpus: u32, memory_mib: u32) -> Result<(), RuntimeError> {
        let cpus = cpus.to_string();
        let memory = format!("{memory_mib}M");
        self.control(
            "modify",
            &["modify", name, "--cpus", &cpus, "--memory", &memory],
        )
        .await
    }

    async fn configure(
        &self,
        name: &str,
        cpus: u32,
        memory_mib: u32,
        max_cpus: u32,
        max_memory_mib: u32,
    ) -> Result<(), RuntimeError> {
        let (cpus, max_cpus) = (cpus.to_string(), max_cpus.to_string());
        let memory = format!("{memory_mib}M");
        let max_memory = format!("{max_memory_mib}M");
        self.control(
            "modify",
            &[
                "modify",
                name,
                "--cpus",
                &cpus,
                "--memory",
                &memory,
                "--max-cpus",
                &max_cpus,
                "--max-memory",
                &max_memory,
            ],
        )
        .await
    }

    async fn export_disk(
        &self,
        name: &str,
        archive: &Path,
        with_image: bool,
    ) -> Result<(), RuntimeError> {
        let snapshot = format!("backup-{}", uuid::Uuid::new_v4().simple());
        let member = format!("{name}:{snapshot}");
        self.run_checked(
            "snapshot",
            &[
                "snapshot",
                "create",
                &snapshot,
                "--sandbox",
                name,
                "--integrity",
                "--quiet",
            ],
        )
        .await?;
        let archive_arg = archive.display().to_string();
        let exported = async {
            self.run_checked("snapshot verify", &["snapshot", "verify", &member])
                .await?;
            let mut args = vec!["snapshot", "export", &member];
            if with_image {
                args.push("--with-image");
            }
            args.extend(["--output", &archive_arg]);
            self.run_checked("snapshot export", &args).await
        }
        .await;
        let removed = self
            .run_checked(
                "snapshot remove",
                &["snapshot", "remove", "--quiet", &member],
            )
            .await;
        exported?;
        removed
    }

    async fn restore_disk(&self, archive: &Path, spec: &Spec) -> Result<(), RuntimeError> {
        let group = import_group(&spec.name);
        let archive_arg = archive.display().to_string();
        self.run_checked(
            "snapshot import",
            &["snapshot", "import", &archive_arg, "--group", &group],
        )
        .await?;
        let cpus = spec.cpus.to_string();
        let memory = format!("{}M", spec.memory_mib);
        let mut args: Vec<String> = [
            "snapshot", "restore", "--name", &spec.name, "--cpus", &cpus, "--memory", &memory,
        ]
        .iter()
        .map(|a| (*a).to_owned())
        .collect();
        for (host, guest) in &spec.ports {
            args.push("--port".into());
            args.push(format!("127.0.0.1:{host}:{guest}"));
        }
        args.extend(restore_network_args(&spec.network)?);
        // A computer created with a mount is restored only with a binding
        // for it (`msb` refuses otherwise).
        for mount in &spec.mounts {
            args.push("-v".into());
            args.push(mount_arg(mount, "snapshot restore")?);
        }
        args.push(group);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let restored = self.run_checked("snapshot restore", &args).await;
        // Restoring boots it; a restored computer stays stopped until use,
        // and a failed restore must not leave one running either.
        let stopped = match self.state(&spec.name).await? {
            None | Some(RuntimeState::Stopped) => Ok(()),
            Some(_) => self.control("stop", &["stop", &spec.name]).await,
        };
        restored?;
        stopped?;
        match self.state(&spec.name).await? {
            Some(RuntimeState::Stopped) => Ok(()),
            other => Err(RuntimeError::Failed {
                operation: "snapshot restore".into(),
                message: format!("the restored computer is {other:?}, not stopped"),
            }),
        }
    }

    async fn remove(&self, name: &str) -> Result<(), RuntimeError> {
        self.control("remove", &["remove", "--quiet", name]).await?;
        if let Err(err) = self.forget_import(name).await {
            tracing::warn!(computer = name, error = %err, "removing a restored computer's imported backup failed");
        }
        Ok(())
    }

    /// `msb` v0.7.13 names no disk path in `inspect`; each sandbox's
    /// `root-disk.json` records its disk chain.
    async fn root_disk(&self, name: &str) -> Result<(PathBuf, DiskFormat), RuntimeError> {
        let failed = |message: String| RuntimeError::Failed {
            operation: "root disk".into(),
            message,
        };
        if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
            return Err(failed(format!("{name} is not a computer name")));
        }
        let path = self
            .home
            .join("sandboxes")
            .join(name)
            .join("root-disk.json");
        let json = tokio::fs::read_to_string(&path)
            .await
            .map_err(|e| failed(format!("{}: {e}", path.display())))?;
        let (disk, format) =
            head_disk(&json).ok_or_else(|| failed(format!("{} is unreadable", path.display())))?;
        if !disk.is_absolute() || !disk.is_file() {
            return Err(failed(format!("{} is not a disk file", disk.display())));
        }
        Ok((disk, format))
    }

    async fn refresh_image(&self, image: &str) -> Result<(), RuntimeError> {
        if !valid_image(image) {
            return Err(RuntimeError::Failed {
                operation: "pull".into(),
                message: "the image reference is not valid".into(),
            });
        }
        self.run_checked(
            "pull",
            &["image", "pull", "--force", "--quiet", "--", image],
        )
        .await
    }

    async fn mounts(&self, name: &str) -> Result<Vec<Mount>, RuntimeError> {
        let out = self
            .run(
                "inspect",
                &["inspect", name, "--format", "json"],
                CONTROL_TIMEOUT,
            )
            .await?;
        if out.status != Some(0) {
            return Err(RuntimeError::Failed {
                operation: "inspect".into(),
                message: last_line(&out.stderr, &out.stdout),
            });
        }
        inspected_mounts(&out.stdout).ok_or_else(|| RuntimeError::Failed {
            operation: "inspect".into(),
            message: "unreadable output".into(),
        })
    }

    async fn copy_out(&self, name: &str, guest: &str, host: &Path) -> Result<(), RuntimeError> {
        let source = format!("{name}:{guest}");
        let host = host.display().to_string();
        self.control("copy", &["copy", "--quiet", &source, &host])
            .await
    }

    async fn exec(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        let guest_timeout = guest_timeout(timeout);
        let all = exec_args(&guest_timeout, name, program, args);
        self.run("exec", &all, timeout).await
    }

    async fn exec_input(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        input: &[u8],
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        let guest_timeout = guest_timeout(timeout);
        let all = exec_args(&guest_timeout, name, program, args);
        self.run_io("exec", &all, Stdin::Bytes(input), None, timeout)
            .await
    }

    async fn exec_to_file(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        stdout: &Path,
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        let file = std::fs::File::create(stdout).map_err(|e| RuntimeError::Failed {
            operation: "exec".into(),
            message: format!("{}: {e}", stdout.display()),
        })?;
        let guest_timeout = guest_timeout(timeout);
        let all = exec_args(&guest_timeout, name, program, args);
        self.run_io("exec", &all, Stdin::Null, Some(file), timeout)
            .await
    }

    async fn exec_from_file(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        stdin: &Path,
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        let file = std::fs::File::open(stdin).map_err(|e| RuntimeError::Failed {
            operation: "exec".into(),
            message: format!("{}: {e}", stdin.display()),
        })?;
        let guest_timeout = guest_timeout(timeout);
        let all = exec_args(&guest_timeout, name, program, args);
        self.run_io("exec", &all, Stdin::File(file), None, timeout)
            .await
    }
}

enum Stdin<'a> {
    Null,
    Bytes(&'a [u8]),
    File(std::fs::File),
}

/// `--timeout` kills the guest command itself.
fn guest_timeout(timeout: Duration) -> String {
    format!("{}s", timeout.as_secs().max(1))
}

/// `msb exec` arguments. `--stream` keeps the runtime from buffering the
/// whole output (it is bounded or written to a file here).
fn exec_args<'a>(
    guest_timeout: &'a str,
    name: &'a str,
    program: &'a str,
    args: &[&'a str],
) -> Vec<&'a str> {
    let mut all = vec![
        "exec",
        "--stream",
        "--timeout",
        guest_timeout,
        name,
        "--",
        program,
    ];
    all.extend_from_slice(args);
    all
}

#[cfg(test)]
mod mount_tests {
    use super::*;

    #[test]
    fn a_crashed_computer_reads_as_stopped() {
        assert_eq!(parse_state("Crashed"), RuntimeState::Stopped);
        assert_eq!(parse_state("Draining"), RuntimeState::Failed);
    }

    #[test]
    fn metrics_and_disks_are_read_from_msb_json() {
        let metrics = parse_metrics(
            r#"[
              {"name": "a", "state": "running", "cpus": 2, "cpu_percent": 57.5,
               "memory_bytes": 1073741824, "memory_limit_bytes": 4294967296,
               "upper_used_bytes": 10, "upper_free_bytes": 30, "uptime_secs": 3.5},
              {"name": "b", "state": "running", "cpu_percent": 0.0,
               "memory_bytes": 0, "memory_limit_bytes": 2147483648},
              {"name": "c", "state": "exited", "cpu_percent": 0.0,
               "memory_bytes": 5, "memory_limit_bytes": 5}
            ]"#,
        )
        .unwrap();
        assert_eq!(
            metrics.get("a"),
            Some(&Usage {
                cpu_percent: 57.5,
                cpus: Some(2),
                memory_bytes: Some(1 << 30),
                memory_limit_bytes: 4 << 30,
                disk: Some((10, 40)),
            })
        );
        assert_eq!(metrics["b"].memory_bytes, None, "not reported");
        assert!(!metrics.contains_key("c"), "only running computers");
        assert_eq!(parse_metrics("[]"), Some(HashMap::new()));
        assert_eq!(parse_metrics("No running sandboxes."), None);

        let disks = parse_disks(
            r#"{"images": {"items": []},
                "sandboxes": {"count": 2, "items": [
                  {"name": "a", "path": "/x/a", "logical_bytes": 34359738368,
                   "allocated_bytes": 1048576, "in_use": true, "reclaimable": false, "reasons": []},
                  {"name": "b", "path": "/x/b", "logical_bytes": 100, "allocated_bytes": null},
                  {"name": "c", "path": "/x/c", "logical_bytes": null, "allocated_bytes": null}
                ], "notes": []},
                "notes": []}"#,
        )
        .unwrap();
        assert_eq!(disks.get("a"), Some(&(1 << 20)), "allocated blocks");
        assert_eq!(disks["b"], 100, "file lengths when blocks are unknown");
        assert!(!disks.contains_key("c"), "unknown size");
    }

    #[test]
    fn bind_mounts_are_read_from_inspect() {
        let json = r#"{"config": {"mounts": [
            {"type": "Bind", "guest": "/root/work", "host": "/p/bots/b",
             "options": {"override_uid": 0, "override_gid": 0}},
            {"type": "Bind", "guest": "/home/elsebot/work", "host": "/q",
             "options": {"override_uid": 1000, "override_gid": 1000}},
            {"type": "Named", "guest": "/data", "name": "v"}]}}"#;
        assert_eq!(
            inspected_mounts(json).unwrap(),
            vec![
                Mount {
                    host: "/p/bots/b".into(),
                    guest: "/root/work".into(),
                    uid: 0
                },
                Mount {
                    host: "/q".into(),
                    guest: "/home/elsebot/work".into(),
                    uid: 1000
                },
            ]
        );
        assert_eq!(
            inspected_mounts(r#"{"config": {"mounts": []}}"#).unwrap(),
            vec![]
        );
        assert!(inspected_mounts("not json").is_none());
        let arg = mount_arg(
            &Mount {
                host: "/a:b".into(),
                guest: "/root/work".into(),
                uid: 0,
            },
            "create",
        );
        assert!(arg.is_err(), "a colon would shift the fields");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_references_cannot_become_options() {
        assert!(valid_image("python:3.12-slim"));
        assert!(valid_image("ghcr.io/else/desktop@sha256:abc123"));
        for bad in ["--help", "--replace", "", "a b", "x;rm"] {
            assert!(!valid_image(bad), "{bad}");
        }
    }

    /// A restored computer writes to a qcow2 file over the snapshot's raw
    /// layer, and that file is the one to read; a computer created here has
    /// only its raw layer. Recorded from `msb` v0.7.13.
    #[test]
    fn the_head_of_the_disk_chain_is_the_disk_to_read() {
        let restored = r#"{"schema":"microsandbox.runtime-root-disk/1","volume_id":"vol_a7","device_id":"vdb","layout":"managed-upper","published_generation":0,"layers":[{"layer_id":"layer_e0","path":"/m/sandboxes/bot/upper.ext4","format":"raw","integrity_root":null},{"layer_id":"layer_50","path":"/m/sandboxes/bot/upper-restore-36a5bef86b18b6f0.qcow2","format":"qcow2","integrity_root":null}]}"#;
        assert_eq!(
            head_disk(restored),
            Some((
                PathBuf::from("/m/sandboxes/bot/upper-restore-36a5bef86b18b6f0.qcow2"),
                DiskFormat::Qcow2
            ))
        );
        let created = r#"{"schema":"microsandbox.runtime-root-disk/1","layers":[{"path":"/m/sandboxes/a/upper.ext4","format":"raw"}]}"#;
        assert_eq!(
            head_disk(created),
            Some((PathBuf::from("/m/sandboxes/a/upper.ext4"), DiskFormat::Raw))
        );
        for unknown in [
            r#"{"schema":"microsandbox.upgrade-required/protected-state"}"#,
            r#"{"schema":"microsandbox.runtime-root-disk/1","layers":[]}"#,
            r#"{"schema":"microsandbox.runtime-root-disk/1","layers":[{"path":"/x","format":"vmdk"}]}"#,
        ] {
            assert_eq!(head_disk(unknown), None, "{unknown}");
        }
    }

    /// A disk that is one raw file of its own is reclaimed as is. A
    /// restored one, whose raw base is a hard link to the imported backup's
    /// layer under a qcow2 file of its writes, is converted first.
    #[test]
    fn a_disk_is_reclaimed_as_its_own_raw_file_or_converted_from_a_restore() {
        let home = tempfile::tempdir().unwrap();
        let chain_of = |name: &str, layers: &[(&str, &str)]| {
            let dir = home.path().join("sandboxes").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let layers: Vec<_> = layers
                .iter()
                .map(|(file, format)| {
                    let path = dir.join(file);
                    if !path.exists() {
                        std::fs::write(&path, b"").unwrap();
                    }
                    serde_json::json!({"path": path, "format": format})
                })
                .collect();
            std::fs::write(
                dir.join("root-disk.json"),
                serde_json::json!({"schema": "microsandbox.runtime-root-disk/1", "layers": layers})
                    .to_string(),
            )
            .unwrap();
            dir
        };
        let created = chain_of("created", &[("upper.ext4", "raw")]);
        assert_eq!(
            chain(home.path(), "created"),
            Some(Chain::Own(created.join("upper.ext4")))
        );
        let restored = chain_of(
            "restored",
            &[("upper.ext4", "raw"), ("upper-restore.qcow2", "qcow2")],
        );
        std::fs::hard_link(
            restored.join("upper.ext4"),
            home.path().join("backup-layer.raw"),
        )
        .unwrap();
        assert_eq!(
            chain(home.path(), "restored"),
            Some(Chain::Restored {
                base: restored.join("upper.ext4"),
                head: restored.join("upper-restore.qcow2"),
            })
        );
        let shared = chain_of("shared", &[("upper.ext4", "raw")]);
        std::fs::hard_link(shared.join("upper.ext4"), home.path().join("other.raw")).unwrap();
        assert_eq!(chain(home.path(), "shared"), None, "linked elsewhere");
        chain_of("qcow2", &[("upper.qcow2", "qcow2")]);
        assert_eq!(chain(home.path(), "qcow2"), None);
        assert_eq!(chain(home.path(), "../created"), None);
    }

    /// Switching a restored disk to its merged file leaves the raw layer
    /// alone in its chain, and the qcow2 file and the backup's link gone.
    #[test]
    fn a_merged_disk_replaces_the_restored_chain() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let (base, head, flat, root_disk) = (
            dir.path().join("upper.ext4"),
            dir.path().join("upper-restore-1.qcow2"),
            dir.path().join("upper.flat"),
            dir.path().join("root-disk.json"),
        );
        std::fs::write(&base, b"base").unwrap();
        std::fs::hard_link(&base, dir.path().join("backup-layer.raw")).unwrap();
        std::fs::write(&head, b"head").unwrap();
        std::fs::write(&flat, b"merged").unwrap();
        let layer = |path: &Path, format: &str| serde_json::json!({"layer_id": format, "path": path, "format": format, "integrity_root": null});
        let json = |layers: Vec<serde_json::Value>| serde_json::json!({"schema": "microsandbox.runtime-root-disk/1", "volume_id": "vol_a", "device_id": "vdb", "layers": layers});
        std::fs::write(
            &root_disk,
            json(vec![layer(&base, "raw"), layer(&head, "qcow2")]).to_string(),
        )
        .unwrap();

        adopt_flat(&flat, &base, &head, &root_disk).unwrap();

        assert_eq!(std::fs::read(&base).unwrap(), b"merged");
        assert_eq!(std::fs::metadata(&base).unwrap().nlink(), 1);
        assert!(!head.exists() && !flat.exists());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&root_disk).unwrap())
                .unwrap(),
            json(vec![layer(&base, "raw")])
        );
        assert_eq!(
            std::fs::read(dir.path().join("backup-layer.raw")).unwrap(),
            b"base"
        );

        std::fs::write(&flat, b"merged again").unwrap();
        assert!(
            adopt_flat(&flat, &base, &head, &root_disk).is_err(),
            "a chain that is no longer the restored one"
        );
        assert_eq!(std::fs::read(&base).unwrap(), b"merged", "left as it was");
    }

    /// A crash at each step of [`adopt_flat`] leaves files the chain no
    /// longer lists. Removing them takes exactly those and leaves the chain
    /// readable as it was.
    #[test]
    fn files_a_crashed_conversion_left_are_removed() {
        let home = tempfile::tempdir().unwrap();
        let layer = |path: &Path, format: &str| serde_json::json!({"path": path, "format": format, "integrity_root": null});
        let sandbox = |name: &str, layers: &[(&str, &str)], files: &[&str]| {
            let dir = home.path().join("sandboxes").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            for file in layers.iter().map(|(file, _)| file).chain(files) {
                std::fs::write(dir.join(file), file.as_bytes()).unwrap();
            }
            let layers: Vec<_> = layers
                .iter()
                .map(|(file, format)| layer(&dir.join(file), format))
                .collect();
            std::fs::write(
                dir.join("root-disk.json"),
                serde_json::json!({"schema": "microsandbox.runtime-root-disk/1", "layers": layers})
                    .to_string(),
            )
            .unwrap();
            dir
        };
        let removed = |name: &str| -> Vec<String> {
            let mut files: Vec<_> = remove_leftovers(home.path(), name)
                .into_iter()
                .map(|(path, removed)| {
                    removed.unwrap();
                    path.file_name().unwrap().to_string_lossy().into_owned()
                })
                .collect();
            files.sort();
            files
        };
        let restored = [("upper.ext4", "raw"), ("upper-restore-1.qcow2", "qcow2")];

        let mid_merge = sandbox("mid-merge", &restored, &["upper.flat", "config.json"]);
        assert_eq!(removed("mid-merge"), ["upper.flat"]);
        assert!(mid_merge.join("config.json").exists(), "an unknown file");

        let staged = sandbox("staged", &restored, &["root-disk.json.flat"]);
        assert_eq!(removed("staged"), ["root-disk.json.flat"]);
        assert_eq!(
            chain(home.path(), "staged"),
            Some(Chain::Restored {
                base: staged.join("upper.ext4"),
                head: staged.join("upper-restore-1.qcow2"),
            })
        );

        let swapped = sandbox(
            "swapped",
            &[("upper.ext4", "raw")],
            &["upper-restore-1.qcow2"],
        );
        assert_eq!(removed("swapped"), ["upper-restore-1.qcow2"]);
        assert_eq!(
            chain(home.path(), "swapped"),
            Some(Chain::Own(swapped.join("upper.ext4")))
        );
        assert_eq!(removed("swapped"), Vec::<String>::new(), "already removed");

        let aliased = sandbox("aliased", &[], &[]);
        std::os::unix::fs::symlink(home.path().join("sandboxes"), home.path().join("alias"))
            .unwrap();
        for (file, contents) in [("upper.ext4", "base"), ("upper-restore-1.qcow2", "head")] {
            std::fs::write(aliased.join(file), contents).unwrap();
        }
        let listed = home.path().join("alias/aliased");
        std::fs::write(
            aliased.join("root-disk.json"),
            serde_json::json!({"schema": "microsandbox.runtime-root-disk/1", "layers": [
                layer(&listed.join("upper.ext4"), "raw"),
                layer(&listed.join("upper-restore-1.qcow2"), "qcow2"),
            ]})
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            removed("aliased"),
            Vec::<String>::new(),
            "a head the chain lists under another spelling"
        );
        assert!(aliased.join("upper-restore-1.qcow2").exists());

        let unreadable = sandbox("unreadable", &[], &["upper.flat"]);
        std::fs::write(unreadable.join("root-disk.json"), "{").unwrap();
        assert_eq!(removed("unreadable"), Vec::<String>::new());
        assert!(unreadable.join("upper.flat").exists());
    }

    /// A restored computer's imported backup goes once nothing reads it:
    /// the computer is gone, or its disk became a raw file of its own.
    #[test]
    fn imports_no_computer_reads_are_unused() {
        let home = tempfile::tempdir().unwrap();
        let import = |group: &str| {
            let dir = home.path().join("snapshots").join(group).join("snap_1");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("upper.ext4"), b"backup").unwrap();
            dir.join("upper.ext4")
        };
        let sandbox = |name: &str, layers: Vec<(PathBuf, &str)>| {
            let dir = home.path().join("sandboxes").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let layers: Vec<_> = layers
                .into_iter()
                .map(|(path, format)| {
                    let path = dir.join(path);
                    if !path.exists() {
                        std::fs::write(&path, b"").unwrap();
                    }
                    serde_json::json!({"path": path, "format": format})
                })
                .collect();
            std::fs::write(
                dir.join("root-disk.json"),
                serde_json::json!({"schema": "microsandbox.runtime-root-disk/1", "layers": layers})
                    .to_string(),
            )
            .unwrap();
            dir
        };
        import("deleted-restored");
        let layer = import("restored-restored");
        let dir = home.path().join("sandboxes").join("restored");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::hard_link(&layer, dir.join("upper.ext4")).unwrap();
        sandbox(
            "restored",
            vec![
                ("upper.ext4".into(), "raw"),
                ("upper-restore-1.qcow2".into(), "qcow2"),
            ],
        );
        import("converted-restored");
        sandbox("converted", vec![("upper.ext4".into(), "raw")]);
        import("unreadable-restored");
        sandbox("unreadable", vec![("upper.qcow2".into(), "qcow2")]);
        import("backup-1");
        import("elsebot-a");
        std::fs::create_dir_all(home.path().join("snapshots/emptied-restored")).unwrap();
        let computers = ["restored", "converted", "unreadable", "elsebot-a"].map(String::from);

        let mut unused = unused_imports(home.path(), &computers);
        unused.sort();

        assert_eq!(unused, ["converted", "deleted"]);
    }

    #[test]
    fn a_disk_is_attached_read_only_by_its_format() {
        let disk = ReadOnlyDisk {
            host: "/m/sandboxes/bot/upper-restore-1.qcow2".into(),
            format: DiskFormat::Qcow2,
            guest: "/mnt/elsebot-disk".into(),
        };
        assert_eq!(
            disk_arg(&disk).unwrap(),
            "/m/sandboxes/bot/upper-restore-1.qcow2:/mnt/elsebot-disk:format=qcow2,fstype=ext4,ro"
        );
        let shifted = ReadOnlyDisk {
            host: "/m/a,b.ext4".into(),
            format: DiskFormat::Raw,
            ..disk
        };
        assert!(disk_arg(&shifted).is_err());
    }
}
