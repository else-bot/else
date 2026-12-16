//! A routine's check: the shell command its bot's computer runs before
//! each run, and how the check job's end decides whether the run wakes the
//! model.

use super::{CHECK_DURATION, CHECK_OUTPUT_BYTES, InvalidRoutine, MAX_CHECK_BYTES};
use crate::db::task_secrets::{MAX_PER_COMMAND, valid_name};

/// A shell command the bot's computer runs before each run, trimmed, and
/// the Vault entries whose variables it gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutineCheck {
    command: String,
    secrets: Vec<String>,
}

impl RoutineCheck {
    pub fn parse(command: &str, secrets: &[String]) -> Result<Self, InvalidRoutine> {
        if command.contains('\0') {
            return Err(InvalidRoutine::Nul);
        }
        let command = command.trim();
        if command.is_empty() {
            return Err(InvalidRoutine::Check);
        }
        if command.len() > MAX_CHECK_BYTES {
            return Err(InvalidRoutine::CheckTooLarge);
        }
        let mut unique = secrets.to_vec();
        unique.sort();
        unique.dedup();
        if unique.len() != secrets.len()
            || secrets.len() > MAX_PER_COMMAND
            || !secrets.iter().all(|name| valid_name(name))
        {
            return Err(InvalidRoutine::CheckSecrets);
        }
        Ok(Self {
            command: command.to_owned(),
            secrets: secrets.to_vec(),
        })
    }

    /// A check as stored, already parsed when it was saved.
    pub fn stored(command: String, secrets: Vec<String>) -> Self {
        Self { command, secrets }
    }

    pub fn command(&self) -> &str {
        &self.command
    }

    pub fn secrets(&self) -> &[String] {
        &self.secrets
    }
}

/// How a routine's check job ended, read from its `guest_jobs` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckEnd {
    /// Exit 0 with only whitespace, as `echo "$found"` prints when it found
    /// nothing: nothing new.
    Clear,
    /// Exit 0 with output for the run.
    Found(String),
    Failed {
        exit_code: i32,
        output: String,
    },
    /// Stopped before it exited: at its deadline, or by a cancel that did not
    /// settle the run itself, unlike Stop or deleting, pausing or removing
    /// the check of its routine.
    Stopped(String),
    /// It ended without a readable exit status, or its computer stopped
    /// first: whether it finished is unknown.
    Unknown(String),
    /// It never held the computer, so it never ran.
    NotStarted,
    /// It never ran because its Vault entries could not be read.
    SecretsUnreadable(String),
}

/// How a check job ended, without its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckOutcome {
    NothingNew,
    Found,
    Failed(i32),
    Stopped,
    Unknown,
    NotStarted,
}

impl CheckOutcome {
    /// `None` while it runs. `printed` is whether its output holds more
    /// than whitespace; `leased` whether it ever held the computer.
    pub fn of(
        status: crate::computers::jobs::JobStatus,
        exit_code: Option<i32>,
        printed: bool,
        leased: bool,
    ) -> Option<Self> {
        use crate::computers::jobs::JobStatus;
        Some(match (status, exit_code) {
            (JobStatus::Completed, _) if !printed => Self::NothingNew,
            (JobStatus::Completed, _) => Self::Found,
            (JobStatus::Failed, Some(exit_code)) => Self::Failed(exit_code),
            (JobStatus::Failed, None) if !leased => Self::NotStarted,
            (JobStatus::Failed, None) | (JobStatus::Lost, _) => Self::Unknown,
            (JobStatus::Cancelled, _) => Self::Stopped,
            (JobStatus::Starting | JobStatus::Running | JobStatus::Cancelling, _) => return None,
        })
    }
}

impl From<CheckOutcome> for else_wire::routines::CheckOutcome {
    fn from(outcome: CheckOutcome) -> Self {
        match outcome {
            CheckOutcome::NothingNew => Self::NothingNew,
            CheckOutcome::Found => Self::Found,
            CheckOutcome::Failed(_) => Self::Failed,
            CheckOutcome::Stopped => Self::Stopped,
            CheckOutcome::Unknown => Self::Unknown,
            CheckOutcome::NotStarted => Self::NotStarted,
        }
    }
}

/// What a run does once its check ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AfterCheck {
    Skip(CheckSkip),
    /// Queue the turn with this note after the routine's prompt.
    Wake(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckSkip {
    NothingNew,
    Cancelled,
    Unavailable,
}

impl CheckEnd {
    /// `leased` is whether the job ever held the computer.
    pub fn of(
        status: crate::computers::jobs::JobStatus,
        exit_code: Option<i32>,
        output: Option<String>,
        leased: bool,
    ) -> Option<Self> {
        let output = output.unwrap_or_default();
        let printed = !output.trim().is_empty();
        Some(
            match CheckOutcome::of(status, exit_code, printed, leased)? {
                CheckOutcome::NothingNew => Self::Clear,
                CheckOutcome::Found => Self::Found(output),
                CheckOutcome::Failed(exit_code) => Self::Failed { exit_code, output },
                CheckOutcome::Stopped => Self::Stopped(output),
                CheckOutcome::Unknown => Self::Unknown(output),
                CheckOutcome::NotStarted => Self::NotStarted,
            },
        )
    }

    /// `output_file` is where the computer keeps the check's whole output,
    /// named when the run gets only its end.
    pub fn after(&self, output_file: &str) -> AfterCheck {
        let minutes = CHECK_DURATION.as_secs() / 60;
        let (head, output) = match self {
            Self::Clear => return AfterCheck::Skip(CheckSkip::NothingNew),
            Self::NotStarted => return AfterCheck::Skip(CheckSkip::Unavailable),
            Self::SecretsUnreadable(error) => {
                return AfterCheck::Wake(format!(
                    "This routine's check did not run: {error}. Run the task without it if you \
                     can, and tell the owner if it keeps happening."
                ));
            }
            Self::Found(output) => ("This routine's check found this:".to_owned(), output),
            Self::Failed { exit_code, output } => (
                format!(
                    "This routine's check failed with exit code {exit_code}. Run the task without \
                     it if you can, and tell the owner if it keeps failing. Its output:"
                ),
                output,
            ),
            Self::Stopped(output) => (
                format!(
                    "This routine's check was stopped before it finished, at its {minutes}-minute \
                     limit or by a cancel. Its output so far:"
                ),
                output,
            ),
            Self::Unknown(output) => (
                "This routine's check has an unknown outcome: it ended without reporting an exit \
                 code. Its output so far:"
                    .to_owned(),
                output,
            ),
        };
        let cut = output.len() > CHECK_OUTPUT_BYTES - char::MAX.len_utf8();
        let output = output.trim();
        let output = if output.is_empty() { "(none)" } else { output };
        if cut {
            AfterCheck::Wake(format!(
                "{head} (its end, up to {CHECK_OUTPUT_BYTES} bytes; the whole output is in \
                 {output_file}, if the computer still has it)\n\n{output}"
            ))
        } else {
            AfterCheck::Wake(format!("{head}\n\n{output}"))
        }
    }
}

/// What a run's turn is told when its check could not start because the
/// Vault entry `name` it names no longer exists.
pub fn missing_secret_note(name: &str) -> String {
    format!(
        "This routine's check did not run: it needs the Vault entry {name}, which no longer \
         exists. Run the task without it if you can, and tell the owner to save the entry again \
         or change the check."
    )
}

/// What a run started on request is told: its check, `command`, did not
/// run first.
pub fn unchecked_run_note(command: &str) -> String {
    format!(
        "This run started on request, without this routine's check. Run the check yourself \
         first if the task needs its output:\n\n{command}"
    )
}

/// The text a run's turn starts with: the routine's prompt, then what its
/// check reported, if it has one.
pub fn run_prompt(prompt: &str, note: Option<&str>) -> String {
    match note {
        Some(note) => format!("{prompt}\n\n---\n\n{note}"),
        None => prompt.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_skips_only_when_it_exits_zero_with_nothing_or_never_ran() {
        use crate::computers::jobs::JobStatus;
        let end = |status, exit, output: &str, leased| {
            CheckEnd::of(status, exit, Some(output.to_owned()), leased)
                .unwrap()
                .after("/jobs/1/out")
        };
        assert_eq!(
            end(JobStatus::Completed, Some(0), "", true),
            AfterCheck::Skip(CheckSkip::NothingNew)
        );
        assert_eq!(
            end(JobStatus::Failed, None, "", false),
            AfterCheck::Skip(CheckSkip::Unavailable)
        );
        let wake = |after| match after {
            AfterCheck::Wake(note) => note,
            AfterCheck::Skip(skip) => panic!("skipped: {skip:?}"),
        };
        assert_eq!(
            end(JobStatus::Completed, Some(0), " \n", true),
            AfterCheck::Skip(CheckSkip::NothingNew),
            "a bare newline is nothing new"
        );
        let note = wake(end(JobStatus::Completed, Some(0), "3 leads\n", true));
        assert!(note.ends_with("\n\n3 leads"), "{note}");
        let note = wake(end(JobStatus::Failed, Some(2), "", true));
        assert!(
            note.contains("exit code 2") && note.ends_with("(none)"),
            "{note}"
        );
        let note = wake(end(JobStatus::Cancelled, Some(130), "half", true));
        assert!(note.contains("stopped before it finished"), "{note}");
        let note = wake(end(JobStatus::Failed, None, "new lead", true));
        assert!(
            note.contains("unknown outcome") && note.ends_with("new lead"),
            "an unreadable exit status after launch is unknown, not unstarted: {note}"
        );
        let note = wake(end(JobStatus::Lost, None, "", true));
        assert!(note.contains("unknown outcome"), "{note}");
        assert_eq!(
            CheckEnd::of(JobStatus::Running, None, None, true),
            None,
            "a running check has no end yet"
        );
        let full = format!("{}tail", "x".repeat(CHECK_OUTPUT_BYTES - 4));
        let note = wake(end(JobStatus::Completed, Some(0), &full, true));
        assert!(
            note.starts_with(
                "This routine's check found this: (its end, up to 64000 bytes; the whole output \
                 is in /jobs/1/out, if the computer still has it)"
            ),
            "{note}"
        );
        let note = wake(end(JobStatus::Completed, Some(0), "3 leads\n", true));
        assert!(!note.contains("/jobs/1/out"), "{note}");
        assert_eq!(run_prompt("Do it.", None), "Do it.");
        assert_eq!(
            run_prompt("Do it.", Some("Found x.")),
            "Do it.\n\n---\n\nFound x."
        );
    }

    #[test]
    fn checks_are_trimmed_and_bounded() {
        let check = RoutineCheck::parse("  ./a.sh \n", &["github".to_owned()]).unwrap();
        assert_eq!(
            (check.command(), check.secrets()),
            ("./a.sh", &["github".to_owned()][..])
        );
        assert_eq!(RoutineCheck::parse(" \n", &[]), Err(InvalidRoutine::Check));
        assert_eq!(
            RoutineCheck::parse(&"x".repeat(MAX_CHECK_BYTES + 1), &[]),
            Err(InvalidRoutine::CheckTooLarge)
        );
        for secrets in [
            vec!["a".to_owned(), "a".to_owned()],
            vec!["Bad".to_owned()],
            (0..5).map(|i| format!("s{i}")).collect(),
        ] {
            assert_eq!(
                RoutineCheck::parse("./a.sh", &secrets),
                Err(InvalidRoutine::CheckSecrets),
                "{secrets:?}"
            );
        }
    }
}
