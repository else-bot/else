//! Native sessions a CLI opens during the turn. Its home records each one
//! once the CLI has opened it, so a later turn resumes only a session the
//! CLI really holds: an attempt that never got that far leaves nothing to
//! resume, and a record that could not be written retires the session.

use std::fs;
use std::path::{Path, PathBuf};

use super::attempt::{Event, Protocol, StopCause, Violation};
use super::files::replace_private;
use crate::app::providers::TurnOutcome;

/// A protocol whose CLI opens the session it runs in.
pub trait Opens: Protocol {
    /// What to record once the CLI has opened its session: the
    /// conversation it chose, or "" when the native ID alone names it.
    fn opened(&self) -> Option<&str>;

    /// Clean up the bot's `home` however the attempt ends, including a
    /// launch that never started or a turn that was dropped.
    fn release(&mut self, home: &Path) {
        let _ = home;
    }
}

/// `P`, recording the session its CLI opens under `home`.
pub struct Recording<P: Opens> {
    inner: P,
    home: PathBuf,
    native_id: String,
    state: State,
}

/// Whether the session the CLI opened is recorded for the next turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Saved,
    /// The record could not be written, so the session cannot resume.
    Failed,
}

impl<P: Opens> Recording<P> {
    pub fn new(inner: P, home: &Path, native_id: &str) -> Self {
        Self {
            inner,
            home: home.to_owned(),
            native_id: native_id.to_owned(),
            state: State::Pending,
        }
    }
}

impl<P: Opens> Drop for Recording<P> {
    fn drop(&mut self) {
        self.inner.release(&self.home);
    }
}

impl<P: Opens> Protocol for Recording<P> {
    type Message = P::Message;
    type Terminal = P::Terminal;
    const STEERS_MID_TURN: bool = P::STEERS_MID_TURN;

    fn on(&mut self, message: &P::Message) -> Result<Vec<Event<P::Terminal>>, Violation> {
        let events = self.inner.on(message)?;
        if self.state == State::Pending
            && let Some(opened) = self.inner.opened()
        {
            self.state = match record(&self.home, &self.native_id, opened) {
                Ok(()) => State::Saved,
                Err(err) => {
                    tracing::warn!(%err, "could not record the session the CLI opened");
                    State::Failed
                }
            };
        }
        Ok(events)
    }

    fn outcome(
        &self,
        terminal: P::Terminal,
        stopping: Option<StopCause>,
        accepted: bool,
    ) -> TurnOutcome {
        self.inner.outcome(terminal, stopping, accepted)
    }

    fn resumable(&self, outcome: &TurnOutcome) -> bool {
        self.state == State::Saved && self.inner.resumable(outcome)
    }
}

/// Where native session `id`, a UUID, is recorded.
fn file(home: &Path, id: &str) -> Option<PathBuf> {
    uuid::Uuid::parse_str(id).ok()?;
    Some(home.join("sessions").join(id))
}

/// Record that the CLI opened native session `id` as `opened`.
pub fn record(home: &Path, id: &str, opened: &str) -> std::io::Result<()> {
    let file = file(home, id).ok_or_else(|| std::io::Error::other("bad session ID"))?;
    let dir = file.parent().expect("a session file has a directory");
    fs::create_dir_all(dir)?;
    replace_private(dir, id, opened.as_bytes())
}

/// What was recorded for native session `id`, once its CLI opened it.
pub fn recorded(home: &Path, id: &str) -> Option<String> {
    fs::read_to_string(file(home, id)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens its session on the first message.
    struct Opener(Option<&'static str>);

    impl Protocol for Opener {
        type Message = &'static str;
        type Terminal = ();

        fn on(&mut self, message: &&'static str) -> Result<Vec<Event<()>>, Violation> {
            self.0 = Some(message);
            Ok(Vec::new())
        }

        fn outcome(&self, (): (), _: Option<StopCause>, _: bool) -> TurnOutcome {
            TurnOutcome::Completed
        }
    }

    impl Opens for Opener {
        fn opened(&self) -> Option<&str> {
            self.0
        }
    }

    const NATIVE: &str = "6f9619ff-8b86-d011-b42d-00c04fc964ff";

    #[test]
    fn a_session_resumes_once_its_opening_is_recorded() {
        let root = tempfile::tempdir().unwrap();
        let mut session = Recording::new(Opener(None), root.path(), NATIVE);
        assert!(!session.resumable(&TurnOutcome::Completed));
        assert_eq!(recorded(root.path(), NATIVE), None);
        session.on(&"conversation-1").unwrap();
        assert!(session.resumable(&TurnOutcome::Completed));
        assert_eq!(
            recorded(root.path(), NATIVE).as_deref(),
            Some("conversation-1")
        );
    }

    #[test]
    fn a_session_whose_opening_could_not_be_recorded_is_not_resumed() {
        let root = tempfile::tempdir().unwrap();
        let blocked = root.path().join("blocked");
        fs::write(&blocked, "a file where the home should be").unwrap();
        let mut session = Recording::new(Opener(None), &blocked, NATIVE);
        session.on(&"conversation-1").unwrap();
        assert!(!session.resumable(&TurnOutcome::Completed));
    }

    #[test]
    fn only_a_uuid_names_a_session_record() {
        let root = tempfile::tempdir().unwrap();
        assert!(record(root.path(), "../../escape", "").is_err());
        assert_eq!(recorded(root.path(), "../../escape"), None);
    }
}
