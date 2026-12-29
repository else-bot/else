//! Ephemeral in-memory tracking of slow in-flight tool calls per bot.
//!
//! Tool starts, progress heartbeats, and completions live only in memory:
//! they never write to SQLite and never append to `bot_events`. Subscribers
//! receive an update only when the publicly visible step changes (crossing
//! [`SHOW_AFTER`], going quiet past a provider's heartbeat deadline, resuming
//! from quiet, switching to another running parallel call, or clearing).

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use else_wire::turns::{ActiveStep, StepKind, TurnStep};
use tokio::sync::watch;
use tokio::time::Instant;
use uuid::Uuid;

use crate::actor::Actor;

/// How long a tool call must run before the chat names it.
pub const SHOW_AFTER: Duration = Duration::from_secs(30);

/// Per-bot live step feed shared between the scheduler, HTTP snapshots, and
/// WebSocket channels.
#[derive(Clone, Default)]
pub struct LiveSteps {
    bots: Actor<HashMap<Uuid, watch::Sender<Option<TurnStep>>>>,
}

impl LiveSteps {
    /// The bot's currently visible slow tool step, if any.
    pub async fn current(&self, bot_id: Uuid) -> Option<TurnStep> {
        self.bots
            .call(move |bots| bots.get(&bot_id).and_then(|tx| tx.borrow().clone()))
            .await
    }

    /// Watch changes to `bot_id`'s visible slow tool step.
    pub async fn subscribe(&self, bot_id: Uuid) -> watch::Receiver<Option<TurnStep>> {
        self.bots
            .call(move |bots| {
                bots.entry(bot_id)
                    .or_insert_with(|| watch::channel(None).0)
                    .subscribe()
            })
            .await
    }

    /// Publish `bot_id`'s visible slow tool step. Identical consecutive
    /// values wake no subscribers, and an idle bot with no subscribers drops
    /// its channel entry.
    pub async fn publish(&self, bot_id: Uuid, next: Option<TurnStep>) {
        self.bots
            .call(move |bots| {
                if next.is_none() {
                    if let Some(tx) = bots.get(&bot_id) {
                        tx.send_if_modified(|current| {
                            if current.is_none() {
                                false
                            } else {
                                *current = None;
                                true
                            }
                        });
                        if tx.receiver_count() == 0 {
                            bots.remove(&bot_id);
                        }
                    }
                    return;
                }
                let tx = bots.entry(bot_id).or_insert_with(|| watch::channel(None).0);
                tx.send_if_modified(|current| {
                    if *current == next {
                        false
                    } else {
                        *current = next;
                        true
                    }
                });
            })
            .await;
    }
}

struct RunningCall {
    id: String,
    kind: StepKind,
    started_at: Instant,
    started_utc: DateTime<Utc>,
    last_heard_at: Instant,
    last_heard_utc: DateTime<Utc>,
}

enum Phase {
    Idle,
    Pending {
        show_at: Instant,
    },
    Shown {
        step: ActiveStep,
        next_wake: Option<Instant>,
    },
}

/// Per-attempt state machine that decides when an active tool call crosses
/// [`SHOW_AFTER`], goes quiet past the provider's heartbeat deadline, or clears.
pub struct StepTracker {
    quiet_after: Option<Duration>,
    calls: Vec<RunningCall>,
    phase: Phase,
}

impl StepTracker {
    /// `quiet_after` is how long without progress before a running call is
    /// marked quiet; `None` for providers that do not send periodic heartbeats.
    pub fn new(quiet_after: Option<Duration>) -> Self {
        Self {
            quiet_after,
            calls: Vec::new(),
            phase: Phase::Idle,
        }
    }

    pub fn wake_at(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Idle => None,
            Phase::Pending { show_at } => Some(*show_at),
            Phase::Shown { next_wake, .. } => *next_wake,
        }
    }

    fn is_shown(&self) -> bool {
        matches!(self.phase, Phase::Shown { .. })
    }

    /// Record a started tool call. Duplicate IDs are ignored.
    pub fn start(
        &mut self,
        id: String,
        kind: StepKind,
        now: Instant,
        utc: DateTime<Utc>,
    ) -> Option<Option<ActiveStep>> {
        if self.calls.iter().any(|call| call.id == id) {
            return None;
        }
        self.calls.push(RunningCall {
            id,
            kind,
            started_at: now,
            started_utc: utc,
            last_heard_at: now,
            last_heard_utc: utc,
        });
        self.reconcile(now)
    }

    /// Record liveness (a heartbeat or output chunk) for a running call.
    /// Unknown IDs are ignored.
    pub fn progress(
        &mut self,
        id: &str,
        now: Instant,
        utc: DateTime<Utc>,
    ) -> Option<Option<ActiveStep>> {
        let call = self.calls.iter_mut().find(|call| call.id == id)?;
        call.last_heard_at = now;
        call.last_heard_utc = utc;
        self.reconcile(now)
    }

    /// Record that a running tool call returned. Unknown IDs are ignored.
    pub fn finish(&mut self, id: &str, now: Instant) -> Option<Option<ActiveStep>> {
        let pos = self.calls.iter().position(|call| call.id == id)?;
        self.calls.remove(pos);
        self.reconcile(now)
    }

    /// Advance timers at `now`. Returns `Some(...)` only when the visible
    /// step changed.
    pub fn on_timer(&mut self, now: Instant) -> Option<Option<ActiveStep>> {
        self.reconcile(now)
    }

    /// Clear every tracked call when the attempt ends.
    pub fn clear(&mut self) -> Option<Option<ActiveStep>> {
        self.calls.clear();
        let was_shown = self.is_shown();
        self.phase = Phase::Idle;
        was_shown.then_some(None)
    }

    fn is_quiet(&self, call: &RunningCall, now: Instant) -> bool {
        self.quiet_after
            .is_some_and(|after| now.saturating_duration_since(call.last_heard_at) >= after)
    }

    fn reconcile(&mut self, now: Instant) -> Option<Option<ActiveStep>> {
        let Some(oldest) = self.calls.first() else {
            let was_shown = self.is_shown();
            self.phase = Phase::Idle;
            return was_shown.then_some(None);
        };
        let eligible =
            |call: &&RunningCall| now.saturating_duration_since(call.started_at) >= SHOW_AFTER;
        // Prefer an active call over a quiet parallel call so a live tool is
        // never hidden behind a silent sibling.
        let shown_call = self
            .calls
            .iter()
            .filter(eligible)
            .find(|call| !self.is_quiet(call, now))
            .or_else(|| self.calls.iter().find(eligible));
        let Some(call) = shown_call else {
            let was_shown = self.is_shown();
            self.phase = Phase::Pending {
                show_at: oldest.started_at + SHOW_AFTER,
            };
            return was_shown.then_some(None);
        };
        let quiet = self.is_quiet(call, now);
        let next_step = ActiveStep {
            kind: call.kind,
            started_at: call.started_utc,
            quiet_since: quiet.then_some(call.last_heard_utc),
        };
        let next_wake = if !quiet {
            self.quiet_after.map(|after| call.last_heard_at + after)
        } else {
            self.calls
                .iter()
                .filter(|other| {
                    now.saturating_duration_since(other.started_at) < SHOW_AFTER
                        && !self.is_quiet(other, now)
                })
                .map(|other| other.started_at + SHOW_AFTER)
                .min()
        };
        let unchanged = matches!(
            &self.phase,
            Phase::Shown { step, .. } if *step == next_step
        );
        self.phase = Phase::Shown {
            step: next_step.clone(),
            next_wake,
        };
        (!unchanged).then_some(Some(next_step))
    }
}

/// Map an else.bot MCP tool name to its public [`StepKind`]. Never exposes
/// arguments, commands, or paths.
pub fn step_kind_for_elsebot(tool: &str) -> StepKind {
    match tool {
        "computer_run"
        | "computer_job_start"
        | "computer_job"
        | "computer_job_cancel"
        | "host_job_start"
        | "host_job"
        | "host_job_cancel"
        | "computer_watch_start"
        | "computer_watches"
        | "computer_watch_stop" => StepKind::Command,
        "computer_read_file" => StepKind::ReadFiles,
        "computer_write_file" => StepKind::EditFiles,
        "computer_browser"
        | "computer_screenshot"
        | "computer_input"
        | "computer_resize"
        | "computer_fetch" => StepKind::Browser,
        _ => StepKind::Tool,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEARTBEAT_QUIET: Option<Duration> = Some(Duration::from_secs(90));

    #[tokio::test(start_paused = true)]
    async fn short_calls_publish_nothing_and_heartbeats_do_not_rebroadcast() {
        let mut tracker = StepTracker::new(HEARTBEAT_QUIET);
        let t0 = Instant::now();
        let u0 = DateTime::from_timestamp(1_800_000_000, 0).unwrap();

        assert_eq!(tracker.progress("missing", t0, u0), None);
        assert_eq!(tracker.finish("missing", t0), None);

        assert_eq!(
            tracker.start("fast".into(), StepKind::ReadFiles, t0, u0),
            None
        );
        assert_eq!(tracker.wake_at(), Some(t0 + Duration::from_secs(30)));
        assert_eq!(tracker.finish("fast", t0 + Duration::from_secs(20)), None);
        assert_eq!(tracker.wake_at(), None);

        assert_eq!(
            tracker.start("slow".into(), StepKind::Command, t0, u0),
            None
        );
        assert_eq!(tracker.start("slow".into(), StepKind::Tool, t0, u0), None);

        let t30 = t0 + Duration::from_secs(30);
        assert_eq!(
            tracker.on_timer(t30),
            Some(Some(ActiveStep {
                kind: StepKind::Command,
                started_at: u0,
                quiet_since: None,
            }))
        );
        for secs in [30, 60, 90, 120, 150, 180, 210, 240] {
            let ti = t0 + Duration::from_secs(secs);
            let ui = u0 + chrono::Duration::seconds(secs as i64);
            assert_eq!(
                tracker.progress("slow", ti, ui),
                None,
                "heartbeat at {secs}s must not republish"
            );
            assert_eq!(tracker.wake_at(), Some(ti + Duration::from_secs(90)));
        }
        assert_eq!(
            tracker.finish("slow", t0 + Duration::from_secs(250)),
            Some(None)
        );
        assert_eq!(tracker.wake_at(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn silence_transitions_to_quiet_and_a_later_heartbeat_recovers() {
        let mut tracker = StepTracker::new(HEARTBEAT_QUIET);
        let t0 = Instant::now();
        let u0 = DateTime::from_timestamp(1_800_000_000, 0).unwrap();

        assert_eq!(tracker.start("c1".into(), StepKind::Command, t0, u0), None);
        let t30 = t0 + Duration::from_secs(30);
        let u30 = u0 + chrono::Duration::seconds(30);
        assert!(tracker.on_timer(t30).is_some());
        assert_eq!(tracker.progress("c1", t30, u30), None);

        let t120 = t0 + Duration::from_secs(120);
        assert_eq!(
            tracker.on_timer(t120),
            Some(Some(ActiveStep {
                kind: StepKind::Command,
                started_at: u0,
                quiet_since: Some(u30),
            }))
        );
        assert_eq!(
            tracker.wake_at(),
            None,
            "quiet state schedules no further wakes"
        );

        let t150 = t0 + Duration::from_secs(150);
        let u150 = u0 + chrono::Duration::seconds(150);
        assert_eq!(
            tracker.progress("c1", t150, u150),
            Some(Some(ActiveStep {
                kind: StepKind::Command,
                started_at: u0,
                quiet_since: None,
            }))
        );
        assert_eq!(tracker.wake_at(), Some(t150 + Duration::from_secs(90)));
    }

    #[tokio::test(start_paused = true)]
    async fn providers_without_heartbeats_never_mark_a_slow_call_quiet() {
        let mut tracker = StepTracker::new(None);
        let t0 = Instant::now();
        let u0 = DateTime::from_timestamp(1_800_000_000, 0).unwrap();

        assert_eq!(tracker.start("c1".into(), StepKind::Command, t0, u0), None);
        assert_eq!(
            tracker.on_timer(t0 + Duration::from_secs(30)),
            Some(Some(ActiveStep {
                kind: StepKind::Command,
                started_at: u0,
                quiet_since: None,
            }))
        );
        assert_eq!(tracker.wake_at(), None);
        assert_eq!(tracker.on_timer(t0 + Duration::from_secs(300)), None);
        assert_eq!(
            tracker.finish("c1", t0 + Duration::from_secs(310)),
            Some(None)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn parallel_calls_promote_a_live_sibling_over_a_quiet_or_finished_one() {
        let mut tracker = StepTracker::new(HEARTBEAT_QUIET);
        let t0 = Instant::now();
        let u0 = DateTime::from_timestamp(1_800_000_000, 0).unwrap();

        tracker.start("mcp".into(), StepKind::Tool, t0, u0);
        tracker.start("bash".into(), StepKind::Command, t0, u0);

        let t30 = t0 + Duration::from_secs(30);
        assert_eq!(
            tracker.on_timer(t30),
            Some(Some(ActiveStep {
                kind: StepKind::Tool,
                started_at: u0,
                quiet_since: None,
            }))
        );
        let t60 = t0 + Duration::from_secs(60);
        let u60 = u0 + chrono::Duration::seconds(60);
        assert_eq!(tracker.progress("bash", t60, u60), None);

        let t90 = t0 + Duration::from_secs(90);
        assert_eq!(
            tracker.on_timer(t90),
            Some(Some(ActiveStep {
                kind: StepKind::Command,
                started_at: u0,
                quiet_since: None,
            }))
        );
        assert_eq!(tracker.finish("mcp", t90), None);
        assert_eq!(
            tracker.finish("bash", t0 + Duration::from_secs(100)),
            Some(None)
        );

        tracker.start("stuck".into(), StepKind::Tool, t0, u0);
        assert!(tracker.on_timer(t30).is_some());
        assert_eq!(
            tracker.on_timer(t90),
            Some(Some(ActiveStep {
                kind: StepKind::Tool,
                started_at: u0,
                quiet_since: Some(u0),
            }))
        );
        let t100 = t0 + Duration::from_secs(100);
        let u100 = u0 + chrono::Duration::seconds(100);
        assert_eq!(
            tracker.start("fresh".into(), StepKind::Command, t100, u100),
            None
        );
        assert_eq!(tracker.wake_at(), Some(t100 + Duration::from_secs(30)));
        assert_eq!(
            tracker.on_timer(t100 + Duration::from_secs(30)),
            Some(Some(ActiveStep {
                kind: StepKind::Command,
                started_at: u100,
                quiet_since: None,
            }))
        );
    }

    #[tokio::test]
    async fn live_steps_deduplicates_identical_publishes_and_drops_idle_entries() {
        let steps = LiveSteps::default();
        let bot = Uuid::new_v4();
        let turn = Uuid::new_v4();
        let mut rx = steps.subscribe(bot).await;
        let step = TurnStep {
            turn_id: turn,
            step: ActiveStep {
                kind: StepKind::Command,
                started_at: DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
                quiet_since: None,
            },
        };
        steps.publish(bot, Some(step.clone())).await;
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), Some(step.clone()));
        assert_eq!(steps.current(bot).await, Some(step.clone()));

        steps.publish(bot, Some(step)).await;
        assert!(!rx.has_changed().unwrap());

        steps.publish(bot, None).await;
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), None);
        drop(rx);
        steps.publish(bot, None).await;
        assert_eq!(steps.bots.call(|bots| bots.len()).await, 0);
    }
}
