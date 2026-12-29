//! Shared, rate-limited publisher for the `bots` WebSocket channel.
//!
//! All clients subscribed to `bots` share one `bots::list` query and one
//! serialized snapshot. When nobody is subscribed, or when a commit does not
//! bump `bot_list_state.version`, `bots::list` does not run.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::SqlitePool;
use tokio::sync::{Notify, broadcast, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::bots;
use crate::events::EventHub;

/// Minimum interval between consecutive `bots::list` queries under bursty writes.
const MIN_REFRESH: Duration = Duration::from_millis(200);
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub(crate) struct BotsFeed {
    tx: watch::Sender<Option<Arc<Value>>>,
    sub_wake: Arc<Notify>,
}

impl BotsFeed {
    /// Build a feed and return the background task that drives it until `stop`.
    pub(crate) fn new(
        pool: SqlitePool,
        events: &EventHub,
        stop: CancellationToken,
    ) -> (Self, impl std::future::Future<Output = ()> + Send + 'static) {
        let (tx, _) = watch::channel(None);
        let sub_wake = Arc::new(Notify::new());
        let feed = Self {
            tx: tx.clone(),
            sub_wake: sub_wake.clone(),
        };
        let rx = events.subscribe();
        let task = async move {
            let version_pool = pool.clone();
            let list_pool = pool;
            run_loop(
                tx,
                sub_wake,
                rx,
                stop,
                move || {
                    let pool = version_pool.clone();
                    async move { bots::list_version(&pool).await }
                },
                move || {
                    let pool = list_pool.clone();
                    async move {
                        let listing = bots::list(&pool, true).await?;
                        Ok(json!(else_wire::bots::BotList::from(&listing)))
                    }
                },
            )
            .await;
        };
        (feed, task)
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Option<Arc<Value>>> {
        let rx = self.tx.subscribe();
        self.sub_wake.notify_one();
        rx
    }
}

enum Step<T> {
    Done(T),
    Cancelled,
    Failed,
}

async fn guarded<T>(
    stop: &CancellationToken,
    fut: impl std::future::Future<Output = Result<T, sqlx::Error>>,
) -> Step<T> {
    tokio::select! {
        _ = stop.cancelled() => Step::Cancelled,
        result = tokio::time::timeout(QUERY_TIMEOUT, fut) => match result {
            Ok(Ok(value)) => Step::Done(value),
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "bots feed database read failed");
                Step::Failed
            }
            Err(_) => {
                tracing::warn!("bots feed database read timed out");
                Step::Failed
            }
        },
    }
}

async fn run_loop<V, L>(
    tx: watch::Sender<Option<Arc<Value>>>,
    sub_wake: Arc<Notify>,
    mut events: broadcast::Receiver<Uuid>,
    stop: CancellationToken,
    mut read_version: V,
    mut load_list: L,
) where
    V: AsyncFnMut() -> Result<i64, sqlx::Error>,
    L: AsyncFnMut() -> Result<Value, sqlx::Error>,
{
    let mut fetched_version: Option<i64> = None;
    let mut last_refresh: Option<Instant> = None;
    loop {
        if tx.receiver_count() == 0 {
            if fetched_version.is_some() {
                tx.send_replace(None);
                fetched_version = None;
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = sub_wake.notified() => continue,
            }
        }

        let version = match guarded(&stop, read_version()).await {
            Step::Done(version) => version,
            Step::Cancelled => return,
            Step::Failed => {
                tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = tokio::time::sleep(RETRY_DELAY) => continue,
                }
            }
        };

        if fetched_version != Some(version) {
            if let Some(last) = last_refresh
                && let Some(remaining) = MIN_REFRESH.checked_sub(last.elapsed())
                && !remaining.is_zero()
            {
                let sleep = tokio::time::sleep(remaining);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        _ = &mut sleep => break,
                        received = events.recv() => {
                            if matches!(received, Err(broadcast::error::RecvError::Closed)) {
                                return;
                            }
                        }
                    }
                }
                if tx.receiver_count() == 0 {
                    continue;
                }
            }
            let current_version = match guarded(&stop, read_version()).await {
                Step::Done(version) => version,
                Step::Cancelled => return,
                Step::Failed => {
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep(RETRY_DELAY) => continue,
                    }
                }
            };
            match guarded(&stop, load_list()).await {
                Step::Done(data) => {
                    fetched_version = Some(current_version);
                    last_refresh = Some(Instant::now());
                    let data = Arc::new(data);
                    tx.send_if_modified(|current| {
                        if current.as_ref() == Some(&data) {
                            false
                        } else {
                            *current = Some(data);
                            true
                        }
                    });
                    continue;
                }
                Step::Cancelled => return,
                Step::Failed => {
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep(RETRY_DELAY) => continue,
                    }
                }
            }
        }

        tokio::select! {
            _ = stop.cancelled() => return,
            _ = sub_wake.notified() => {}
            received = events.recv() => match received {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn shares_one_query_skips_unrelated_commits_and_rate_limits_bursts() {
        let (tx, _) = watch::channel(None);
        let sub_wake = Arc::new(Notify::new());
        let (events_tx, events_rx) = broadcast::channel(64);
        let stop = CancellationToken::new();

        let version = Arc::new(AtomicI64::new(1));
        let version_reads = Arc::new(AtomicUsize::new(0));
        let list_loads = Arc::new(AtomicUsize::new(0));

        let v_read = version.clone();
        let v_load = version.clone();
        let vr = version_reads.clone();
        let ll = list_loads.clone();
        let task = tokio::spawn(run_loop(
            tx.clone(),
            sub_wake.clone(),
            events_rx,
            stop.clone(),
            move || {
                let v = v_read.clone();
                let vr = vr.clone();
                async move {
                    vr.fetch_add(1, Ordering::SeqCst);
                    Ok(v.load(Ordering::SeqCst))
                }
            },
            move || {
                let v = v_load.clone();
                let ll = ll.clone();
                async move {
                    ll.fetch_add(1, Ordering::SeqCst);
                    Ok(json!({ "v": v.load(Ordering::SeqCst) }))
                }
            },
        ));

        // No subscribers: commits do nothing.
        let _ = events_tx.send(Uuid::nil());
        tokio::time::advance(Duration::from_secs(5)).await;
        tokio::task::yield_now().await;
        assert_eq!(list_loads.load(Ordering::SeqCst), 0);
        assert_eq!(version_reads.load(Ordering::SeqCst), 0);

        // Two subscribers share one load.
        let mut s1 = tx.subscribe();
        let mut s2 = tx.subscribe();
        sub_wake.notify_one();
        s1.changed().await.unwrap();
        s2.changed().await.unwrap();
        assert_eq!(*s1.borrow().as_ref().unwrap().as_ref(), json!({ "v": 1 }));
        assert_eq!(*s2.borrow().as_ref().unwrap().as_ref(), json!({ "v": 1 }));
        assert_eq!(list_loads.load(Ordering::SeqCst), 1);

        // Idle for 10 seconds: zero extra loads or version checks.
        let reads_before_idle = version_reads.load(Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::task::yield_now().await;
        assert_eq!(list_loads.load(Ordering::SeqCst), 1);
        assert_eq!(version_reads.load(Ordering::SeqCst), reads_before_idle);

        // Unrelated commits (version unchanged): zero list loads.
        for _ in 0..5 {
            let _ = events_tx.send(Uuid::nil());
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(list_loads.load(Ordering::SeqCst), 1);

        // Burst of 5 relevant commits within 50ms: first fires immediately,
        // remaining 4 coalesce into one refresh after MIN_REFRESH.
        version.store(2, Ordering::SeqCst);
        let _ = events_tx.send(Uuid::nil());
        s1.changed().await.unwrap();
        s2.changed().await.unwrap();
        assert_eq!(*s1.borrow().as_ref().unwrap().as_ref(), json!({ "v": 2 }));
        assert_eq!(list_loads.load(Ordering::SeqCst), 2);

        for next in 3..=6 {
            version.store(next, Ordering::SeqCst);
            let _ = events_tx.send(Uuid::nil());
            tokio::time::advance(Duration::from_millis(10)).await;
        }
        assert_eq!(
            list_loads.load(Ordering::SeqCst),
            2,
            "rate-limited during MIN_REFRESH window"
        );
        tokio::time::advance(MIN_REFRESH).await;
        s1.changed().await.unwrap();
        s2.changed().await.unwrap();
        assert_eq!(*s1.borrow().as_ref().unwrap().as_ref(), json!({ "v": 6 }));
        assert_eq!(*s2.borrow().as_ref().unwrap().as_ref(), json!({ "v": 6 }));
        assert_eq!(list_loads.load(Ordering::SeqCst), 3);

        stop.cancel();
        task.await.unwrap();
    }
}
