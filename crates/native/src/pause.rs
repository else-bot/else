//! The strip shown while the server pauses work for a backup or an
//! update: what it says, with a countdown of the minutes left of a backup
//! the server estimated. Messages sent meanwhile wait and go when it ends.

use std::time::{Duration, Instant};

use else_wire::maintenance::{PauseReason, ServerPause};
use nsh_core::prelude::*;

use crate::session;

/// How often the countdown is redrawn.
const REFRESH: Duration = Duration::from_secs(15);

/// What the server is pausing work for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pause {
    #[default]
    Hidden,
    Backup {
        /// When the server expects the backup to end, on this machine's
        /// monotonic clock, so a skewed clock cannot shift it.
        ends: Option<Instant>,
    },
    /// An update, or a pause reason this app does not know yet.
    Notice(&'static str),
}

impl Pause {
    /// The pause the server reported at `now`, or none.
    pub fn of(pause: Option<&ServerPause>, now: Instant) -> Self {
        match pause {
            None => Self::Hidden,
            Some(pause) if pause.reason == PauseReason::Update => {
                Self::Notice("Updating else.bot · messages send when it's done")
            }
            Some(pause) if pause.reason == PauseReason::Other => {
                Self::Notice("Work is paused · messages send when it's done")
            }
            Some(pause) => Self::Backup {
                ends: pause
                    .expected_secs
                    .map(|expected| expected.saturating_sub(pause.elapsed_secs))
                    .filter(|left| *left > 0)
                    .map(|left| now + Duration::from_secs(left)),
            },
        }
    }

    /// What the strip says at `now`, or none while nothing is paused.
    pub fn text(self, now: Instant) -> Option<String> {
        match self {
            Self::Hidden => None,
            Self::Backup { ends } => Some(backup_text(
                ends.map(|end| end.saturating_duration_since(now)),
            )),
            Self::Notice(text) => Some(text.to_owned()),
        }
    }
}

fn backup_text(remaining: Option<Duration>) -> String {
    match remaining
        .map(|left| left.as_secs())
        .filter(|secs| *secs > 0)
    {
        Some(seconds) => format!(
            "Backing up · about {} min left · messages send when it's done",
            seconds.div_ceil(60)
        ),
        None => "Backing up · messages send when it's done".into(),
    }
}

/// The server's pause, live.
pub fn pause() -> Signal<Pause> {
    global::<Pause>()
}

/// Counts the countdown's redraws.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tick(u64);

fn tick() -> Signal<Tick> {
    global::<Tick>()
}

/// The server reported its pause, or that it ended. Under the server's
/// owner, the countdown redraws until the estimate runs out.
pub fn reported(server_pause: Option<&ServerPause>) {
    let now = Pause::of(server_pause, Instant::now());
    pause().set(now);
    if let Pause::Backup { ends: Some(ends) } = now {
        session::spawn_held(async move {
            while Instant::now() < ends && pause().get_untracked() == now {
                timer(REFRESH).await;
                tick().update(|Tick(n)| *n += 1);
            }
        });
    }
}

/// The strip above the composer while the server pauses work.
#[module]
pub struct ServerPauses;

#[module]
impl ServerPauses {
    /// What the strip says, live; none while nothing is paused.
    pub fn strip(_cx: &mut ModuleCx) -> Memo<Option<String>> {
        computed(|| {
            tick().get();
            pause().get().text(Instant::now())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn server_pause(reason: &str, expected: Option<u64>, elapsed: u64) -> ServerPause {
        serde_json::from_value(json!({
            "reason": reason, "started_at": null, "expected_secs": expected,
            "elapsed_secs": elapsed, "phase": null, "done": null, "total": null,
        }))
        .unwrap()
    }

    #[test]
    fn a_backup_counts_down_the_minutes_the_server_expects() {
        let now = Instant::now();
        let pause = Pause::of(Some(&server_pause("backup", Some(300), 120)), now);
        assert_eq!(
            pause.text(now).as_deref(),
            Some("Backing up · about 3 min left · messages send when it's done")
        );
        assert_eq!(
            pause.text(now + Duration::from_secs(150)).as_deref(),
            Some("Backing up · about 1 min left · messages send when it's done")
        );
        assert_eq!(
            pause.text(now + Duration::from_secs(181)).as_deref(),
            Some("Backing up · messages send when it's done")
        );
    }

    #[test]
    fn a_backup_past_or_without_its_estimate_says_no_time() {
        let now = Instant::now();
        for pause in [
            server_pause("backup", Some(60), 90),
            server_pause("backup", None, 0),
        ] {
            assert_eq!(
                Pause::of(Some(&pause), now).text(now).as_deref(),
                Some("Backing up · messages send when it's done")
            );
        }
    }

    #[test]
    fn updates_and_unknown_pauses_have_their_own_words_and_none_hides_it() {
        let now = Instant::now();
        assert_eq!(
            Pause::of(Some(&server_pause("update", None, 0)), now)
                .text(now)
                .as_deref(),
            Some("Updating else.bot · messages send when it's done")
        );
        assert_eq!(
            Pause::of(Some(&server_pause("migration", None, 0)), now)
                .text(now)
                .as_deref(),
            Some("Work is paused · messages send when it's done")
        );
        assert_eq!(Pause::of(None, now).text(now), None);
    }
}
