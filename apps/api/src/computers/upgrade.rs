//! Explicit image upgrades of existing computers.
//!
//! A computer keeps the image it was created with: ordinary startup and use
//! never replace a disk or reset a profile, so a new image reaches only new
//! bots until the owner upgrades an existing computer here. An upgrade runs
//! under the bot's operation lock while nothing holds the computer and no
//! guest job is active. A running desktop first closes Chromium with SIGINT
//! ([`CLOSE_BROWSER`]); the computer then stops through the normal stop (a
//! desktop checkpoints Chromium), and the upgrade boots the stopped disk
//! without its desktop services to archive the user's data
//! (`/home/elsebot`, including projects,
//! package environments, caches, and the browser profile, and the job
//! records in `/var/lib/elsebot`) with numeric owners. The archive streams
//! to the host over the command's output and back into the new computer's
//! tar over its input, so neither guest disk holds a copy; the host checks
//! it against the old computer's SHA-256, and the new computer checks it
//! again as it unpacks it as the same user ID and is stopped. Only then
//! does the bot switch to the new computer, inside an immediate
//! transaction. The old computer is kept, stopped, so
//! [`ComputerManager::rollback_upgrade`] can switch back; it is never
//! removed here. A failure before the switch removes only the replacement
//! this upgrade created and leaves the bot on its old computer.
//!
//! Bots have root in their computer, so the archive also carries
//! `/usr/local` and `/opt`, where the new image's own files win, and the
//! old computer reports the APT packages marked manual beyond the image's
//! own list (`manual` in `/etc/elsebot/image.json`; an image without it
//! reports none). The new computer installs them again by name, so it gets
//! the versions its archive has, and reports each one it could not install
//! instead of failing. Other system changes, such as edits in `/etc`, stay
//! behind.
//!
//! A computer whose programs cannot run here, such as one a backup carried
//! from a host of another CPU architecture, moves with
//! [`ComputerManager::upgrade_from_disk`] instead: the old computer is never
//! booted. A reader computer of the bot's own image, resolved for this host,
//! attaches the old disk read-only and lays the old computer's changes over
//! its own root, so it archives the same files the old computer would have.
//! The replacement then uses the same image, built for this host.
//!
//! The owner starts one from the desktop ([`ComputerManager::start_upgrade`]),
//! queues every outdated computer with Upgrade all ([`super::upgrade_queue`]),
//! or runs one offline with `else-api upgrade-computer`. One started from the
//! desktop holds a maintenance admission until it ends, so a backup or an
//! update waits for it; it ends the owner's desktop sessions first, and
//! while it runs, new leases and viewers are refused. A started upgrade's
//! computers count against the budget though the bot's row says stopped.
//! Maintenance removes the replacement of an upgrade that a restart
//! interrupted or whose cleanup failed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use uuid::Uuid;

use super::disk;
use super::runtime::{ExecOutput, ReadOnlyDisk, valid_image};
use super::snapshot::Shutdown;
use super::state::{self, UpgradeEnd};
use super::upgrade_queue::Ended;
use super::{
    Busy, ComputerError, ComputerManager, DESKTOP_GUEST_PORT, Observed, RuntimeState, Spec,
};

const COPY_TIMEOUT: Duration = Duration::from_secs(1800);

/// Reports the old computer's `elsebot` user ID, then the APT packages
/// marked manual beyond the image's own list. It writes nothing to the
/// guest's disk, which may be full: the lists meet through pipes.
/// It reads the computer under its first argument (`/` by default), and
/// the image description of the computer it runs in. APT reads that root as
/// its own architecture, so packages come back unqualified even when it was
/// built for another one.
const INSPECT: &str = r#"set -e
PATH=/usr/sbin:/usr/bin:/sbin:/bin
cd "${1:-/}"
[ -e home/elsebot ] || [ -e var/lib/elsebot ] || { echo "no user data to copy" >&2; exit 3; }
if [ "$PWD" = / ]; then
    id -u elsebot 2>/dev/null || echo none
else
    awk -F: '$1 == "elsebot" { print $3; found = 1 } END { if (!found) print "none" }' etc/passwd
fi
if command -v jq >/dev/null && jq -e '.manual' /etc/elsebot/image.json >/dev/null 2>&1; then
    arch=$(dpkg-query --admindir="$PWD/var/lib/dpkg" -W -f='${Architecture}' dpkg 2>/dev/null || true)
    apt-mark -o Dir="$PWD" ${arch:+-o APT::Architecture="$arch"} showmanual | sort -u | comm -23 - <(jq -r '.manual[]' /etc/elsebot/image.json | sort -u)
fi"#;

/// Writes the archive to standard output and its SHA-256 as the last line
/// of standard error. The archive never touches the guest's disk, which
/// may not have room for a second copy of the data. It archives the files
/// under its first argument (`/` by default).
const PACK: &str = r#"set -euo pipefail
PATH=/usr/sbin:/usr/bin:/sbin:/bin
cd "${1:-/}"
paths=()
for p in home/elsebot var/lib/elsebot usr/local opt; do [ -e "$p" ] && paths+=("$p"); done
exec 3>&1
tar --numeric-owner --sparse --one-file-system -cpf - "${paths[@]}" | tee /dev/fd/3 | sha256sum | cut -d' ' -f1 >&2"#;

/// Where a reader computer attaches the old computer's disk.
const OLD_DISK: &str = "/mnt/elsebot-disk";
/// Where a reader computer presents the old computer's files.
const OLD_ROOT: &str = "/mnt/elsebot-old";

/// Present the old computer's files at [`OLD_ROOT`]: the upper layer of its
/// disk over the reader's own root, the same image built for this host. The
/// guest's overlayfs keeps whole copies of changed files in the upper layer
/// (no metacopy or redirects), so the layer's whiteouts and opaque
/// directories are all this overlay needs to show the old computer's view.
const MOUNT_OLD: &str = r#"set -e
PATH=/usr/sbin:/usr/bin:/sbin:/bin
[ -d /mnt/elsebot-disk/upper ] || { echo "the old disk has no overlay upper layer" >&2; exit 3; }
mkdir -p /mnt/elsebot-old
mount -t overlay overlay -o ro,lowerdir=/mnt/elsebot-disk/upper:/ /mnt/elsebot-old"#;

/// Close a running Chromium gracefully before the normal stop. SIGINT makes
/// it commit its cookie store; images before `else-guest:3` stop it with
/// SIGTERM, which drops cookies set in the last 30 seconds. Supervisor may
/// restart Chromium on the closed profile; the checkpoint that follows stops
/// that instance, and the cookies already on disk stay. It fails if Chromium
/// is still running 10 seconds after the signal.
const CLOSE_BROWSER: &str = r#"set -e
PATH=/usr/sbin:/usr/bin:/sbin:/bin
[ -S /run/elsebot/supervisor.sock ] || exit 0
pid=$(supervisorctl -c /etc/elsebot/supervisord.conf pid chromium 2>/dev/null || true)
case "$pid" in ''|0|*[!0-9]*) exit 0 ;; esac
kill -INT "$pid" 2>/dev/null || exit 0
i=0
while kill -0 "$pid" 2>/dev/null; do
    i=$((i + 1))
    [ "$i" -le 100 ] || { echo "Chromium did not exit within 10 seconds of SIGINT" >&2; exit 1; }
    sleep 0.1
done"#;

/// Unpacks the archive from standard input in one pass, after checking
/// that the disk has the room its second argument says the files need
/// ([`disk::unpack_need`]). The bot's data replaces the image's, while in
/// `/usr/local` and `/opt` the image's own files win. It checks the SHA-256 of what it read after unpacking, so a
/// damaged copy fails the upgrade and the replacement is discarded.
/// `--absolute-names` keeps tar from deferring absolute or `..` symlinks
/// (Bun's cache is full of them). A deferred symlink makes tar recheck its
/// parent directory's inode number at the end, and the guest's overlayfs
/// renumbers a directory once it is evicted from cache, so tar fails with
/// "Directory renamed" and leaves those directories owned by root. The archive
/// comes from the bot's own computer, and the bot already has root here.
/// The system half's tar reads the FIFO as its standard input: GNU tar then
/// reads whole records and drains its input before it exits. Given the FIFO
/// by name, it stops at the end-of-archive blocks, and when the zero padding
/// after them arrives in a later frame, `tee` dies of SIGPIPE.
/// A step can end the script without printing anything, such as a pipeline
/// member killed by SIGPIPE, so the `ERR` trap names the step.
const UNPACK: &str = r#"set -euo pipefail
trap 'echo "stopped at line $LINENO with status $?: $BASH_COMMAND" >&2' ERR
PATH=/usr/sbin:/usr/bin:/sbin:/bin
cd /
[ "$(id -u elsebot 2>/dev/null || echo none)" = "$3" ] || { echo "the new image's elsebot user ID is not $3" >&2; exit 4; }
need=$(( $2 / 1024 ))
free=$(df -Pk / | awk 'NR == 2 {print $4}')
[ "$free" -ge "$need" ] || { echo "the new computer's disk is too small for the bot's files (${need} KiB needed, ${free} KiB free)" >&2; exit 5; }
fifo=$(mktemp -d)
trap 'rm -rf "$fifo"' EXIT
mkfifo "$fifo/system"
tar --numeric-owner --absolute-names --skip-old-files -xpf - --anchored --exclude=home/elsebot --exclude=var/lib/elsebot < "$fifo/system" &
system=$!
got=$( { tee "$fifo/system" /dev/fd/3 | tar --numeric-owner --absolute-names -xpf - --anchored --exclude=usr/local --exclude=opt >&2; } 3>&1 | sha256sum | cut -d' ' -f1 )
wait "$system"
[ "$got" = "$1" ] || { echo "the archive arrived damaged" >&2; exit 6; }
rm -rf "$fifo"
trap - EXIT
shift 3
present=""
missing=""
for p; do
    if [ "$(dpkg-query -W -f='${db:Status-Status}' "$p" 2>/dev/null)" = installed ]; then
        present="$present $p"
    else
        missing="$missing $p"
    fi
done
[ -z "$present" ] || apt-mark manual $present >/dev/null 2>&1 || true
if [ -n "$missing" ]; then
    mkdir -p /var/log/elsebot
    log=/var/log/elsebot/upgrade-packages.log
    export DEBIAN_FRONTEND=noninteractive
    if ! { apt-get update && apt-get install -y $missing; } >>"$log" 2>&1 </dev/null; then
        for p in $missing; do
            apt-get install -y "$p" >>"$log" 2>&1 </dev/null || echo "unrestored $p"
        done
    fi
fi
sync
cat /etc/elsebot/image.json 2>/dev/null || echo '{}'"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeReport {
    pub id: Uuid,
    pub from_runtime_name: String,
    pub from_image: String,
    pub to_runtime_name: String,
    pub to_image: String,
    pub data_bytes: u64,
    pub data_sha256: String,
    /// The new image's `/etc/elsebot/image.json`, when it has one.
    pub image_description: String,
    /// APT packages the bot installed that the new computer could not
    /// install again.
    pub unrestored_packages: Vec<String>,
}

struct Copied {
    bytes: u64,
    sha256: String,
    description: String,
    unrestored: Vec<String>,
}

/// What an upgrade moves the computer to, and so where it reads the old
/// computer's data.
#[derive(Debug, Clone, Copy)]
enum Target<'a> {
    /// Another image: the old computer boots and archives its own data.
    Image(&'a str),
    /// The given image, or the computer's own, resolved again for this
    /// host: a reader computer of that image archives the old disk without
    /// running it.
    ImageFromDisk(Option<&'a str>),
}

impl Target<'_> {
    /// The stored `computer_upgrades.source`.
    fn source(self) -> &'static str {
        match self {
            Target::Image(_) => "guest",
            Target::ImageFromDisk(_) => "disk",
        }
    }
}

/// The computer an upgrade creates.
#[derive(Debug, Clone, Copy)]
struct Replacement<'a> {
    name: &'a str,
    image: &'a str,
    network: &'a str,
}

/// The old computer's data, archived on the host.
struct Archived {
    bytes: u64,
    sha256: String,
    /// The files and directories in it.
    entries: u64,
    /// The `elsebot` user ID that owns it.
    uid: String,
    /// APT packages the bot installed beyond the image's own.
    packages: Vec<String>,
}

/// The reader computer that archives a replacement's data from the old
/// disk. Derived from the replacement's name, so cleaning up an
/// interrupted upgrade finds it.
fn reader_name(to_runtime_name: &str) -> String {
    format!("{to_runtime_name}-reader")
}

/// A Debian package name as `apt-mark showmanual` prints it, optionally
/// with an `:arch` qualifier. The first character keeps `apt-get` from
/// reading it as an option.
fn package_name(name: &str) -> bool {
    name.len() >= 2
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+-.:".contains(c))
}

type UpgradeRow = (
    Uuid,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
);

fn refused(message: impl Into<String>) -> ComputerError {
    ComputerError::Refused(message.into())
}

/// A guest script that did not exit 0, with its exit status and the end of
/// its stderr, or of its stdout when stderr is empty. The replacement
/// computer is removed after a failure, so this is the evidence that stays.
fn failed(step: &str, out: &ExecOutput) -> ComputerError {
    let status = match out.status {
        Some(code) => format!("exit status {code}"),
        None => "no exit status".to_owned(),
    };
    let output = match out.stderr.trim() {
        "" => out.stdout.trim(),
        stderr => stderr,
    };
    let start = output.ceil_char_boundary(output.len().saturating_sub(500));
    match &output[start..] {
        "" => refused(format!("{step} failed ({status})")),
        tail => refused(format!("{step} failed ({status}): {tail}")),
    }
}

/// The archive's size, SHA-256, and entry count, read in one pass.
fn read_archive(path: &Path) -> std::io::Result<(u64, String, u64)> {
    use sha2::{Digest, Sha256};
    struct Hashing<R> {
        inner: R,
        hasher: Sha256,
        size: u64,
    }
    impl<R: std::io::Read> std::io::Read for Hashing<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.hasher.update(&buf[..n]);
            self.size += n as u64;
            Ok(n)
        }
    }
    let mut reader = Hashing {
        inner: std::io::BufReader::with_capacity(1 << 16, std::fs::File::open(path)?),
        hasher: Sha256::new(),
        size: 0,
    };
    let mut entries = 0u64;
    for entry in tar::Archive::new(&mut reader).entries()? {
        entry?;
        entries += 1;
    }
    std::io::copy(&mut reader, &mut std::io::sink())?;
    Ok((reader.size, hex::encode(reader.hasher.finalize()), entries))
}

impl ComputerManager {
    /// Refused before anything starts, so the owner sees why at once and
    /// no desktop session is ended for an upgrade that cannot run.
    pub(super) async fn can_start_upgrade(&self) -> Result<(), ComputerError> {
        if !self.inspected.load(super::Ordering::SeqCst) {
            return Err(ComputerError::Busy(Busy::NotInspected));
        }
        if self.upgrade_stop.is_cancelled() {
            return Err(ComputerError::Busy(Busy::Stopping));
        }
        if let Some(reason) = self.host_disk().await.and_then(|host| host.refusal()) {
            return Err(refused(reason));
        }
        Ok(())
    }

    /// Start moving a bot's computer to the configured image in the
    /// background; [`Self::upgrade_status`] reports its progress. Refused
    /// when the computer already uses that image or an upgrade is running.
    pub async fn start_upgrade(
        self: &Arc<Self>,
        bot_id: Uuid,
        admission: crate::maintenance::Admission,
    ) -> Result<(), ComputerError> {
        self.can_start_upgrade().await?;
        let current: Option<String> =
            sqlx::query_scalar("SELECT image FROM bot_computers WHERE bot_id = ?1")
                .bind(bot_id)
                .fetch_optional(&self.pool)
                .await?;
        let image = self.config.image.clone();
        match current {
            None => return Err(refused("the bot has no computer yet")),
            Some(current) if current == image => {
                return Err(refused("the computer already uses the latest image"));
            }
            Some(_) => {}
        }
        let claimed = self
            .upgrades
            .call(move |upgrades| upgrades.claim(bot_id))
            .await;
        if !claimed {
            return Err(refused("an upgrade is already running"));
        }
        let this = self.clone();
        self.upgrade_tasks.spawn(async move {
            let _admission = admission;
            let upgrade = async {
                this.end_desktop_sessions(bot_id).await?;
                this.upgrade_image(bot_id, &image, None).await
            };
            let upgraded = tokio::select! {
                upgraded = upgrade => upgraded,
                () = this.upgrade_stop.cancelled() => Err(refused("the API stopped during the upgrade")),
            };
            let ended = match upgraded {
                Ok(_) => Ended::Upgraded,
                Err(ComputerError::Busy(Busy::InUse)) => Ended::Failed(
                    "The bot is using its computer. Try again once it is idle.".to_owned(),
                ),
                Err(err) => {
                    tracing::warn!(bot = %bot_id, error = %err, "computer upgrade failed");
                    Ended::Failed(err.to_string())
                }
            };
            this.upgrades
                .call(move |upgrades| upgrades.end(bot_id, ended))
                .await;
        });
        Ok(())
    }

    /// Interrupt running upgrades and wait until they have ended; shutdown
    /// calls it before releasing the API's singleton lock. An interrupted
    /// upgrade has not switched the bot (the switch is one transaction), and
    /// maintenance removes its replacement.
    pub async fn stop_upgrades(&self) {
        self.upgrade_stop.cancel();
        self.upgrade_tasks.close();
        self.upgrade_tasks.wait().await;
    }

    /// Remove the replacements of upgrades a restart interrupted, or whose
    /// removal failed when they did, so their rows stop reserving budget.
    /// Holding the bot's operation lock means no upgrade of it is running.
    pub(super) async fn clear_stranded_upgrades(&self) -> Result<(), ComputerError> {
        let bots: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT bot_id FROM computer_upgrades WHERE state = 'started'",
        )
        .fetch_all(&self.pool)
        .await?;
        for bot_id in bots {
            let Some(_op) = self.try_op(bot_id).await else {
                continue;
            };
            if let Err(err) = self.clear_interrupted_upgrades(bot_id).await {
                tracing::warn!(bot = %bot_id, error = %err, "removing a failed upgrade's replacement failed");
            }
        }
        Ok(())
    }

    /// End the owner's desktop sessions so the upgrade can stop the
    /// computer. A viewer that passed the upgrade check just before still
    /// holds its lease and makes the upgrade fail as in use.
    async fn end_desktop_sessions(&self, bot_id: Uuid) -> Result<(), ComputerError> {
        sqlx::query(
            "UPDATE computer_leases SET released_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), end_reason = 'upgrade'
             WHERE bot_id = ?1 AND released_at IS NULL AND holder LIKE 'desktop%'",
        )
        .bind(bot_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn active_jobs(&self, bot_id: Uuid) -> Result<i64, ComputerError> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM guest_jobs
             WHERE bot_id = ?1 AND status IN ('starting', 'running', 'cancelling')",
        )
        .bind(bot_id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// For the offline upgrade command (the caller holds the API's
    /// singleton lock, so no turn, desktop, or tool call can be live): end
    /// this bot's leases other than background jobs', and ask the guest
    /// about each running job so a job that finished while the API was
    /// down no longer blocks the upgrade, and retry each pending cancel. A
    /// job still running keeps its lease, and the upgrade is refused.
    pub async fn settle_offline(&self, bot_id: Uuid) -> Result<(), ComputerError> {
        sqlx::query(
            "UPDATE computer_leases SET released_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), end_reason = 'expired'
             WHERE bot_id = ?1 AND released_at IS NULL AND holder NOT LIKE 'job:%'",
        )
        .bind(bot_id)
        .execute(&self.pool)
        .await?;
        let running: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM guest_jobs WHERE bot_id = ?1 AND status = 'running'",
        )
        .bind(bot_id)
        .fetch_all(&self.pool)
        .await?;
        for job in running {
            self.job(bot_id, job).await?;
        }
        self.confirm_cancels(bot_id).await
    }

    async fn clear_interrupted_upgrades(&self, bot_id: Uuid) -> Result<(), ComputerError> {
        let started: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id, to_runtime_name FROM computer_upgrades
             WHERE bot_id = ?1 AND state = 'started'",
        )
        .bind(bot_id)
        .fetch_all(&self.pool)
        .await?;
        for (id, name) in started {
            self.discard_upgrade_computers(&name).await?;
            self.end_upgrade(id, UpgradeEnd::Fail("interrupted"))
                .await?;
        }
        Ok(())
    }

    /// Record how upgrade `id` ended. The caller holds the bot's operation
    /// lock, so an upgrade no longer in the source state changed under it.
    async fn end_upgrade(&self, id: Uuid, end: UpgradeEnd<'_>) -> Result<(), ComputerError> {
        let mut conn = self.pool.acquire().await?;
        if end.apply(&mut conn, id).await? {
            Ok(())
        } else {
            Err(ComputerError::Busy(Busy::Changed("upgrade")))
        }
    }

    /// Remove an upgrade's replacement and its reader, if either exists.
    async fn discard_upgrade_computers(&self, to_runtime_name: &str) -> Result<(), ComputerError> {
        self.discard_replacement(&reader_name(to_runtime_name))
            .await?;
        self.discard_replacement(to_runtime_name).await
    }

    async fn discard_replacement(&self, name: &str) -> Result<(), ComputerError> {
        match self.runtime.state(name).await? {
            None => return Ok(()),
            Some(RuntimeState::Stopped) => {}
            Some(_) => self.runtime.stop(name).await?,
        }
        self.runtime.remove(name).await?;
        Ok(())
    }

    async fn admit(&self, bot_id: Uuid, row: &super::Row) -> Result<(), ComputerError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (cpus, memory) = row.reserved();
        let admitted = self.admits(&mut tx, bot_id, cpus, memory).await?;
        tx.commit().await?;
        if admitted {
            Ok(())
        } else {
            Err(ComputerError::Busy(Busy::BudgetFull))
        }
    }

    async fn stop_confirmed(&self, name: &str) -> Result<(), ComputerError> {
        if self.runtime.state(name).await? != Some(RuntimeState::Stopped) {
            self.runtime.stop(name).await?;
        }
        match self.runtime.state(name).await? {
            Some(RuntimeState::Stopped) => Ok(()),
            other => Err(ComputerError::Runtime(super::RuntimeError::Failed {
                operation: "stop".into(),
                message: format!("{name} is {other:?}, not stopped"),
            })),
        }
    }

    async fn close_browser(
        &self,
        bot_id: Uuid,
        mut row: super::Row,
    ) -> Result<super::Row, ComputerError> {
        if !self.config.desktop
            || !matches!(row.observed_state, Observed::Running | Observed::Paused)
        {
            return Ok(row);
        }
        let holders: Vec<String> = sqlx::query_scalar(
            "SELECT holder FROM computer_leases WHERE bot_id = ?1 AND released_at IS NULL",
        )
        .bind(bot_id)
        .fetch_all(&self.pool)
        .await?;
        for holder in holders {
            let finished = matches!(
                holder.split_once(':'),
                Some(("turn" | "job", id)) if id.parse::<Uuid>().is_ok()
            ) && !self.holder_is_live(&holder).await?;
            if !finished {
                return Err(ComputerError::Busy(Busy::InUse));
            }
        }
        if row.observed_state == Observed::Paused {
            self.resume_held(bot_id, &row.runtime_name).await?;
            row.observed_state = Observed::Running;
        }
        let out = self
            .runtime
            .exec(
                &row.runtime_name,
                "/bin/sh",
                &["-c", CLOSE_BROWSER],
                Duration::from_secs(30),
            )
            .await?;
        if out.status != Some(0) {
            return Err(failed("closing Chromium before the upgrade", &out));
        }
        Ok(row)
    }

    /// Move a bot's computer to `image`, keeping its data. See the module
    /// documentation for the steps and guarantees.
    ///
    /// The computer keeps the network profile it was created with; `network`
    /// is the owner's explicit choice of another, and is required for a
    /// computer created before profiles were recorded.
    pub async fn upgrade_image(
        &self,
        bot_id: Uuid,
        image: &str,
        network: Option<&str>,
    ) -> Result<UpgradeReport, ComputerError> {
        let op = self.op(bot_id).await;
        self.upgrade_image_holding(op, bot_id, image, network).await
    }

    /// Move a bot's computer to its own image, resolved again for this
    /// host, reading its data from its disk without booting it. This
    /// recovers a computer whose programs cannot run here, such as one
    /// restored from a host of another CPU architecture. The old computer
    /// is kept stopped, its disk only ever attached read-only.
    pub async fn upgrade_from_disk(
        &self,
        bot_id: Uuid,
        image: Option<&str>,
        network: Option<&str>,
    ) -> Result<UpgradeReport, ComputerError> {
        if image.is_some_and(|image| !valid_image(image)) {
            return Err(refused("the image reference is not valid"));
        }
        let op = self.op(bot_id).await;
        self.upgrade_holding(op, bot_id, Target::ImageFromDisk(image), network)
            .await
    }

    /// Whether computer `name` is itself the result of a completed upgrade
    /// to `image` that read its predecessor's disk, so repeating the same
    /// rebuild, such as a retry after the switch committed, would only move
    /// an already recovered computer again.
    async fn moved_from_disk(
        &self,
        bot_id: Uuid,
        name: &str,
        image: &str,
    ) -> Result<bool, ComputerError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM computer_upgrades
                 WHERE bot_id = ?1 AND state = 'completed' AND to_runtime_name = ?2
                   AND to_image = ?3 AND source = 'disk')",
        )
        .bind(bot_id)
        .bind(name)
        .bind(image)
        .fetch_one(&self.pool)
        .await?)
    }

    /// [`Self::upgrade_image`] under the bot's operation lock `op`, which
    /// the caller acquired.
    pub(super) async fn upgrade_image_holding(
        &self,
        op: tokio::sync::OwnedSemaphorePermit,
        bot_id: Uuid,
        image: &str,
        network: Option<&str>,
    ) -> Result<UpgradeReport, ComputerError> {
        if !valid_image(image) {
            return Err(refused("the image reference is not valid"));
        }
        self.upgrade_holding(op, bot_id, Target::Image(image), network)
            .await
    }

    async fn upgrade_holding(
        &self,
        _op: tokio::sync::OwnedSemaphorePermit,
        bot_id: Uuid,
        target: Target<'_>,
        network: Option<&str>,
    ) -> Result<UpgradeReport, ComputerError> {
        if network.is_some_and(|n| n.is_empty() || !valid_image(n)) {
            return Err(refused("the network profile is not valid"));
        }
        self.clear_interrupted_upgrades(bot_id).await?;
        let active: Option<bool> =
            sqlx::query_scalar("SELECT status = 'active' FROM bots WHERE id = ?1")
                .bind(bot_id)
                .fetch_optional(&self.pool)
                .await?;
        if active != Some(true) {
            return Err(refused("the bot is not active"));
        }
        if let Some(reason) = self.host_disk().await.and_then(|host| host.refusal()) {
            return Err(refused(reason));
        }
        let row = {
            let mut conn = self.pool.acquire().await?;
            Self::row(&mut conn, bot_id).await?
        };
        let Some(row) = row else {
            return Err(refused(
                "the bot has no computer yet; it is created from the configured image on first use",
            ));
        };
        let image = match target {
            Target::Image(image) if image == row.image => {
                return Err(ComputerError::AlreadyUses(image.to_owned()));
            }
            Target::Image(image) => image.to_owned(),
            Target::ImageFromDisk(image) => {
                let image = image.unwrap_or(&row.image);
                if self
                    .moved_from_disk(bot_id, &row.runtime_name, image)
                    .await?
                {
                    return Err(refused(format!(
                        "the computer was already rebuilt from its disk on {image}; roll it back \
                         first to rebuild it again"
                    )));
                }
                image.to_owned()
            }
        };
        let image = image.as_str();
        let Some(network) = network.map(str::to_owned).or_else(|| row.network.clone()) else {
            return Err(refused(
                "this computer's network profile was not recorded; choose it explicitly \
                 (--network public or --network none)",
            ));
        };
        if self.active_jobs(bot_id).await? > 0 {
            return Err(ComputerError::Busy(Busy::ActiveJob));
        }
        let (row, shutdown) = match target {
            Target::Image(_) => (self.close_browser(bot_id, row).await?, Shutdown::Checkpoint),
            Target::ImageFromDisk(_) => (row, Shutdown::HostOnly),
        };
        self.stop_for_disk(bot_id, &row, shutdown).await?;

        let id = Uuid::new_v4();
        let to_runtime_name = format!("elsebot-{bot_id}-{}", &id.simple().to_string()[..12]);
        sqlx::query(
            "INSERT INTO computer_upgrades
                 (id, bot_id, from_runtime_name, from_image, to_runtime_name, to_image, state,
                  from_network, to_network, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'started', ?7, ?8, ?9)",
        )
        .bind(id)
        .bind(bot_id)
        .bind(&row.runtime_name)
        .bind(&row.image)
        .bind(&to_runtime_name)
        .bind(image)
        .bind(&row.network)
        .bind(&network)
        .bind(target.source())
        .execute(&self.pool)
        .await?;

        let staging = self
            .config
            .state_dir
            .join("upgrades")
            .join(bot_id.to_string());
        let to = Replacement {
            name: &to_runtime_name,
            image,
            network: &network,
        };
        let copied = self
            .copy_to_replacement(bot_id, &row, target, &to, &staging)
            .await;
        let _ = std::fs::remove_dir_all(&staging);
        let copied = match copied {
            Ok(done) => done,
            Err(err) => {
                let _ = self.stop_confirmed(&row.runtime_name).await;
                let error = err.to_string();
                let end = match self.discard_upgrade_computers(&to_runtime_name).await {
                    Ok(()) => UpgradeEnd::Fail(&error),
                    Err(_) => UpgradeEnd::Strand(&error),
                };
                self.end_upgrade(id, end).await?;
                return Err(err);
            }
        };

        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM computer_leases WHERE bot_id = ?1 AND released_at IS NULL)",
        )
        .bind(bot_id)
        .fetch_one(&mut *tx)
        .await?;
        let completed = UpgradeEnd::Complete {
            bytes: copied.bytes,
            sha256: &copied.sha256,
            unrestored: &copied.unrestored,
        };
        if held
            || !state::switch(
                &mut tx,
                bot_id,
                &row.runtime_name,
                &to_runtime_name,
                image,
                Some(network.as_str()),
            )
            .await?
            || !completed.apply(&mut tx, id).await?
        {
            drop(tx);
            let changed = Busy::Changed("upgrade");
            let error = changed.to_string();
            let end = match self.discard_replacement(&to_runtime_name).await {
                Ok(()) => UpgradeEnd::Fail(&error),
                Err(_) => UpgradeEnd::Strand(&error),
            };
            self.end_upgrade(id, end).await?;
            return Err(ComputerError::Busy(changed));
        }
        tx.commit().await?;
        tracing::info!(bot = %bot_id, from = %row.image, to = %image, "computer upgraded");
        self.rescan_disks().await;
        Ok(UpgradeReport {
            id,
            from_runtime_name: row.runtime_name,
            from_image: row.image,
            to_runtime_name,
            to_image: image.to_owned(),
            data_bytes: copied.bytes,
            data_sha256: copied.sha256,
            image_description: copied.description,
            unrestored_packages: copied.unrestored,
        })
    }

    async fn copy_to_replacement(
        &self,
        bot_id: Uuid,
        row: &super::Row,
        target: Target<'_>,
        to: &Replacement<'_>,
        staging: &Path,
    ) -> Result<Copied, ComputerError> {
        let Replacement {
            name: to_runtime_name,
            image,
            network,
        } = *to;
        use std::os::unix::fs::DirBuilderExt;
        let io = |e: std::io::Error| refused(format!("host staging: {e}"));
        let _ = std::fs::remove_dir_all(staging);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(staging)
            .map_err(io)?;

        let archive: PathBuf = staging.join("data.tar");
        let (row, archived) = match target {
            Target::Image(_) => {
                let row = self.configure_boot(bot_id, row).await?;
                self.admit(bot_id, &row).await?;
                self.runtime.start(&row.runtime_name).await?;
                let archived = self.archive(&row.runtime_name, "/", &archive).await?;
                self.stop_confirmed(&row.runtime_name).await?;
                (row, archived)
            }
            Target::ImageFromDisk(_) => {
                let reader = reader_name(to_runtime_name);
                let archived = self
                    .archive_from_disk(bot_id, row, &reader, image, &archive)
                    .await;
                self.discard_replacement(&reader).await?;
                (row.clone(), archived?)
            }
        };
        let row = &row;
        let Archived {
            bytes: size,
            sha256,
            entries,
            uid,
            packages,
        } = archived;
        let need = disk::unpack_need(size, entries);
        let room = self.runtime.host_space(staging).await.map_err(io)?;
        let disk_bytes = disk::size(
            need,
            entries,
            disk::HostDisk::of(room, self.config.disk_reserve_percent)
                .room()
                .usable(),
            self.config.disk_usual_bytes,
            self.config.disk_max_bytes,
        )
        .map_err(|refusal| refused(refusal.to_string()))?;

        let mut ports = Vec::new();
        let mut files = Vec::new();
        if self.config.desktop {
            let port: Option<i32> =
                sqlx::query_scalar("SELECT desktop_port FROM bot_computers WHERE bot_id = ?1")
                    .bind(bot_id)
                    .fetch_one(&self.pool)
                    .await?;
            if let Some(port) = port {
                ports.push((port as u16, DESKTOP_GUEST_PORT));
            }
            let password = self.desktop_password_file(bot_id);
            if password.is_file() {
                files.push((password, "/etc/elsebot/vnc.pass".into()));
            }
        }
        self.admit(bot_id, row).await?;
        self.runtime
            .create(&Spec {
                name: to_runtime_name.to_owned(),
                image: image.to_owned(),
                cpus: row.cpus as u32,
                memory_mib: row.memory_mib as u32,
                max_cpus: row.max().0,
                max_memory_mib: row.max().1,
                network: network.to_owned(),
                ports,
                files,
                mounts: self.project_mounts(bot_id)?,
                disk: None,
                disk_bytes: Some(disk_bytes),
            })
            .await?;
        let need = need.to_string();
        let mut args = vec!["-c", UNPACK, "bash", &sha256, &need, &uid];
        args.extend(packages.iter().map(String::as_str));
        let out = self
            .runtime
            .exec_from_file(to_runtime_name, "/bin/bash", &args, &archive, COPY_TIMEOUT)
            .await?;
        if out.status != Some(0) {
            return Err(failed("unpacking into the new computer", &out));
        }
        let mut unrestored = Vec::new();
        let mut description = out.stdout.as_str();
        while let Some((line, rest)) = description.split_once('\n') {
            let Some(package) = line.strip_prefix("unrestored ") else {
                break;
            };
            unrestored.push(package.to_owned());
            description = rest;
        }
        self.stop_confirmed(to_runtime_name).await?;
        Ok(Copied {
            bytes: size,
            sha256,
            description: super::bounded(description.trim(), 4000),
            unrestored,
        })
    }

    /// Report and archive the data under `root` in running computer `name`
    /// to `archive`, checked against the SHA-256 the computer computed.
    async fn archive(
        &self,
        name: &str,
        root: &str,
        archive: &Path,
    ) -> Result<Archived, ComputerError> {
        let out = self
            .runtime
            .exec(
                name,
                "/bin/bash",
                &["-c", INSPECT, "bash", root],
                COPY_TIMEOUT,
            )
            .await?;
        if out.status != Some(0) {
            return Err(failed("inspecting the old computer", &out));
        }
        let lines: Vec<&str> = out.stdout.lines().map(str::trim).collect();
        let packages = lines.get(1..).unwrap_or_default();
        let (Some(uid), true) = (
            lines.first().map(|s| (*s).to_owned()),
            packages.iter().all(|p| package_name(p)),
        ) else {
            return Err(refused("the old computer's report was unreadable"));
        };
        let packages = packages.iter().map(|p| (*p).to_owned()).collect();
        let out = self
            .runtime
            .exec_to_file(
                name,
                "/bin/bash",
                &["-c", PACK, "bash", root],
                archive,
                COPY_TIMEOUT,
            )
            .await?;
        if out.status != Some(0) {
            return Err(failed("archiving the old computer's data", &out));
        }
        let (bytes, sha256, entries) =
            read_archive(archive).map_err(|e| refused(format!("host staging: {e}")))?;
        let reported = out
            .stderr
            .lines()
            .map(str::trim)
            .rfind(|line| line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit()));
        if reported != Some(sha256.as_str()) {
            return Err(refused(
                "the copied archive does not match the old computer's (SHA-256)",
            ));
        }
        Ok(Archived {
            bytes,
            sha256,
            entries,
            uid,
            packages,
        })
    }

    /// Archive the stopped computer `row`'s data from its disk, in reader
    /// computer `reader` of `image`, which the caller removes. The old
    /// computer is never started.
    async fn archive_from_disk(
        &self,
        bot_id: Uuid,
        row: &super::Row,
        reader: &str,
        image: &str,
        archive: &Path,
    ) -> Result<Archived, ComputerError> {
        let (disk, format) = self.runtime.root_disk(&row.runtime_name).await?;
        self.runtime.refresh_image(image).await?;
        self.admit(bot_id, row).await?;
        self.runtime
            .create(&Spec {
                name: reader.to_owned(),
                image: image.to_owned(),
                cpus: row.cpus as u32,
                memory_mib: row.memory_mib as u32,
                max_cpus: row.cpus as u32,
                max_memory_mib: row.memory_mib as u32,
                network: "none".into(),
                ports: Vec::new(),
                files: Vec::new(),
                mounts: Vec::new(),
                disk: Some(ReadOnlyDisk {
                    host: disk,
                    format,
                    guest: OLD_DISK.into(),
                }),
                disk_bytes: None,
            })
            .await?;
        let out = self
            .runtime
            .exec(reader, "/bin/sh", &["-c", MOUNT_OLD], COPY_TIMEOUT)
            .await?;
        if out.status != Some(0) {
            return Err(failed("reading the old computer's disk", &out));
        }
        let archived = self.archive(reader, OLD_ROOT, archive).await?;
        self.stop_confirmed(reader).await?;
        Ok(archived)
    }

    /// Switch a bot back to the computer its last completed upgrade
    /// replaced. The newer computer is kept, stopped; nothing is removed.
    pub async fn rollback_upgrade(&self, bot_id: Uuid) -> Result<UpgradeReport, ComputerError> {
        let _op = self.op(bot_id).await;
        let row = {
            let mut conn = self.pool.acquire().await?;
            Self::row(&mut conn, bot_id).await?
        };
        let Some(row) = row else {
            return Err(refused("the bot has no computer"));
        };
        let last: Option<UpgradeRow> = sqlx::query_as(
            "SELECT id, from_runtime_name, from_image, data_bytes, data_sha256, from_network
             FROM computer_upgrades
             WHERE bot_id = ?1 AND state = 'completed' AND to_runtime_name = ?2
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
        )
        .bind(bot_id)
        .bind(&row.runtime_name)
        .fetch_optional(&self.pool)
        .await?;
        let Some((id, from_name, from_image, bytes, sha256, from_network)) = last else {
            return Err(refused(
                "the current computer is not the result of an upgrade",
            ));
        };
        if self.active_jobs(bot_id).await? > 0 {
            return Err(ComputerError::Busy(Busy::ActiveJob));
        }
        if self.runtime.state(&from_name).await? != Some(RuntimeState::Stopped) {
            return Err(refused(format!(
                "the previous computer {from_name} is not present and stopped"
            )));
        }
        self.stop_for_disk(bot_id, &row, Shutdown::Checkpoint)
            .await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !state::switch(
            &mut tx,
            bot_id,
            &row.runtime_name,
            &from_name,
            &from_image,
            from_network.as_deref(),
        )
        .await?
            || !UpgradeEnd::RollBack.apply(&mut tx, id).await?
        {
            return Err(ComputerError::Busy(Busy::Changed("rollback")));
        }
        tx.commit().await?;
        self.rescan_disks().await;
        Ok(UpgradeReport {
            id,
            from_runtime_name: row.runtime_name,
            from_image: row.image,
            to_runtime_name: from_name,
            to_image: from_image,
            data_bytes: bytes.unwrap_or(0) as u64,
            data_sha256: sha256.unwrap_or_default(),
            image_description: String::new(),
            unrestored_packages: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(status: Option<i32>, stdout: &str, stderr: &str) -> ExecOutput {
        ExecOutput {
            status,
            stdout: stdout.into(),
            stderr: stderr.into(),
            truncated: false,
        }
    }

    #[test]
    fn a_failed_step_always_gives_a_reason() {
        let cases = [
            (
                out(Some(4), "", "the new image's elsebot user ID is not 1000\n"),
                "unpacking failed (exit status 4): the new image's elsebot user ID is not 1000",
            ),
            (
                out(Some(141), "first\nlast\n", ""),
                "unpacking failed (exit status 141): first\nlast",
            ),
            (out(Some(141), "", ""), "unpacking failed (exit status 141)"),
            (out(None, "", " \n"), "unpacking failed (no exit status)"),
        ];
        for (output, expected) in cases {
            assert_eq!(failed("unpacking", &output).to_string(), expected);
        }
        let long = format!("{}é{}", "a".repeat(100), "b".repeat(499));
        assert_eq!(
            failed("unpacking", &out(Some(1), "", &long)).to_string(),
            format!("unpacking failed (exit status 1): {}", "b".repeat(499)),
            "keeps the end, cut on a character boundary"
        );
    }

    /// INSPECT with `/tmp`, `/var/tmp`, `/home` and `/dev/shm` on full
    /// tmpfs mounts in a user and mount namespace. The guest's `id`,
    /// `apt-mark` and `jq` are shell functions defined ahead of the script.
    #[test]
    fn inspect_reports_packages_on_a_full_disk() {
        let probe = std::process::Command::new("unshare")
            .args(["-rm", "mount", "-t", "tmpfs", "tmpfs", "/tmp"])
            .output();
        if !probe.is_ok_and(|out| out.status.success()) {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI must allow unprivileged user and mount namespaces"
            );
            eprintln!("SKIPPED: needs unprivileged user and mount namespaces");
            return;
        }
        let stubs = "id() { echo 1000; }\n\
             apt-mark() { printf 'zsh\\njq\\nripgrep\\njq\\n'; }\n\
             jq() { [ \"$1\" = -e ] || printf 'jq\\nzsh\\n'; }\n";
        let fill = r#"set -e
for d in /tmp /var/tmp /home /dev/shm; do
    mount -t tmpfs -o size=64k tmpfs "$d"
done
mkdir /home/elsebot
for d in /tmp /var/tmp /home/elsebot /dev/shm; do
    head -c 1048576 /dev/zero > "$d/fill" 2>/dev/null || true
    [ "$(df -Pk "$d" | awk 'NR == 2 {print $4}')" = 0 ] || { echo "$d is not full" >&2; exit 90; }
done
exec /bin/bash -c "$2$1""#;
        let out = std::process::Command::new("unshare")
            .args(["-rm", "/bin/sh", "-c", fill, "sh", INSPECT, stubs])
            .output()
            .unwrap();
        assert_eq!(
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).as_ref(),
                String::from_utf8_lossy(&out.stderr).as_ref(),
            ),
            (Some(0), "1000\nripgrep\n", "")
        );
    }

    /// Unpacking stops before it extracts anything when the disk has less
    /// room than the files need. `df` reports 100 MiB free; they need 1 GiB.
    #[test]
    fn unpack_refuses_a_disk_without_room() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join("env");
        std::fs::write(
            &env,
            "id() { echo none; }\n\
             df() { echo 'Filesystem 1024-blocks Used Available Capacity Mounted on'; \
             echo 'overlay 4054720 3952320 102400 98% /'; }\n",
        )
        .unwrap();
        let out = std::process::Command::new("/bin/bash")
            .args(["-c", UNPACK, "bash", &"0".repeat(64), "1073741824", "none"])
            .env("BASH_ENV", &env)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            (
                Some(5),
                "the new computer's disk is too small for the bot's files \
                 (1048576 KiB needed, 102400 KiB free)"
            )
        );
    }

    /// A step that fails without printing anything, here `df` replaced by a
    /// shell function through `BASH_ENV`, still leaves a reason. It fails
    /// before either tar runs, so nothing is extracted.
    #[test]
    fn unpack_names_a_step_that_fails_without_a_message() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join("env");
        std::fs::write(&env, "df() { return 1; }\n").unwrap();
        let uid = std::process::Command::new("/bin/sh")
            .args(["-c", "id -u elsebot 2>/dev/null || echo none"])
            .output()
            .unwrap();
        let uid = String::from_utf8(uid.stdout).unwrap();
        let out = std::process::Command::new("/bin/bash")
            .args(["-c", UNPACK, "bash", &"0".repeat(64), "0", uid.trim()])
            .env("BASH_ENV", &env)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("with status 1: free=$(df -Pk / |"),
            "names the df step: {stderr:?}"
        );
    }
}
