//! Serves the `else-mcp` spool of every routine check job that runs, so a
//! check can make local shared MCP calls before its run has a turn. Each
//! spool is served until its run stops awaiting the check: the job ended,
//! the owner stopped the bot, or the routine was deleted.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::AppState;
use super::mcp_spool::{Caller, Spool};
use crate::db::routines::{self, RunningCheck};

/// How often running checks are listed, and each served one rechecked.
const SCAN: Duration = Duration::from_secs(1);

pub async fn run(state: Arc<AppState>, stop: CancellationToken) {
    let Some(computers) = state.computers.manager().cloned() else {
        return;
    };
    let mut serving = JoinSet::new();
    let mut served: HashMap<tokio::task::Id, Uuid> = HashMap::new();
    loop {
        match routines::running_checks(&state.db).await {
            Ok(checks) => {
                for check in checks {
                    if served.values().any(|job| *job == check.job_id) {
                        continue;
                    }
                    let job = check.job_id;
                    let (state, computers) = (state.clone(), computers.clone());
                    let task = serving.spawn(async move {
                        if let Some(spool) = Spool::open(&computers, check.bot_id, Some(job)) {
                            spool
                                .serve(&state, &Caller::Check(&check), until_done(&state, &check))
                                .await;
                        }
                    });
                    served.insert(task.id(), job);
                }
            }
            Err(error) => tracing::warn!(%error, "routine checks could not be listed"),
        }
        let deadline = tokio::time::sleep(SCAN);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = stop.cancelled() => {
                    serving.shutdown().await;
                    return;
                }
                Some(done) = serving.join_next_with_id() => {
                    let id = match done {
                        Ok((id, ())) => id,
                        Err(error) => error.id(),
                    };
                    served.remove(&id);
                }
                () = &mut deadline => break,
            }
        }
    }
}

/// Resolves once the check no longer acts for its run. A failed read keeps
/// the spool open; each call checks again before it is sent.
async fn until_done(state: &AppState, check: &RunningCheck) {
    loop {
        tokio::time::sleep(SCAN).await;
        if let Ok(false) = check.live(&state.db).await {
            return;
        }
    }
}
