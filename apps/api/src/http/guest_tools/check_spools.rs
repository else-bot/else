//! Serves the `else-mcp` spool of every routine check job that runs, so a
//! check can make local shared MCP calls before its run has a turn. Each
//! spool is served until its run stops awaiting the check: the job ended,
//! the owner stopped the bot, or the routine was deleted, paused or lost its
//! check. At shutdown the
//! spools stay, with any waiting requests, for the next API to serve.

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
                    let (state, computers, stop) = (state.clone(), computers.clone(), stop.clone());
                    let task = serving.spawn(async move {
                        let Some(mut spool) = Spool::open(&computers, check.bot_id, Some(job))
                        else {
                            until_done(&state, &check).await;
                            return;
                        };
                        let done = async {
                            tokio::select! {
                                () = until_done(&state, &check) => true,
                                () = stop.cancelled() => false,
                            }
                        };
                        if !spool.serve(&state, &Caller::Check(&check), done).await {
                            spool.keep();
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
                    while serving.join_next().await.is_some() {}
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

/// Resolves once the check no longer acts for its run.
async fn until_done(state: &AppState, check: &RunningCheck) {
    loop {
        tokio::time::sleep(SCAN).await;
        if let Ok(false) = check.live(&state.db).await {
            return;
        }
    }
}
