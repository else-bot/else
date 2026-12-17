use super::{
    ComputerError, ComputerManager, Desired, DiskFiles, GUEST_CHECKPOINT, IdleAction, Observed,
    Ordering, Reason, RuntimeError, RuntimeState, Transition, disk,
};
use crate::db::turns::ACTIVE_STATUSES;
use std::collections::HashSet;
use std::mem::DropGuard;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// How long a bot whose disk was reclaimed, or tried, waits for the next try.
const RECLAIM_RETRY: Duration = Duration::from_secs(24 * 3600);
/// The wait instead while the host's disk is near or below its reserve.
const PRESSED_RETRY: Duration = Duration::from_secs(10 * 60);

/// What [`ComputerManager::remove_disk_leftovers`] has still to check
/// after startup. Leftovers come from a conversion that crashed or failed
/// partway, or from an import kept by a delete before #910; checking each
/// computer once per process catches them without rescanning every pass.
#[derive(Debug, Default)]
pub struct Leftovers {
    /// The bots whose computer is still to check, once read.
    computers: Option<HashSet<Uuid>>,
    imports: bool,
}

impl Leftovers {
    pub fn cleared(&self) -> bool {
        self.imports && self.computers.as_ref().is_some_and(HashSet::is_empty)
    }
}

impl ComputerManager {
    /// Owner stop: no implicit wake until resumed. Active leases are
    /// revoked and the computer stops; its disk is kept.
    pub async fn owner_stop(&self, bot_id: Uuid) -> Result<(), ComputerError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("SELECT 1 FROM bots WHERE id = ?1")
            .bind(bot_id)
            .execute(&mut *tx)
            .await?;
        self.ensure_row(&mut tx, bot_id).await?;
        Self::desire(&mut tx, bot_id, Desired::Stopped).await?;
        sqlx::query(
            "UPDATE computer_leases SET released_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), end_reason = 'owner_stop'
             WHERE bot_id = ?1 AND released_at IS NULL",
        )
        .bind(bot_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.end_bot_commands(bot_id).await;
        let _op = self.op(bot_id).await;
        self.stop_held(bot_id, Reason::MustStop).await.map(|_| ())
    }

    /// Clear an owner stop. The computer starts again only on next use.
    pub async fn owner_resume(&self, bot_id: Uuid) -> Result<(), ComputerError> {
        let mut conn = self.pool.acquire().await?;
        Self::desire(&mut conn, bot_id, Desired::Auto).await?;
        Ok(())
    }

    async fn desire(
        conn: &mut sqlx::SqliteConnection,
        bot_id: Uuid,
        desired: Desired,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE bot_computers SET desired_state = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now') WHERE bot_id = ?1",
        )
        .bind(bot_id)
        .bind(desired)
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    pub(super) async fn stop_held(
        &self,
        bot_id: Uuid,
        reason: Reason,
    ) -> Result<bool, ComputerError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let active: Option<bool> =
            sqlx::query_scalar("SELECT status = 'active' FROM bots WHERE id = ?1")
                .bind(bot_id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(row) = Self::row(&mut tx, bot_id).await? else {
            return Ok(false);
        };
        let action = match reason {
            Reason::MustStop | Reason::Resize => {
                if reason == Reason::MustStop
                    && active == Some(true)
                    && row.desired_state != Desired::Stopped
                {
                    return Ok(false);
                }
                sqlx::query(
                    "UPDATE computer_leases SET released_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), end_reason = 'revoked'
                     WHERE bot_id = ?1 AND released_at IS NULL",
                )
                .bind(bot_id)
                .execute(&mut *tx)
                .await?;
                IdleAction::Stop
            }
            Reason::Backup => {
                let held: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM computer_leases
                                    WHERE bot_id = ?1 AND released_at IS NULL)",
                )
                .bind(bot_id)
                .fetch_one(&mut *tx)
                .await?;
                if held {
                    return Ok(false);
                }
                IdleAction::Stop
            }
            Reason::ForJobs => {
                if row.observed_state != Observed::Paused {
                    return Ok(false);
                }
                IdleAction::Stop
            }
            Reason::Idle(action) => {
                let idle: bool = sqlx::query_scalar(
                    "SELECT NOT EXISTS (SELECT 1 FROM computer_leases
                                        WHERE bot_id = ?1 AND released_at IS NULL)
                        AND coalesce(last_used_at, updated_at) <= strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', printf('%+f seconds', -?2))
                     FROM bot_computers WHERE bot_id = ?1",
                )
                .bind(bot_id)
                .bind(self.config.idle_after.as_secs_f64())
                .fetch_one(&mut *tx)
                .await?;
                if !idle || active != Some(true) || row.desired_state != Desired::Auto {
                    return Ok(false);
                }
                action
            }
        };
        if Transition::Halt(action)
            .apply(&mut tx, bot_id)
            .await?
            .is_none()
        {
            tx.commit().await?;
            return Ok(false);
        }
        tx.commit().await?;
        if crate::faults::hit("computer.after_stop_decision") {
            return Err(ComputerError::Interrupted);
        }
        tracing::info!(bot = %bot_id, ?reason, "computer transition");
        if self.config.desktop
            && action == IdleAction::Stop
            && row.observed_state == Observed::Running
        {
            let checkpointed = self
                .runtime
                .exec(
                    &row.runtime_name,
                    GUEST_CHECKPOINT,
                    &[],
                    Duration::from_secs(30),
                )
                .await
                .is_ok_and(|out| out.status == Some(0));
            sqlx::query("UPDATE bot_computers SET browser_checkpoint = ?2 WHERE bot_id = ?1")
                .bind(bot_id)
                .bind(if checkpointed { "ok" } else { "failed" })
                .execute(&self.pool)
                .await?;
        }
        let result = match action {
            IdleAction::Stop => self.runtime.stop(&row.runtime_name).await,
            IdleAction::Pause => self.runtime.pause(&row.runtime_name).await,
        };
        match result {
            Ok(()) => {
                let mut conn = self.pool.acquire().await?;
                Self::transition(&mut conn, bot_id, Transition::Halted(action)).await?;
                Ok(true)
            }
            Err(err) => {
                let from = match action {
                    IdleAction::Stop => Observed::Stopping,
                    IdleAction::Pause => Observed::Pausing,
                };
                self.observe_after_failure(bot_id, from, &err.to_string())
                    .await?;
                Ok(false)
            }
        }
    }

    /// One maintenance pass: finish the startup inspection if needed,
    /// reconcile expired leases against live work, re-inspect uncertain
    /// computers, stop computers of deleted or owner-stopped bots (retried
    /// until confirmed), and stop or pause idle ones. Stops early when
    /// cancelled.
    pub async fn tick(&self, cancel: &CancellationToken) -> Result<(), ComputerError> {
        if !self.inspected.load(Ordering::SeqCst) {
            self.reconcile_startup().await?;
            if !self.inspected.load(Ordering::SeqCst) {
                return Ok(());
            }
        }
        let expired: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
            "SELECT id, bot_id, holder FROM computer_leases
             WHERE released_at IS NULL AND expires_at < strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')",
        )
        .fetch_all(&self.pool)
        .await?;
        for (lease, bot, holder) in expired {
            if cancel.is_cancelled() {
                return Ok(());
            }
            if self.holder_is_live(&holder).await? {
                self.renew(lease).await?;
                continue;
            }
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            sqlx::query("SELECT 1 FROM bot_computers WHERE bot_id = ?1")
                .bind(bot)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "UPDATE computer_leases SET released_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), end_reason = 'expired'
                 WHERE id = ?1 AND released_at IS NULL AND expires_at < strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')",
            )
            .bind(lease)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
        let uncertain: Vec<Uuid> = sqlx::query_scalar(
            "SELECT bot_id FROM bot_computers WHERE observed_state IN
                 ('error', 'creating', 'starting', 'resuming', 'stopping', 'pausing')",
        )
        .fetch_all(&self.pool)
        .await?;
        for bot in uncertain {
            if cancel.is_cancelled() {
                return Ok(());
            }
            let Some(_op) = self.try_op(bot).await else {
                continue;
            };
            self.observe(bot).await?;
        }
        if let Err(err) = self.poll_jobs(cancel).await {
            tracing::warn!(error = %err, "polling guest jobs failed");
        }
        let must_stop: Vec<Uuid> = sqlx::query_scalar(
            "SELECT c.bot_id FROM bot_computers c JOIN bots b ON b.id = c.bot_id
             WHERE c.observed_state IN ('running', 'paused', 'error')
               AND (b.status <> 'active' OR c.desired_state = 'stopped')",
        )
        .fetch_all(&self.pool)
        .await?;
        for bot in must_stop {
            if cancel.is_cancelled() {
                return Ok(());
            }
            let Some(_op) = self.try_op(bot).await else {
                continue;
            };
            self.stop_held(bot, Reason::MustStop).await?;
        }
        let idle_states = match self.config.idle_action {
            IdleAction::Stop => vec![Observed::Running, Observed::Paused],
            IdleAction::Pause => vec![Observed::Running],
        };
        let idle: Vec<Uuid> = sqlx::query_scalar(
            "SELECT c.bot_id FROM bot_computers c
             WHERE c.observed_state IN (SELECT value FROM json_each(?1))
               AND coalesce(c.last_used_at, c.updated_at) <= strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', printf('%+f seconds', -?2))
               AND NOT EXISTS (SELECT 1 FROM computer_leases l
                               WHERE l.bot_id = c.bot_id AND l.released_at IS NULL)",
        )
        .bind(sqlx::types::Json(&idle_states))
        .bind(self.config.idle_after.as_secs_f64())
        .fetch_all(&self.pool)
        .await?;
        for bot in idle {
            if cancel.is_cancelled() {
                return Ok(());
            }
            let Some(_op) = self.try_op(bot).await else {
                continue;
            };
            self.stop_held(bot, Reason::Idle(self.config.idle_action))
                .await?;
        }
        self.clear_stranded_upgrades().await?;
        crate::db::stop::settle_all(&self.pool).await?;
        Ok(())
    }

    /// Give the host back the blocks a stopped computer's files no longer
    /// use, for the one disk with the most to give ([`disk::reclaimable`]),
    /// at most once a day per bot. A restored disk is first converted into
    /// a file of its own, when the host has room for the copy. While the
    /// host's disk is near or below its reserve, every such disk goes in
    /// turn, most to give first, until it has room, each bot again after
    /// [`PRESSED_RETRY`]. It holds the bot's operation lock until done, so
    /// the computer cannot start while its disk file changes; a bot that
    /// needs it meanwhile waits.
    pub async fn reclaim_disks(&self) -> Result<(), ComputerError> {
        let pressed = |host: Option<disk::HostDisk>| host.is_some_and(|host| host.pressed());
        let retry = if pressed(self.host_disk().await) {
            PRESSED_RETRY
        } else {
            RECLAIM_RETRY
        };
        if !self.inspected.load(Ordering::SeqCst) {
            return Ok(());
        }
        let stopped = sqlx::query_as::<_, (Uuid, String)>(
            "SELECT bot_id, runtime_name FROM bot_computers WHERE observed_state = 'stopped'",
        )
        .fetch_all(&self.pool);
        let tried = self.reclaims.call(move |tried| {
            tried.retain(|_, (at, _)| at.elapsed() < RECLAIM_RETRY);
            tried
                .iter()
                .filter(|(_, (at, wait))| at.elapsed() < retry.max(*wait))
                .map(|(bot, _)| *bot)
                .collect::<std::collections::HashSet<_>>()
        });
        let (disks, stopped, tried) = tokio::join!(self.disks(), stopped, tried);
        let mut due: Vec<(u64, Uuid, String)> = stopped?
            .into_iter()
            .filter(|(bot, _)| !tried.contains(bot))
            .filter_map(|(bot, name)| Some((disk::reclaimable(*disks.get(&name)?)?, bot, name)))
            .collect();
        due.sort_by_key(|(freed, ..)| std::cmp::Reverse(*freed));
        for (_, bot, name) in due {
            let Some(_op) = self.try_op(bot).await else {
                continue;
            };
            if !self.held_stopped(bot, &name).await? {
                continue;
            }
            // The scan may predate the stop, when the disk's counts were
            // still those of its last boot.
            let Some(before) = self.runtime.disks().await?.get(&name).copied() else {
                continue;
            };
            if disk::reclaimable(before).is_none() {
                continue;
            }
            let at = std::time::Instant::now();
            self.reclaims
                .call(move |tried| tried.insert(bot, (at, Duration::ZERO)))
                .await;
            let restored = before.files == DiskFiles::Restored;
            if restored
                && !self
                    .host_disk()
                    .await
                    .is_some_and(|host| disk::converts_in(host.room(), before.host))
            {
                tracing::info!(
                    bot = %bot,
                    host_bytes = before.host,
                    "not converting a restored computer's disk: the host has no room for its copy"
                );
                continue;
            }
            let started = std::time::Instant::now();
            match self.runtime.reclaim_disk(&name).await {
                Ok(()) => tracing::info!(
                    bot = %bot,
                    host_bytes = before.host,
                    files = ?before.files,
                    restored,
                    seconds = started.elapsed().as_secs(),
                    "reclaimed a computer's freed disk blocks"
                ),
                Err(RuntimeError::Unavailable(reason)) => {
                    tracing::info!(bot = %bot, %reason, "cannot reclaim a computer's freed disk blocks");
                }
                Err(err) => {
                    tracing::warn!(bot = %bot, error = %err, "reclaiming a computer's freed disk blocks failed");
                    // Unlikely to pass sooner, and a conversion copies the
                    // whole disk each try.
                    self.reclaims
                        .call(move |tried| tried.insert(bot, (at, RECLAIM_RETRY)))
                        .await;
                }
            }
            self.rescan_disks().await;
            if retry == RECLAIM_RETRY || !pressed(self.host_disk().await) {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Remove what a failed conversion of a restored disk left beside each
    /// computer's disk, holding its operation lock while it is stopped,
    /// then the imported backups no computer reads any more. `left` keeps
    /// what is still to check across passes: a computer running or busy
    /// now, or whose files could not all be removed, waits for a later one.
    pub async fn remove_disk_leftovers(&self, left: &mut Leftovers) -> Result<(), ComputerError> {
        if !self.inspected.load(Ordering::SeqCst) {
            return Ok(());
        }
        let rows = sqlx::query_as::<_, (Uuid, String, Observed)>(
            "SELECT bot_id, runtime_name, observed_state FROM bot_computers",
        )
        .fetch_all(&self.pool)
        .await?;
        let unchecked = left
            .computers
            .get_or_insert_with(|| rows.iter().map(|(bot, ..)| *bot).collect());
        unchecked.retain(|bot| rows.iter().any(|(row, ..)| row == bot));
        for (bot, name, observed) in rows {
            if observed != Observed::Stopped || !unchecked.contains(&bot) {
                continue;
            }
            let Some(_op) = self.try_op(bot).await else {
                continue;
            };
            if !self.held_stopped(bot, &name).await? {
                continue;
            }
            let mut cleared = true;
            match self.runtime.remove_leftovers(&name).await {
                Ok(found) => {
                    for (path, removed) in found {
                        match removed {
                            Ok(bytes) => {
                                tracing::info!(bot = %bot, path = %path.display(), bytes, "removed a file a disk conversion left behind")
                            }
                            Err(err) => {
                                cleared = false;
                                tracing::warn!(bot = %bot, error = %err, "removing a file a disk conversion left behind failed");
                            }
                        }
                    }
                }
                Err(err) => {
                    cleared = false;
                    tracing::warn!(bot = %bot, error = %err, "finding files a disk conversion left behind failed");
                }
            }
            if cleared {
                unchecked.remove(&bot);
            }
        }
        if !left.imports {
            match self.runtime.forget_unused_imports().await {
                Ok(found) => {
                    left.imports = true;
                    for (computer, removed) in found {
                        match removed {
                            Ok(bytes) => tracing::info!(
                                computer,
                                bytes,
                                "removed an imported backup no computer reads"
                            ),
                            Err(err) => {
                                left.imports = false;
                                tracing::warn!(computer, error = %err, "removing an imported backup no computer reads failed");
                            }
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "finding imported backups no computer reads failed");
                }
            }
        }
        Ok(())
    }

    /// Whether the bot's computer `name`, whose operation lock the caller
    /// holds, is stopped and no upgrade is replacing it.
    async fn held_stopped(&self, bot: Uuid, name: &str) -> Result<bool, ComputerError> {
        let idle: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bot_computers
                            WHERE bot_id = ?1 AND runtime_name = ?2 AND observed_state = 'stopped')
                AND NOT EXISTS (SELECT 1 FROM computer_upgrades
                                WHERE bot_id = ?1 AND state = 'started')",
        )
        .bind(bot)
        .bind(name)
        .fetch_one(&self.pool)
        .await?;
        Ok(idle && self.runtime.state(name).await? == Some(RuntimeState::Stopped))
    }

    pub(super) async fn holder_is_live(&self, holder: &str) -> Result<bool, sqlx::Error> {
        let Some((kind, id)) = holder.split_once(':') else {
            return Ok(false);
        };
        let Ok(id) = id.parse::<Uuid>() else {
            return Ok(false);
        };
        match kind {
            "turn" => {
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "SELECT EXISTS (SELECT 1 FROM turns WHERE id = ?1
                                AND status IN {ACTIVE_STATUSES})"
                )))
                .bind(id)
                .fetch_one(&self.pool)
                .await
            }
            "job" => {
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM guest_jobs WHERE id = ?1
                                    AND status IN ('starting', 'running', 'cancelling'))",
                )
                .bind(id)
                .fetch_one(&self.pool)
                .await
            }
            _ => Ok(false),
        }
    }

    /// Startup: record what the runtime reports without changing it. A
    /// recorded computer that is gone becomes `missing`, never recreated;
    /// an interrupted transition takes the runtime's actual state. Until
    /// this succeeds no computer is used, and maintenance retries it.
    pub async fn reconcile_startup(&self) -> Result<(), ComputerError> {
        let rows: Vec<(Uuid, String, Observed, i64)> = sqlx::query_as(
            "SELECT bot_id, runtime_name, observed_state, generation FROM bot_computers",
        )
        .fetch_all(&self.pool)
        .await?;
        let listed = match self.runtime.list().await {
            Ok(listed) => listed,
            Err(err) => {
                tracing::warn!(error = %err, "computer runtime inspection failed; retrying");
                return Ok(());
            }
        };
        for (bot, name, was, generation) in rows {
            let actual = listed.iter().find(|(n, _)| *n == name).map(|(_, s)| *s);
            let now = was.from_runtime(actual);
            let mut conn = self.pool.acquire().await?;
            let reconciled = Transition::Reconciled {
                was,
                generation,
                now,
            }
            .apply(&mut conn, bot)
            .await?;
            if reconciled.is_none() {
                tracing::info!(bot = %bot, "computer changed during startup inspection; left as is");
            } else if now != was {
                tracing::info!(bot = %bot, from = %was, to = %now, "computer state reconciled");
            }
        }
        self.clear_stranded_upgrades().await?;
        sqlx::query(
            "UPDATE computer_leases AS l SET generation = c.generation
             FROM bot_computers c
             WHERE c.bot_id = l.bot_id AND l.released_at IS NULL
               AND c.observed_state IN ('running', 'paused')",
        )
        .execute(&self.pool)
        .await?;
        self.inspected.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Maintenance loop until cancelled.
    pub async fn run(self: Arc<Self>, cancel: CancellationToken) {
        let orphans = {
            let manager = self.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                loop {
                    if let Err(err) = manager.end_orphaned_commands().await {
                        tracing::warn!(error = %err, "ending stopped foreground commands failed");
                    }
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    }
                }
            })
        };
        let _orphans = DropGuard::new(orphans, |task| task.abort());
        let reclaims = {
            let manager = self.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                // A pass reads the disk scan, so the first waits: a scan
                // taken before any computer starts would be kept a minute.
                let mut leftovers = Leftovers::default();
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                    }
                    if !leftovers.cleared()
                        && let Err(err) = manager.remove_disk_leftovers(&mut leftovers).await
                    {
                        tracing::warn!(error = %err, "removing disk leftovers failed");
                    }
                    if let Err(err) = manager.reclaim_disks().await {
                        tracing::warn!(error = %err, "reclaiming computer disks failed");
                    }
                }
            })
        };
        // Aborting drops a running reclaim, which stops it.
        let _reclaims = DropGuard::new(reclaims, |task| task.abort());
        loop {
            if let Err(err) = self.tick(&cancel).await {
                tracing::warn!(error = %err, "computer maintenance failed");
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
    }
}
