use super::{
    Busy, ComputerError, ComputerManager, DiskCapture, GUEST_CHECKPOINT, GUEST_PROJECT, Observed,
    ROOT_PROJECT, Reason, Row, RuntimeState,
};
use std::time::Duration;
use uuid::Uuid;

/// How a running computer is stopped before its disk is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shutdown {
    /// A desktop checkpoints Chromium in the guest first.
    Checkpoint,
    /// Stop without requiring the guest checkpoint, whose programs may not
    /// run on this host; the stop's own best-effort checkpoint may fail.
    HostOnly,
}

impl ComputerManager {
    /// Export a bot's computer disk for a backup, under its
    /// operation lock. An idle running or paused computer is stopped first
    /// through the normal stop (a desktop checkpoints Chromium); a stopped
    /// one, including an owner-stopped one, is exported without being
    /// started. A held or transitioning computer is `Busy`: the backup
    /// defers rather than capturing live work. The archive includes the
    /// computer's image unless it is one of `carried`, images another
    /// archive of the same set already holds; only a digest-pinned image can
    /// be shared, since computers created from one tag may run different
    /// images.
    pub async fn capture_disk(
        &self,
        bot_id: Uuid,
        archive: &std::path::Path,
        carried: &std::collections::HashSet<String>,
    ) -> Result<DiskCapture, ComputerError> {
        let _op = self.op(bot_id).await;
        let row = {
            let mut conn = self.pool.acquire().await?;
            Self::row(&mut conn, bot_id).await?
        };
        let Some(row) = row else {
            return Ok(DiskCapture::NoComputer);
        };
        let was_running = matches!(row.observed_state, Observed::Running | Observed::Paused);
        match row.observed_state {
            Observed::Absent => return Ok(DiskCapture::NoComputer),
            Observed::Missing => return Ok(DiskCapture::Missing),
            _ => {
                self.stop_for_disk(bot_id, &row, Shutdown::Checkpoint)
                    .await?
            }
        }
        let carries_image = !(super::pinned_image(&row.image) && carried.contains(&row.image));
        self.runtime
            .export_disk(&row.runtime_name, archive, carries_image)
            .await?;
        let project_mount = self
            .runtime
            .mounts(&row.runtime_name)
            .await?
            .into_iter()
            .find(|m| m.guest == GUEST_PROJECT || m.guest == ROOT_PROJECT);
        let (port, browser_checkpoint): (Option<i32>, Option<String>) = sqlx::query_as(
            "SELECT desktop_port, browser_checkpoint FROM bot_computers WHERE bot_id = ?1",
        )
        .bind(bot_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(DiskCapture::Exported {
            runtime_name: row.runtime_name,
            image: row.image,
            cpus: row.cpus as u32,
            memory_mib: row.memory_mib as u32,
            desired_state: row.desired_state,
            desktop_port: port.map(|p| p as u16),
            was_running,
            browser_checkpoint,
            project_mount,
            carries_image,
        })
    }

    pub(super) async fn stop_for_disk(
        &self,
        bot_id: Uuid,
        row: &Row,
        shutdown: Shutdown,
    ) -> Result<(), ComputerError> {
        match row.observed_state {
            Observed::Stopped => {}
            Observed::Running | Observed::Paused => {
                let leases: Vec<(Uuid, String)> = sqlx::query_as(
                    "SELECT id, holder FROM computer_leases
                     WHERE bot_id = ?1 AND released_at IS NULL",
                )
                .bind(bot_id)
                .fetch_all(&self.pool)
                .await?;
                let mut held = false;
                for (lease, holder) in leases {
                    let ended = matches!(
                        holder.split_once(':'),
                        Some(("turn" | "job", id)) if id.parse::<Uuid>().is_ok()
                    ) && !self.holder_is_live(&holder).await?;
                    if !ended {
                        held = true;
                        continue;
                    }
                    sqlx::query(
                        "UPDATE computer_leases SET released_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), end_reason = 'expired'
                         WHERE id = ?1 AND released_at IS NULL",
                    )
                    .bind(lease)
                    .execute(&self.pool)
                    .await?;
                }
                if held {
                    return Err(ComputerError::Busy(Busy::InUse));
                }
                if self.config.desktop && shutdown == Shutdown::Checkpoint {
                    if row.observed_state == Observed::Paused {
                        self.resume_held(bot_id, &row.runtime_name).await?;
                    }
                    let out = self
                        .runtime
                        .exec(
                            &row.runtime_name,
                            GUEST_CHECKPOINT,
                            &[],
                            Duration::from_secs(60),
                        )
                        .await?;
                    if out.status != Some(0) {
                        return Err(ComputerError::Busy(Busy::CheckpointFailed(
                            out.stderr.trim().chars().take(200).collect(),
                        )));
                    }
                }
                if !self.stop_held(bot_id, Reason::Backup).await? {
                    return Err(ComputerError::Busy(Busy::InUse));
                }
            }
            other => return Err(ComputerError::Busy(Busy::State(other))),
        }
        if self.runtime.state(&row.runtime_name).await? != Some(RuntimeState::Stopped) {
            return Err(ComputerError::Busy(Busy::NotStopped));
        }
        Ok(())
    }
}
