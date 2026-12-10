//! A host job's directory: the only thing the API and its supervisor
//! share. File names and formats are private to this module.
//!
//! The supervisor takes a job by locking a private file and hard-linking
//! it to `lock`, so `lock` never exists unlocked while its supervisor
//! lives, and the kernel releases the lock however the supervisor dies.
//! It writes `exit` (atomically) before it exits. The API reads the lock
//! before `exit`, so "no exit and an unlocked `lock`" can only mean the
//! supervisor is gone without a record. The API writes `cancel` before it
//! observes; the supervisor checks `cancel` after taking the lock, so a
//! job the API saw unclaimed after asking it to stop can never run.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

const SPEC: &str = "spec.json";
const LOCK: &str = "lock";
const CANCEL: &str = "cancel";
const EXIT: &str = "exit";
const OUT: &str = "out";
const OUT_OLD: &str = "out.1";
/// Bytes of output kept per file; the job keeps at most twice this.
const OUT_ROTATE: u64 = 8 * 1024 * 1024;

/// What the supervisor runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Spec {
    pub command: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Wall-clock deadline, seconds since the epoch.
    pub deadline_unix: u64,
}

/// How the supervisor ended the job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(super) enum Exit {
    /// The command ended by itself; a signal reads as 128 + its number.
    Exited { code: i32 },
    /// A cancel request stopped it, or reached it before it ran.
    Cancelled,
    /// Its deadline stopped it.
    Deadline,
    /// The command could not be started.
    Unstartable { error: String },
}

/// What the job's directory shows the API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Observed {
    /// The supervisor recorded the end.
    Exited(Exit),
    /// A supervisor holds the job.
    Supervised,
    /// No supervisor ever took the job.
    Unclaimed,
    /// A supervisor took it and is gone without a record.
    Abandoned,
}

pub(super) struct JobDir(PathBuf);

/// The supervisor's hold on its job, released when it exits.
pub(super) struct Claim {
    _file: File,
}

impl JobDir {
    pub fn of(root: &Path, id: Uuid) -> Self {
        Self(root.join(id.to_string()))
    }

    pub fn at(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Create the directory (private to the owner) with the spec.
    pub fn create(&self, spec: &Spec) -> io::Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)?;
        let bytes = serde_json::to_vec(spec).map_err(io::Error::other)?;
        crate::private_file::replace(&self.0.join(SPEC), &bytes)
    }

    /// An error means nothing was learned, such as when the API is out of
    /// file descriptors; it never reads as a lost supervisor.
    pub fn observe(&self) -> io::Result<Observed> {
        let held = match File::open(self.0.join(LOCK)) {
            Ok(file) => match file.try_lock() {
                Ok(()) => Some(false),
                Err(fs::TryLockError::WouldBlock) => Some(true),
                Err(fs::TryLockError::Error(err)) => return Err(err),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        Ok(match (self.exited()?, held) {
            (Some(exit), _) => Observed::Exited(exit),
            (None, Some(true)) => Observed::Supervised,
            (None, Some(false)) => Observed::Abandoned,
            (None, None) => Observed::Unclaimed,
        })
    }

    /// Ask the supervisor to stop the job. Repeating it changes nothing.
    pub fn request_stop(&self) -> io::Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)?;
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(self.0.join(CANCEL))
            .map(drop)
    }

    /// The last `max` bytes of the job's output, as text.
    pub fn tail(&self, max: usize) -> String {
        let mut bytes = read_tail(&self.0.join(OUT), max);
        if bytes.len() < max {
            let mut older = read_tail(&self.0.join(OUT_OLD), max - bytes.len());
            older.append(&mut bytes);
            bytes = older;
        }
        // Each invalid byte decodes to a three-byte replacement character.
        let text = String::from_utf8_lossy(&bytes);
        let mut start = text.len().saturating_sub(max);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text[start..].to_owned()
    }

    pub fn remove(&self) -> io::Result<()> {
        match fs::remove_dir_all(&self.0) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// Take the job: `None` when a supervisor already did.
    pub fn claim(&self) -> io::Result<Option<Claim>> {
        let private = self.0.join(format!("lock.{}", std::process::id()));
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&private)?;
        file.lock()?;
        let linked = fs::hard_link(&private, self.0.join(LOCK));
        let _ = fs::remove_file(&private);
        match linked {
            Ok(()) => Ok(Some(Claim { _file: file })),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub fn spec(&self) -> io::Result<Spec> {
        let bytes = fs::read(self.0.join(SPEC))?;
        serde_json::from_slice(&bytes).map_err(io::Error::other)
    }

    pub fn stop_requested(&self) -> bool {
        self.0.join(CANCEL).exists()
    }

    fn exited(&self) -> io::Result<Option<Exit>> {
        match fs::read(self.0.join(EXIT)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Record the end: a reader sees no record or the whole record.
    pub fn record(&self, exit: &Exit) -> io::Result<()> {
        let bytes = serde_json::to_vec(exit).map_err(io::Error::other)?;
        crate::private_file::replace(&self.0.join(EXIT), &bytes)
    }

    /// Copy `from` into the job's output until it closes, keeping the
    /// newest [`OUT_ROTATE`] bytes and the file before them.
    pub fn copy_output(&self, mut from: impl io::Read) -> io::Result<()> {
        let open = || {
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(self.0.join(OUT))
        };
        let mut out = open()?;
        let mut written = out.metadata()?.len();
        let mut buf = vec![0; 64 * 1024];
        loop {
            let read = match from.read(&mut buf) {
                Ok(0) => return Ok(()),
                Ok(read) => read,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            };
            if written >= OUT_ROTATE {
                fs::rename(self.0.join(OUT), self.0.join(OUT_OLD))?;
                out = open()?;
                written = 0;
            }
            out.write_all(&buf[..read])?;
            written += read as u64;
        }
    }
}

fn read_tail(path: &Path, max: usize) -> Vec<u8> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let length = file.metadata().map_or(0, |m| m.len());
    if file
        .seek(io::SeekFrom::Start(length.saturating_sub(max as u64)))
        .is_err()
    {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    let _ = file.take(max as u64).read_to_end(&mut bytes);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec {
            command: "true".into(),
            cwd: "/".into(),
            env: vec![],
            deadline_unix: 0,
        }
    }

    #[test]
    fn a_job_reads_unclaimed_then_supervised_then_abandoned_without_a_record() {
        let root = tempfile::tempdir().unwrap();
        let dir = JobDir::of(root.path(), Uuid::new_v4());
        assert_eq!(dir.observe().unwrap(), Observed::Unclaimed);
        dir.create(&spec()).unwrap();
        assert_eq!(dir.observe().unwrap(), Observed::Unclaimed);
        let claim = dir.claim().unwrap().expect("the first supervisor takes it");
        assert!(dir.claim().unwrap().is_none(), "a second one does not");
        assert_eq!(dir.observe().unwrap(), Observed::Supervised);
        drop(claim);
        assert_eq!(dir.observe().unwrap(), Observed::Abandoned);
        dir.record(&Exit::Exited { code: 3 }).unwrap();
        assert_eq!(
            dir.observe().unwrap(),
            Observed::Exited(Exit::Exited { code: 3 })
        );
    }

    #[test]
    fn output_rotates_and_the_tail_spans_both_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = JobDir::of(root.path(), Uuid::new_v4());
        dir.create(&spec()).unwrap();
        let mut input = vec![b'a'; OUT_ROTATE as usize];
        input.extend_from_slice(b"bc");
        dir.copy_output(&input[..]).unwrap();
        assert_eq!(fs::metadata(dir.path().join(OUT)).unwrap().len(), 2);
        assert_eq!(dir.tail(4), "aabc");
    }
}
