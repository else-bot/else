//! What a saved server's row in Settings › Servers says about its
//! updates: the version it runs, whether a release is available or
//! installing, why one waits, its running work or when it was last seen,
//! and its one update action. The wording is the GPUI app's
//! (`server_views.rs`), which this row replaced.

use nsh_core::prelude::*;

use super::{Check, Operation, Snapshot, Work};

/// Where an update stands, as a row tells it.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
#[prop(tag = "kind")]
pub enum UpdateStage {
    #[default]
    Idle,
    Preparing,
    Installing,
    /// Installed; waiting for the server to come back.
    Restarting,
    Unconfirmed,
    Ready {
        version: String,
    },
    Failed,
    /// A failure from before this app followed the server.
    PastFailure,
}

/// Whether the server's bots are at work, as the updater last asked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, JsObject)]
#[prop(tag = "kind")]
pub enum UpdateWork {
    #[default]
    Checking,
    Idle,
    Busy,
    Unavailable,
}

/// A server updater's snapshot, reduced to what a row needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
pub struct ServerUpdate {
    /// Whose updater: `server` (the local installation's) or the saved
    /// server's origin, for `Updates.check` and `Updates.install`.
    pub target: String,
    /// The release the last check found.
    pub latest: Option<String>,
    /// A check for releases is running.
    pub checking: bool,
    pub stage: UpdateStage,
    pub work: UpdateWork,
    /// This app cannot update the server; it says how in its pane.
    pub unavailable: bool,
    /// An install would be taken now.
    pub can_install: bool,
}

impl ServerUpdate {
    /// `snapshot`'s row facts. `blocked` says another update on this
    /// computer runs (the app's, or the local server's own), which keeps
    /// the local server from installing.
    pub fn of(snapshot: &Snapshot, blocked: bool) -> Self {
        let latest = match &snapshot.check {
            Check::Available { latest } | Check::Current { latest } => Some(latest.clone()),
            _ => snapshot.latest.clone(),
        };
        Self {
            target: String::new(),
            latest,
            checking: matches!(snapshot.check, Check::Checking),
            stage: match &snapshot.operation {
                Operation::Idle | Operation::RestartFailed(_) => UpdateStage::Idle,
                Operation::Preparing => UpdateStage::Preparing,
                Operation::Installing => UpdateStage::Installing,
                Operation::Restarting | Operation::RestartScheduled => UpdateStage::Restarting,
                Operation::Unconfirmed(_) => UpdateStage::Unconfirmed,
                Operation::Ready { version } => UpdateStage::Ready {
                    version: version.clone(),
                },
                Operation::Failed(_) => UpdateStage::Failed,
                Operation::PastFailure(_) => UpdateStage::PastFailure,
            },
            work: match snapshot.work {
                Work::Checking => UpdateWork::Checking,
                Work::Idle => UpdateWork::Idle,
                Work::Busy { .. } => UpdateWork::Busy,
                Work::Unavailable(_) => UpdateWork::Unavailable,
            },
            unavailable: snapshot.unavailable.is_some(),
            can_install: !blocked && snapshot.install_refusal().is_none(),
        }
    }

    /// An install or the restart after it runs.
    pub fn busy(&self) -> bool {
        matches!(
            self.stage,
            UpdateStage::Preparing | UpdateStage::Installing | UpdateStage::Restarting
        )
    }
}

/// What the row knows of the server from its monitor.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
pub struct ServerFacts {
    pub name: String,
    /// Its last check answered.
    pub online: bool,
    /// It speaks an API this app does not.
    pub incompatible: bool,
    /// It is the server in use.
    pub active: bool,
    /// The version it runs.
    pub version: Option<String>,
    /// Its turns and commands running.
    pub working: Option<u32>,
    /// When it last answered, in words (`Dec 23, 14:05`).
    pub last_seen: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Muted,
    Warning,
    Danger,
    Success,
}

/// One fact on the row's status line, `·` between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub text: String,
    pub tone: Tone,
    /// A spinner before it.
    pub spinner: bool,
    /// A check mark before it.
    pub done: bool,
    /// It opens the server's update page.
    pub details: bool,
}

impl Fact {
    fn muted(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Muted,
            spinner: false,
            done: false,
            details: false,
        }
    }

    fn tone(self, tone: Tone) -> Self {
        Self { tone, ..self }
    }

    fn spinning(self) -> Self {
        Self {
            spinner: true,
            ..self
        }
    }

    fn details(self) -> Self {
        Self {
            details: true,
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Install,
    Check,
}

/// The row's update button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Primary {
    pub label: &'static str,
    pub action: Action,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub facts: Vec<Fact>,
    pub primary: Option<Primary>,
    /// "Update server", opening its update page: an incompatible server
    /// with nothing else to do.
    pub update_server: bool,
    /// "Update all" would install it.
    pub can_update: bool,
    /// It is updating: "Update all" reads "Updating…".
    pub busy: bool,
}

/// How the version a server runs compares with the latest release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Release {
    Checking,
    NotChecked,
    VersionUnavailable,
    LatestUnavailable,
    Available,
    Current,
    Newer,
}

impl Release {
    fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking…",
            Self::NotChecked => "Version not checked",
            Self::VersionUnavailable => "Version unavailable",
            Self::LatestUnavailable => "Release check unavailable",
            Self::Available => "Update available",
            Self::Current => "Up to date",
            Self::Newer => "Newer than stable",
        }
    }

    fn of(facts: &ServerFacts, update: Option<&ServerUpdate>) -> Self {
        if !facts.online {
            return Self::NotChecked;
        }
        let Some(update) = update else {
            return Self::Checking;
        };
        if update.checking {
            return Self::Checking;
        }
        let Some(version) = facts.version.as_deref().and_then(numbers) else {
            return Self::VersionUnavailable;
        };
        let Some(latest) = update.latest.as_deref().and_then(numbers) else {
            return Self::LatestUnavailable;
        };
        match version.cmp(&latest) {
            std::cmp::Ordering::Less => Self::Available,
            std::cmp::Ordering::Equal => Self::Current,
            std::cmp::Ordering::Greater => Self::Newer,
        }
    }
}

/// `v0.0.24` or `0.0.24` as numbers.
fn numbers(value: &str) -> Option<(u64, u64, u64)> {
    let mut parts = value.strip_prefix('v').unwrap_or(value).split('.');
    let result = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(result)
}

/// The row for a server with `facts`, and its updater's state when one
/// has reported.
pub fn row(facts: &ServerFacts, update: Option<&ServerUpdate>) -> Row {
    let installed = facts.version.as_deref().unwrap_or("Version unavailable");
    let working = facts.working.filter(|n| *n > 0);
    let latest = update
        .and_then(|update| update.latest.as_deref())
        .unwrap_or("the update");
    let can_update = facts.online && update.is_some_and(|update| update.can_install);
    let release = Release::of(facts, update);
    let stage = update.map(|update| &update.stage);
    let mut out = Vec::new();
    let mut working_shown = false;
    let mut primary = None;
    match stage {
        Some(
            stage @ (UpdateStage::Preparing | UpdateStage::Installing | UpdateStage::Restarting),
        ) => {
            let label = match stage {
                UpdateStage::Preparing => "Checking for running work…".to_owned(),
                UpdateStage::Installing => format!("Installing {latest}…"),
                _ => format!("Waiting for {} to reconnect…", facts.name),
            };
            out.push(Fact::muted(label).spinning().details());
        }
        Some(UpdateStage::Unconfirmed) => {
            out.push(
                Fact::muted("Couldn't confirm the update ›")
                    .tone(Tone::Warning)
                    .details(),
            );
            primary = Some(Primary {
                label: "Check status",
                action: Action::Check,
                enabled: true,
            });
        }
        _ if !facts.online => out.push(Fact::muted(match &facts.last_seen {
            Some(seen) => format!("{installed} · last seen {seen}"),
            None => installed.to_owned(),
        })),
        Some(UpdateStage::Ready { version }) => {
            out.push(Fact::muted(version.clone()));
            out.push(Fact {
                done: true,
                ..Fact::muted("Updated").tone(Tone::Success)
            });
        }
        Some(UpdateStage::Failed) => {
            out.push(Fact::muted(installed));
            out.push(Fact::muted("Update failed ›").tone(Tone::Danger).details());
            primary = Some(Primary {
                label: "Try again",
                action: Action::Install,
                enabled: can_update,
            });
        }
        stage if release == Release::Available => {
            out.push(Fact::muted(installed));
            out.push(Fact::muted(format!("{latest} available")).tone(Tone::Warning));
            let update = update.expect("an available release comes from its updater");
            let reason = if can_update {
                facts
                    .active
                    .then(|| "Updating restarts this server".to_owned())
            } else if update.unavailable {
                None
            } else {
                match update.work {
                    UpdateWork::Busy => {
                        working_shown = true;
                        Some(match working {
                            Some(1) => "Can't update while 1 task is running".to_owned(),
                            Some(n) => format!("Can't update while {n} tasks are running"),
                            None => "Can't update while bots are working".to_owned(),
                        })
                    }
                    UpdateWork::Checking => Some("Checking for running work…".to_owned()),
                    UpdateWork::Unavailable => Some("Couldn't check for running work".to_owned()),
                    UpdateWork::Idle => None,
                }
            };
            out.extend(reason.map(Fact::muted));
            if update.unavailable {
                out.push(Fact::muted("Update from a terminal ›").details());
            } else {
                if stage == Some(&UpdateStage::PastFailure) {
                    out.push(Fact::muted("Previous attempt failed ›").details());
                }
                primary = Some(Primary {
                    label: "Update",
                    action: Action::Install,
                    enabled: can_update,
                });
            }
        }
        _ => {
            out.push(Fact::muted(installed));
            let fact = Fact::muted(release.label());
            out.push(if release == Release::Checking {
                fact.spinning()
            } else {
                fact
            });
        }
    }
    if let Some(working) = working.filter(|_| facts.online && !working_shown) {
        out.push(Fact::muted(if working == 1 {
            "1 task running".to_owned()
        } else {
            format!("{working} tasks running")
        }));
    }
    Row {
        facts: out,
        update_server: primary.is_none() && facts.incompatible,
        primary,
        can_update,
        busy: update.is_some_and(ServerUpdate::busy),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> ServerFacts {
        ServerFacts {
            name: "Studio".into(),
            online: true,
            version: Some("0.0.24".into()),
            ..ServerFacts::default()
        }
    }

    fn snapshot(check: Check, work: Work, operation: Operation) -> Snapshot {
        Snapshot {
            check,
            work,
            operation,
            ..Snapshot::initial()
        }
    }

    fn available() -> Check {
        Check::Available {
            latest: "v0.0.25".into(),
        }
    }

    fn texts(row: &Row) -> Vec<&str> {
        row.facts.iter().map(|fact| fact.text.as_str()).collect()
    }

    #[test]
    fn an_available_release_offers_update_and_says_what_it_restarts() {
        let update = ServerUpdate::of(&snapshot(available(), Work::Idle, Operation::Idle), false);
        let row = row(&facts(), Some(&update));
        assert_eq!(texts(&row), ["0.0.24", "v0.0.25 available"]);
        assert_eq!(row.facts[1].tone, Tone::Warning);
        assert_eq!(
            row.primary,
            Some(Primary {
                label: "Update",
                action: Action::Install,
                enabled: true,
            })
        );
        assert!(row.can_update);
        let in_use = super::row(
            &ServerFacts {
                active: true,
                ..facts()
            },
            Some(&update),
        );
        assert_eq!(
            texts(&in_use),
            [
                "0.0.24",
                "v0.0.25 available",
                "Updating restarts this server"
            ]
        );
    }

    #[test]
    fn busy_bots_block_the_update_and_say_how_many_tasks_run() {
        let update = ServerUpdate::of(
            &snapshot(
                available(),
                Work::Busy {
                    turns: 2,
                    commands: 1,
                },
                Operation::Idle,
            ),
            false,
        );
        let busy = row(
            &ServerFacts {
                working: Some(3),
                ..facts()
            },
            Some(&update),
        );
        assert_eq!(
            texts(&busy),
            [
                "0.0.24",
                "v0.0.25 available",
                "Can't update while 3 tasks are running"
            ]
        );
        assert_eq!(busy.primary.map(|p| p.enabled), Some(false));
        assert!(!busy.can_update);
        let one = row(
            &ServerFacts {
                working: Some(1),
                ..facts()
            },
            Some(&update),
        );
        assert_eq!(texts(&one)[2], "Can't update while 1 task is running");
        // Another update on this computer blocks it too.
        let blocked = ServerUpdate::of(&snapshot(available(), Work::Idle, Operation::Idle), true);
        assert!(!row(&facts(), Some(&blocked)).can_update);
    }

    #[test]
    fn an_install_shows_its_phase_and_then_that_it_updated() {
        let phase = |operation| {
            let update = ServerUpdate::of(&snapshot(available(), Work::Idle, operation), false);
            let row = row(&facts(), Some(&update));
            assert!(row.busy);
            assert_eq!(row.primary, None);
            assert!(row.facts[0].spinner && row.facts[0].details);
            row.facts[0].text.clone()
        };
        assert_eq!(phase(Operation::Preparing), "Checking for running work…");
        assert_eq!(phase(Operation::Installing), "Installing v0.0.25…");
        assert_eq!(
            phase(Operation::Restarting),
            "Waiting for Studio to reconnect…"
        );
        let ready = ServerUpdate::of(
            &snapshot(
                available(),
                Work::Idle,
                Operation::Ready {
                    version: "v0.0.25".into(),
                },
            ),
            false,
        );
        let done = row(&facts(), Some(&ready));
        assert_eq!(texts(&done), ["v0.0.25", "Updated"]);
        assert!(done.facts[1].done && !done.busy);
    }

    #[test]
    fn a_failed_or_unconfirmed_update_links_to_its_details_with_its_action() {
        let failed = ServerUpdate::of(
            &snapshot(available(), Work::Idle, Operation::Failed("boom".into())),
            false,
        );
        let row = row(&facts(), Some(&failed));
        assert_eq!(texts(&row), ["0.0.24", "Update failed ›"]);
        assert!(row.facts[1].details);
        assert_eq!(
            row.primary.map(|p| (p.label, p.enabled)),
            Some(("Try again", true))
        );
        let unconfirmed = ServerUpdate::of(
            &snapshot(
                available(),
                Work::Idle,
                Operation::Unconfirmed("lost".into()),
            ),
            false,
        );
        let row = super::row(&facts(), Some(&unconfirmed));
        assert_eq!(texts(&row), ["Couldn't confirm the update ›"]);
        assert_eq!(
            row.primary,
            Some(Primary {
                label: "Check status",
                action: Action::Check,
                enabled: true,
            })
        );
        let past = ServerUpdate::of(
            &snapshot(
                available(),
                Work::Idle,
                Operation::PastFailure("old".into()),
            ),
            false,
        );
        let row = super::row(&facts(), Some(&past));
        assert_eq!(
            texts(&row),
            ["0.0.24", "v0.0.25 available", "Previous attempt failed ›"]
        );
    }

    #[test]
    fn an_update_managed_elsewhere_points_to_the_terminal() {
        let managed = ServerUpdate::of(
            &Snapshot {
                unavailable: Some("Installed by a package manager.".into()),
                ..snapshot(available(), Work::Idle, Operation::Idle)
            },
            false,
        );
        let row = row(&facts(), Some(&managed));
        assert_eq!(
            texts(&row),
            ["0.0.24", "v0.0.25 available", "Update from a terminal ›"]
        );
        assert_eq!(row.primary, None);
    }

    #[test]
    fn an_offline_server_says_when_it_was_last_seen_and_an_incompatible_one_offers_its_update() {
        let offline = ServerFacts {
            online: false,
            last_seen: Some("Dec 23, 14:05".into()),
            working: Some(2),
            ..facts()
        };
        let update = ServerUpdate::of(&snapshot(available(), Work::Idle, Operation::Idle), false);
        let row = row(&offline, Some(&update));
        assert_eq!(texts(&row), ["0.0.24 · last seen Dec 23, 14:05"]);
        assert_eq!(row.primary, None);
        assert!(!row.can_update);
        let incompatible = super::row(
            &ServerFacts {
                online: false,
                incompatible: true,
                version: None,
                ..facts()
            },
            None,
        );
        assert_eq!(texts(&incompatible), ["Version unavailable"]);
        assert!(incompatible.update_server);
    }

    #[test]
    fn a_current_server_says_so_with_its_running_work() {
        let current = ServerUpdate::of(
            &snapshot(
                Check::Current {
                    latest: "v0.0.24".into(),
                },
                Work::Idle,
                Operation::Idle,
            ),
            false,
        );
        let row = row(
            &ServerFacts {
                working: Some(1),
                ..facts()
            },
            Some(&current),
        );
        assert_eq!(texts(&row), ["0.0.24", "Up to date", "1 task running"]);
        let checking = super::row(&facts(), None);
        assert_eq!(texts(&checking), ["0.0.24", "Checking…"]);
        assert!(checking.facts[1].spinner);
        let newer = ServerUpdate::of(
            &snapshot(
                Check::Current {
                    latest: "v0.0.23".into(),
                },
                Work::Idle,
                Operation::Idle,
            ),
            false,
        );
        assert_eq!(
            texts(&super::row(&facts(), Some(&newer)))[1],
            "Newer than stable"
        );
    }
}
