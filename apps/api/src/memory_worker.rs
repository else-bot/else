//! The memory compactor: one loop inside the API that builds tree nodes.
//!
//! It copies an original that fits a node and joins two children that fit
//! together. Anything longer is summarized by a no-tools provider attempt
//! when one is configured. A summary runs as its own task, so copies and
//! joins for every bot keep progressing meanwhile; it takes a provider slot
//! per attempt, only while no turn could take that slot, and releases it
//! between attempts. A provider that cannot summarize at all (its CLI is
//! missing, it is signed out or out of quota) or a scheduler with no free
//! slot parks every summary at once: jobs wait for the park to end, and only
//! then does one summary check the provider again. Without a provider the
//! job waits with an explicit reason and the originals stay complete and
//! traversable. No text is ever truncated to make it fit.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::actor::Actor;

use async_trait::async_trait;
use serde_json::json;
use sqlx::SqlitePool;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::app::memory_tree::{self, Build};
use crate::app::providers::Profile;
use crate::db::memory_tree::{self as store, Completion, Counted, Job, Wait};
use crate::scheduler::Scheduler;

const LEASE: Duration = Duration::from_secs(20 * 60);
const BATCH_LIMIT: Duration = Duration::from_secs(12 * 60);
const SUMMARY_ATTEMPTS: usize = 5;
const NO_SUMMARIZER_RETRY: Duration = Duration::from_secs(10 * 60);
const CAPACITY_RETRY: Duration = Duration::from_secs(20);
const IDLE: Duration = Duration::from_millis(500);

/// Why one summary attempt produced no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryError {
    /// The provider cannot summarize anything now: its CLI is missing, it
    /// is signed out or out of quota, or the saved profile no longer
    /// applies. Every summary parks.
    Unavailable(String),
    /// The attempt ran past its deadline.
    Deadline,
    /// This attempt failed, for the reason given.
    Failed(String),
}

impl std::fmt::Display for SummaryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(reason) | Self::Failed(reason) => f.write_str(reason),
            Self::Deadline => f.write_str("the summary exceeded its deadline"),
        }
    }
}

/// A provider that can summarize with no tools at all.
#[async_trait]
pub trait Summarizer: Send + Sync {
    fn id(&self) -> &'static str;
    /// What the provider last reported, without checking again.
    fn available(&self) -> bool;
    /// Check the provider again, as its readiness probe does.
    async fn recheck(&self) -> Result<(), String>;
    /// `profile` with its quickest setting, for a range whose last attempt
    /// ran past its deadline.
    fn quicker(&self, profile: &Profile) -> Profile;
    /// One attempt; `patient` gives it a longer deadline. Cancellation stops
    /// it and reaps its process.
    async fn summarize(
        &self,
        bot_id: Uuid,
        profile: &Profile,
        prompt: &str,
        patient: bool,
        cancel: &CancellationToken,
    ) -> Result<String, SummaryError>;
}

/// Outcome of one step, for tests and logs.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Idle,
    Built,
    Deferred,
    Stale,
    /// A summary task started for this job.
    Summarizing,
    /// A finished summary task released the jobs it held back.
    Settled,
}

enum Summaries {
    Off,
    On {
        summarizer: Arc<dyn Summarizer>,
        scheduler: Arc<Scheduler>,
    },
}

/// Every summary waits until `until`, for `reason`.
#[derive(Debug, Clone)]
struct Park {
    until: Instant,
    reason: Wait,
    error: Option<String>,
    /// Parks in a row for an unavailable provider, which set the backoff.
    unavailable: i32,
}

/// The compactor's one summary at a time.
#[derive(Default)]
enum Slot {
    #[default]
    Idle,
    Running(JoinHandle<Ended>),
    Parked(Park),
}

impl Slot {
    /// Take a finished task's result and release the jobs it held back;
    /// with `wait`, wait for a running one. Jobs deferred while it ran were
    /// deferred inside this actor, so none misses the release.
    async fn settle(&mut self, pool: &SqlitePool, wait: bool) -> bool {
        let Slot::Running(handle) = self else {
            return false;
        };
        if !wait && !handle.is_finished() {
            return false;
        }
        let ended = handle.await.unwrap_or(Ended::Failed);
        let wake: &[Wait] = match &ended {
            Ended::Built => &[
                Wait::WaitingForSummary,
                Wait::WaitingForCapacity,
                Wait::SummaryUnavailable,
            ],
            Ended::Failed => &[Wait::WaitingForSummary],
            Ended::Parked(_) | Ended::Stopped => &[],
        };
        if !wake.is_empty()
            && let Err(err) = store::wake(pool, wake).await
        {
            tracing::warn!(error = %err, "waking memory jobs failed");
        }
        *self = match ended {
            Ended::Parked(park) => {
                if park.reason == Wait::SummaryUnavailable
                    && let Err(err) = store::hold_waiting(
                        pool,
                        park.reason,
                        park.error.as_deref().unwrap_or_default(),
                        park.until.saturating_duration_since(Instant::now()),
                    )
                    .await
                {
                    tracing::warn!(error = %err, "holding memory jobs failed");
                }
                Slot::Parked(park)
            }
            _ => Slot::Idle,
        };
        true
    }

    /// Start `task` unless a summary runs or a park holds; then the job is
    /// deferred until either ends.
    async fn start(
        &mut self,
        pool: &SqlitePool,
        mut task: SummaryTask,
        available: bool,
    ) -> Result<Step, sqlx::Error> {
        self.settle(pool, false).await;
        let (reason, error, retry) = match self {
            Slot::Running(_) => (Wait::WaitingForSummary, None, NO_SUMMARIZER_RETRY),
            Slot::Parked(park) if park.until > Instant::now() => {
                (park.reason, park.error.clone(), park.until - Instant::now())
            }
            Slot::Parked(park) => {
                task.probe = !available || park.reason == Wait::SummaryUnavailable;
                task.unavailable = park.unavailable;
                *self = Slot::Running(tokio::spawn(task.run_to_end()));
                return Ok(Step::Summarizing);
            }
            Slot::Idle => {
                task.probe = !available;
                *self = Slot::Running(tokio::spawn(task.run_to_end()));
                return Ok(Step::Summarizing);
            }
        };
        let release = store::defer(pool, &task.job, reason, error.as_deref(), retry).await?;
        Ok(deferred(release))
    }
}

pub struct Compactor {
    pool: SqlitePool,
    summaries: Summaries,
    slot: Actor<Slot>,
    gate: Option<Arc<crate::maintenance::Gate>>,
}

impl Compactor {
    /// Admit each step through a backup's maintenance gate.
    pub fn with_gate(mut self, gate: Arc<crate::maintenance::Gate>) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Copies and joins only.
    pub fn deterministic(pool: SqlitePool) -> Self {
        Self {
            pool,
            summaries: Summaries::Off,
            slot: Actor::default(),
            gate: None,
        }
    }

    /// With model summaries that take provider slots from `scheduler`.
    pub fn with_summaries(
        pool: SqlitePool,
        summarizer: Arc<dyn Summarizer>,
        scheduler: Arc<Scheduler>,
    ) -> Self {
        Self {
            summaries: Summaries::On {
                summarizer,
                scheduler,
            },
            ..Self::deterministic(pool)
        }
    }

    async fn summary_pending(&self) -> bool {
        self.slot
            .call(|slot| matches!(slot, Slot::Running(_)))
            .await
    }

    /// Wait for the summary task, if one runs.
    pub async fn settle(&self) {
        let pool = self.pool.clone();
        self.slot
            .call_async(move |slot| Box::pin(async move { slot.settle(&pool, true).await }))
            .await;
    }

    /// Release what a finished summary task held back. True when one had
    /// finished.
    async fn reap(&self) -> bool {
        let pool = self.pool.clone();
        self.slot
            .call_async(move |slot| Box::pin(async move { slot.settle(&pool, false).await }))
            .await
    }

    /// Claim and process one job. A summary started here stops when `cancel`
    /// fires; once it has fired, the job is deferred instead.
    pub async fn step(&self, cancel: &CancellationToken) -> Result<Step, sqlx::Error> {
        let pool = &self.pool;
        let Some(job) = store::claim(pool, LEASE).await? else {
            if self.reap().await {
                return Ok(Step::Settled);
            }
            if store::advance(pool).await? {
                return Ok(Step::Built);
            }
            return Ok(Step::Idle);
        };
        let Some(prepared) = store::prepare(pool, &job).await? else {
            return Ok(deferred(
                store::defer(pool, &job, Wait::MissingInput, None, NO_SUMMARIZER_RETRY).await?,
            ));
        };
        let audit = json!({
            "recipe": job.recipe,
            "sources": prepared.sources,
            "claim": job.attempts,
        });
        match prepared.build {
            Build::Exact { method, body } => {
                match store::complete(pool, &job, method, &body, &prepared.input_hash, audit)
                    .await?
                {
                    Completion::Done => Ok(Step::Built),
                    Completion::Stale => Ok(Step::Stale),
                }
            }
            Build::NeedsSummary { input } => {
                let Summaries::On {
                    summarizer,
                    scheduler,
                } = &self.summaries
                else {
                    let reason = format!(
                        "{} bytes exceed the {}-byte node limit and no summary provider is available",
                        input.len(),
                        job.recipe.node_bytes
                    );
                    return Ok(deferred(
                        store::defer(
                            pool,
                            &job,
                            Wait::SummaryUnavailable,
                            Some(&reason),
                            NO_SUMMARIZER_RETRY,
                        )
                        .await?,
                    ));
                };
                if cancel.is_cancelled() {
                    return Ok(deferred(
                        store::defer(
                            pool,
                            &job,
                            Wait::WaitingForSummary,
                            None,
                            NO_SUMMARIZER_RETRY,
                        )
                        .await?,
                    ));
                }
                let task = SummaryTask {
                    pool: pool.clone(),
                    summarizer: summarizer.clone(),
                    scheduler: scheduler.clone(),
                    cancel: cancel.clone(),
                    job: job.clone(),
                    input,
                    input_hash: prepared.input_hash,
                    audit,
                    probe: false,
                    unavailable: 0,
                };
                let available = summarizer.available();
                let pool = pool.clone();
                self.slot
                    .call_async(move |slot| {
                        Box::pin(async move { slot.start(&pool, task, available).await })
                    })
                    .await
            }
        }
    }

    /// Process every job that is available now, waiting for summaries
    /// (fixture API).
    pub async fn drain(&self) -> Result<usize, sqlx::Error> {
        let never = CancellationToken::new();
        let mut done = 0;
        for _ in 0..1_000_000 {
            match self.step(&never).await? {
                Step::Idle if self.summary_pending().await => self.settle().await,
                Step::Idle => break,
                _ => done += 1,
            }
        }
        Ok(done)
    }

    /// Run until cancelled; a running summary is stopped and awaited.
    /// Errors are logged and retried after a pause.
    pub async fn run(self, cancel: CancellationToken) {
        loop {
            let admission = match &self.gate {
                Some(gate) => match gate.enter() {
                    Some(admission) => Some(admission),
                    None => {
                        tokio::select! {
                            _ = cancel.cancelled() => break,
                            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                        }
                        continue;
                    }
                },
                None => None,
            };
            let step = self.step(&cancel).await;
            drop(admission);
            let pause = match step {
                Ok(Step::Idle) => IDLE,
                Ok(_) => Duration::ZERO,
                Err(err) => {
                    tracing::warn!(error = %err, "memory compactor step failed");
                    Duration::from_secs(5)
                }
            };
            if cancel.is_cancelled() {
                break;
            }
            if pause.is_zero() {
                continue;
            }
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(pause) => {}
            }
        }
        self.settle().await;
    }
}

/// How a summary task ended.
enum Ended {
    Built,
    /// This range failed or went stale; other ranges may still succeed.
    Failed,
    Parked(Park),
    Stopped,
}

struct SummaryTask {
    pool: SqlitePool,
    summarizer: Arc<dyn Summarizer>,
    scheduler: Arc<Scheduler>,
    cancel: CancellationToken,
    job: Job,
    input: String,
    input_hash: Vec<u8>,
    audit: serde_json::Value,
    /// Check the provider again before any attempt.
    probe: bool,
    /// [`Park::unavailable`] of the park this task follows.
    unavailable: i32,
}

impl SummaryTask {
    async fn run_to_end(self) -> Ended {
        self.run().await.unwrap_or_else(|err| {
            tracing::warn!(error = %err, "memory summary task failed");
            Ended::Failed
        })
    }

    async fn release(
        &self,
        reason: Wait,
        error: Option<&str>,
        retry: Duration,
        counted: Counted,
    ) -> Result<(), sqlx::Error> {
        store::defer_counting(&self.pool, &self.job, reason, error, retry, counted).await?;
        Ok(())
    }

    /// This range failed: back off on it alone.
    async fn fail(&self, reason: Wait, error: &str) -> Result<Ended, sqlx::Error> {
        let failures = store::failures(&self.pool, &self.job).await? + 1;
        let counted = if reason == Wait::SummaryDeadline {
            Counted::Deadline
        } else {
            Counted::Failure
        };
        self.release(reason, Some(error), backoff(failures), counted)
            .await?;
        Ok(Ended::Failed)
    }

    /// The provider cannot summarize: park every summary, backing off. The
    /// park holds even if this job's release fails.
    async fn unavailable(&self, error: &str) -> Result<Ended, sqlx::Error> {
        let unavailable = self.unavailable + 1;
        let retry = backoff(unavailable);
        tracing::warn!(%error, retry_in = ?retry, "memory summaries parked: the provider is unavailable");
        if let Err(err) = self
            .release(
                Wait::SummaryUnavailable,
                Some(error),
                retry,
                Counted::Nothing,
            )
            .await
        {
            tracing::warn!(error = %err, "releasing a parked memory job failed");
        }
        Ok(Ended::Parked(Park {
            until: Instant::now() + retry,
            reason: Wait::SummaryUnavailable,
            error: Some(error.to_owned()),
            unavailable,
        }))
    }

    /// No provider slot is free: park every summary briefly.
    async fn no_capacity(&self) -> Result<Ended, sqlx::Error> {
        self.release(
            Wait::WaitingForCapacity,
            None,
            CAPACITY_RETRY,
            Counted::Nothing,
        )
        .await?;
        Ok(Ended::Parked(Park {
            until: Instant::now() + CAPACITY_RETRY,
            reason: Wait::WaitingForCapacity,
            error: None,
            unavailable: self.unavailable,
        }))
    }

    async fn stopped(&self) -> Result<Ended, sqlx::Error> {
        self.release(
            Wait::WaitingForCapacity,
            Some("the API is stopping"),
            CAPACITY_RETRY,
            Counted::Nothing,
        )
        .await?;
        Ok(Ended::Stopped)
    }

    async fn run(mut self) -> Result<Ended, sqlx::Error> {
        let pool = self.pool.clone();
        let job = self.job.clone();
        if self.probe
            && let Err(reason) = self.summarizer.recheck().await
        {
            return self.unavailable(&reason).await;
        }
        let Some(saved) = crate::db::profiles::get(&pool, self.summarizer.id()).await? else {
            return self.unavailable("no saved profile").await;
        };
        let mut profile = saved.profile();
        if job.deadlines > 0 {
            profile = self.summarizer.quicker(&profile);
        }
        // After a second deadline the earlier memory is left out and the
        // attempt gets a longer deadline, so it is never the same request.
        let patient = job.deadlines > 1;
        let context_budget = if patient { 0 } else { job.recipe.context_low };
        let (revision, context) = store::context_before(
            &pool,
            job.bot_id,
            job.generation,
            job.node.start,
            context_budget,
        )
        .await?;
        let context_text = memory_tree::render(
            &context
                .iter()
                .map(|(n, b)| (*n, b.as_str()))
                .collect::<Vec<_>>(),
        );
        let started = Instant::now();
        let mut sizes = Vec::new();
        let mut previous = None;
        for _ in 0..SUMMARY_ATTEMPTS {
            if self.cancel.is_cancelled() {
                return self.stopped().await;
            }
            if started.elapsed() > BATCH_LIMIT {
                break;
            }
            let permit = if crate::db::turns::any_claimable(&pool).await? {
                None
            } else {
                self.scheduler.try_begin_summary()
            };
            let Some(permit) = permit else {
                return self.no_capacity().await;
            };
            let prompt = memory_tree::summary_prompt(
                job.node,
                &self.input,
                &context_text,
                job.recipe.node_bytes,
                previous,
            );
            let result = self
                .summarizer
                .summarize(job.bot_id, &profile, &prompt, patient, &self.cancel)
                .await;
            drop(permit);
            match result {
                Ok(text) if !text.is_empty() && text.len() <= job.recipe.node_bytes => {
                    sizes.push(text.len());
                    self.audit["model"] = json!({
                        "provider": self.summarizer.id(),
                        "model": profile.model,
                        "reasoning_effort": profile.reasoning_effort,
                        "service_tier": profile.service_tier,
                        "profile_revision": saved.revision,
                        "prompt_version": crate::providers::prompt::SUMMARY_PROMPT_VERSION,
                        "attempt_bytes": sizes,
                        "output_bytes": text.len(),
                        "input_bytes": self.input.len(),
                    });
                    self.audit["context"] = json!({
                        "view_revision": revision,
                        "nodes": context.iter().map(|(n, _)| json!([n.start, n.span])).collect::<Vec<_>>(),
                        "bytes": context_text.len(),
                    });
                    let completion = store::complete(
                        &pool,
                        &job,
                        "model",
                        &text,
                        &self.input_hash,
                        self.audit.clone(),
                    )
                    .await?;
                    return Ok(match completion {
                        Completion::Done => Ended::Built,
                        Completion::Stale => Ended::Failed,
                    });
                }
                Ok(text) => {
                    sizes.push(text.len());
                    previous = Some(text.len());
                }
                Err(_) if self.cancel.is_cancelled() => return self.stopped().await,
                Err(SummaryError::Unavailable(error)) => return self.unavailable(&error).await,
                Err(error) => {
                    tracing::warn!(bot = %job.bot_id, node = ?job.node, effort = %profile.reasoning_effort, %error, "memory summary failed");
                    let reason = match error {
                        SummaryError::Deadline => Wait::SummaryDeadline,
                        _ => Wait::SummaryFailed,
                    };
                    let error = format!("{error} (reasoning effort {})", profile.reasoning_effort);
                    return self.fail(reason, &error).await;
                }
            }
        }
        let reason = format!(
            "{} attempts over the {}-byte limit: {sizes:?} bytes",
            sizes.len(),
            job.recipe.node_bytes
        );
        self.fail(Wait::SummaryOversized, &reason).await
    }
}

fn deferred(release: Completion) -> Step {
    match release {
        Completion::Done => Step::Deferred,
        Completion::Stale => Step::Stale,
    }
}

/// Bounded exponential backoff after provider failures: 1 minute doubling
/// to 1 hour.
pub fn backoff(failures: i32) -> Duration {
    let minutes = 1u64 << (failures.clamp(1, 7) - 1);
    Duration::from_secs(60 * minutes.min(60))
}
