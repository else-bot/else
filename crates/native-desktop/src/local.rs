//! The welcome screen's local attempt: connecting to the server on this
//! machine and, for an installed one, starting it. One attempt runs at a
//! time; each carries a revision, so the steps of an attempt the owner
//! abandoned (by going to the remote form) never land.

use crate::launch::{KeyState, LocalError, Phase};

/// Where the local attempt is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Attempt {
    /// None ran yet, or the last one succeeded or was abandoned.
    #[default]
    Idle,
    Running {
        revision: u64,
        phase: Phase,
    },
    /// The last attempt failed; the text says why and what to do.
    Failed(String),
}

/// The local card's state: the attempt and the owner key as last read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub attempt: Attempt,
    /// `None` before the key was read.
    pub key: Option<KeyState>,
    revisions: u64,
}

impl Card {
    /// Starts an attempt; `None` while one is running.
    pub fn begin(&mut self, key: KeyState) -> Option<u64> {
        if matches!(self.attempt, Attempt::Running { .. }) {
            return None;
        }
        self.revisions += 1;
        self.key = Some(key);
        self.attempt = Attempt::Running {
            revision: self.revisions,
            phase: Phase::Connecting,
        };
        Some(self.revisions)
    }

    /// The attempt could not start: the key cannot be used.
    pub fn refuse(&mut self, key: KeyState, error: &LocalError) {
        if matches!(self.attempt, Attempt::Running { .. }) {
            return;
        }
        self.key = Some(key);
        self.attempt = Attempt::Failed(error.to_string());
    }

    /// Whether `revision` is the attempt running now.
    pub fn accepts(&self, revision: u64) -> bool {
        matches!(self.attempt, Attempt::Running { revision: running, .. } if running == revision)
    }

    /// The attempt moved on; `false` for one no longer running.
    pub fn progress(&mut self, revision: u64, phase: Phase) -> bool {
        if !self.accepts(revision) {
            return false;
        }
        self.attempt = Attempt::Running { revision, phase };
        true
    }

    /// The attempt ended; `false` for one no longer running, whose outcome
    /// is dropped.
    pub fn finish(&mut self, revision: u64, key: KeyState, outcome: Result<(), String>) -> bool {
        if !self.accepts(revision) {
            return false;
        }
        self.key = Some(key);
        self.attempt = match outcome {
            Ok(()) => Attempt::Idle,
            Err(why) => Attempt::Failed(why),
        };
        true
    }

    /// The owner left the welcome page: the attempt running is abandoned
    /// and a failure is forgotten.
    pub fn abandon(&mut self) {
        self.attempt = Attempt::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attempt_moves_through_its_phases_and_succeeds() {
        let mut card = Card::default();
        let revision = card.begin(KeyState::Loaded).unwrap();
        assert_eq!(card.begin(KeyState::Loaded), None, "one at a time");
        assert!(card.progress(revision, Phase::Starting));
        assert_eq!(
            card.attempt,
            Attempt::Running {
                revision,
                phase: Phase::Starting
            }
        );
        assert!(card.finish(revision, KeyState::Loaded, Ok(())));
        assert_eq!(card.attempt, Attempt::Idle);
    }

    #[test]
    fn an_abandoned_attempt_never_lands() {
        let mut card = Card::default();
        let first = card.begin(KeyState::Loaded).unwrap();
        card.abandon();
        assert!(!card.progress(first, Phase::Waiting));
        assert!(!card.finish(first, KeyState::Missing, Err("late".into())));
        assert_eq!(card.attempt, Attempt::Idle);
        assert_eq!(card.key, Some(KeyState::Loaded));
        let second = card.begin(KeyState::Loaded).unwrap();
        assert_ne!(first, second);
        assert!(!card.finish(first, KeyState::Loaded, Err("late".into())));
        assert!(card.finish(second, KeyState::Loaded, Err("Nothing answers.".into())));
        assert_eq!(card.attempt, Attempt::Failed("Nothing answers.".into()));
    }

    #[test]
    fn a_missing_key_fails_before_any_attempt() {
        let mut card = Card::default();
        let error = LocalError::KeyMissing("/i/data/owner-token".into());
        card.refuse(KeyState::Missing, &error);
        assert_eq!(card.key, Some(KeyState::Missing));
        assert_eq!(
            card.attempt,
            Attempt::Failed(
                "No local owner key was found at /i/data/owner-token. Finish installing the local \
                 server (elsebot update --both), then try again, or connect to a remote server."
                    .into()
            )
        );
        let revision = card.begin(KeyState::Loaded).unwrap();
        card.refuse(KeyState::Missing, &error);
        assert!(
            card.accepts(revision),
            "a refusal never ends a running attempt"
        );
    }
}
