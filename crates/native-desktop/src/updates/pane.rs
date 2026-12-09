//! What the Settings Updates pane says about an updater's snapshot: its
//! heading, the status card, the one primary action, why an available
//! update waits, and whether the installer's output belongs on screen.
//! The wording is the GPUI app's (`apps/desktop/src/connection/updates.rs`).

use super::{Channel, Check, Operation, Snapshot, Work};

/// Whose updates the pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// This desktop app.
    App,
    /// The local installation's server, or a remote one.
    Server,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Muted,
    Foreground,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    ShieldCheck,
    RefreshCw,
    Check,
    TriangleAlert,
    RotateCw,
    Download,
    Laptop,
    Clock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Check,
    Install,
    Restart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub title: String,
    pub description: String,
    pub icon: Icon,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Primary {
    pub label: String,
    pub action: Action,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub label: &'static str,
    pub detail: String,
    pub icon: Icon,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pane {
    pub heading: &'static str,
    pub heading_detail: &'static str,
    pub status: Status,
    /// A spinner instead of the status icon.
    pub loading: bool,
    /// `v0.0.9 → v0.0.20`, or `Running v0.0.9`.
    pub versions: Option<String>,
    pub primary: Option<Primary>,
    pub blocker: Option<Notice>,
    /// The output belongs to the attempt in progress or one that went
    /// wrong; a finished success has nothing left to read.
    pub output_relevant: bool,
    /// The output shows unless the reader hid it: after a failure.
    pub output_opens: bool,
    pub output_status: &'static str,
    /// Where releases come from, for the footer; `None` when this copy's
    /// updates are managed elsewhere, so there is nothing to check.
    pub source: Option<&'static str>,
    /// Nothing is installing or restarting: "Check again" shows.
    pub idle: bool,
}

/// The pane for `snapshot`. `name` is the server's (`The server` when
/// unknown), `installed` the version running now, and `remote` whether
/// this is a remote server's updater (its checks apply even when the
/// local installation cannot update).
pub fn pane(
    snapshot: &Snapshot,
    target: Target,
    name: &str,
    installed: Option<&str>,
    remote: bool,
) -> Pane {
    let server = target == Target::Server;
    let busy = matches!(
        snapshot.operation,
        Operation::Preparing | Operation::Installing | Operation::Restarting
    );
    let latest = match &snapshot.check {
        Check::Available { latest } | Check::Current { latest } => Some(latest.as_str()),
        _ => None,
    };
    let (heading, heading_detail) = if server {
        (
            "Server updates",
            "Update this server and reconnect when it restarts.",
        )
    } else {
        (
            "App updates",
            "The desktop app on this computer. Your servers keep running.",
        )
    };
    let versions = match (installed, &snapshot.check) {
        (Some(installed), Check::Available { latest })
            if !matches!(snapshot.operation, Operation::Ready { .. }) =>
        {
            Some(format!("{installed} → {latest}"))
        }
        (Some(installed), _) => Some(format!("Running {installed}")),
        (None, _) => None,
    };
    let output_relevant = match snapshot.operation {
        Operation::Preparing | Operation::Installing | Operation::Restarting => true,
        Operation::Failed(_) | Operation::Unconfirmed(_) | Operation::PastFailure(_) => {
            !snapshot.output.is_empty()
        }
        Operation::Idle
        | Operation::Ready { .. }
        | Operation::RestartScheduled
        | Operation::RestartFailed(_) => false,
    };
    Pane {
        heading,
        heading_detail,
        status: status(snapshot, server, name, latest.unwrap_or("the update")),
        loading: busy || matches!(snapshot.check, Check::Checking),
        versions,
        primary: primary(snapshot, server, latest),
        blocker: blocker(snapshot, server),
        output_relevant,
        output_opens: matches!(snapshot.operation, Operation::Failed(_)),
        output_status: match snapshot.operation {
            Operation::Installing | Operation::Preparing => "Live",
            Operation::Ready { .. } => "Complete",
            Operation::Failed(_) => "Failed",
            _ => "Output",
        },
        source: (snapshot.unavailable.is_none() || remote).then_some(match snapshot.channel {
            Channel::Stable => "Stable releases",
            Channel::Dev => "Dev builds of main",
        }),
        idle: !busy && !matches!(snapshot.operation, Operation::RestartScheduled),
    }
}

fn status(snapshot: &Snapshot, server: bool, name: &str, latest: &str) -> Status {
    let target = match snapshot.channel {
        Channel::Stable => "latest stable release",
        Channel::Dev => "newest commit of main",
    };
    let make = |title: String, description: String, icon, tone| Status {
        title,
        description,
        icon,
        tone,
    };
    match &snapshot.operation {
        Operation::Preparing => make(
            "Checking for running work".into(),
            "The update starts only when nothing is running.".into(),
            Icon::ShieldCheck,
            Tone::Muted,
        ),
        Operation::Installing => make(
            format!("Installing {latest}"),
            if server {
                format!(
                    "{name} restarts when the install finishes. The app tries to reconnect on its own."
                )
            } else {
                "Keep the app open while it installs.".into()
            },
            Icon::RefreshCw,
            Tone::Foreground,
        ),
        Operation::Ready { version } if server => make(
            format!("Updated to {version}"),
            format!("{name} restarted and is running {version}."),
            Icon::Check,
            Tone::Success,
        ),
        Operation::Ready { version } => make(
            "Update installed".into(),
            format!("{version} is installed. Restart the app to use it."),
            Icon::Check,
            Tone::Success,
        ),
        Operation::Failed(error) => make(
            "Update failed".into(),
            error.clone(),
            Icon::TriangleAlert,
            Tone::Danger,
        ),
        Operation::Unconfirmed(why) => make(
            "Couldn't confirm the update".into(),
            format!("{why} Check its status before trying again."),
            Icon::TriangleAlert,
            Tone::Warning,
        ),
        Operation::Restarting | Operation::RestartScheduled if server => make(
            format!("Waiting for {name} to reconnect"),
            "It restarts after installing. The app tries to reconnect on its own.".into(),
            Icon::RotateCw,
            Tone::Foreground,
        ),
        Operation::Restarting | Operation::RestartScheduled => make(
            "Restarting else.bot".into(),
            "Reopening the installed app.".into(),
            Icon::RotateCw,
            Tone::Foreground,
        ),
        Operation::RestartFailed(error) => make(
            "Couldn't restart the app".into(),
            format!("{error} Quit and reopen else.bot to use the update."),
            Icon::TriangleAlert,
            Tone::Danger,
        ),
        Operation::Idle | Operation::PastFailure(_) => match &snapshot.check {
            Check::Checking => make(
                "Checking for updates".into(),
                format!("Looking for the {target}."),
                Icon::RefreshCw,
                Tone::Muted,
            ),
            Check::Current { .. } => make(
                "You're up to date".into(),
                format!("You're running the {target}."),
                Icon::Check,
                Tone::Success,
            ),
            Check::Available { latest } => make(
                format!("{latest} is available"),
                if server {
                    format!("Updating restarts {name}. The app tries to reconnect on its own.")
                } else {
                    "Your servers keep running while the app updates.".into()
                },
                Icon::Download,
                Tone::Foreground,
            ),
            Check::Failed(_) if snapshot.unavailable.is_some() => make(
                "Updates managed outside this app".into(),
                snapshot.unavailable.clone().unwrap_or_default(),
                Icon::Laptop,
                Tone::Muted,
            ),
            Check::Failed(error) => make(
                "Couldn't check for updates".into(),
                error.clone(),
                Icon::TriangleAlert,
                Tone::Warning,
            ),
        },
    }
}

fn primary(snapshot: &Snapshot, server: bool, latest: Option<&str>) -> Option<Primary> {
    let make = |label: String, action, disabled| {
        Some(Primary {
            label,
            action,
            disabled,
        })
    };
    let blocked = snapshot.install_refusal().is_some();
    match &snapshot.operation {
        Operation::Preparing
        | Operation::Installing
        | Operation::Restarting
        | Operation::RestartScheduled => None,
        Operation::Ready { .. } if server => None,
        Operation::Ready { .. } => make("Restart app".into(), Action::Restart, false),
        Operation::RestartFailed(_) => make("Retry restart".into(), Action::Restart, false),
        Operation::Unconfirmed(_) => make("Check status".into(), Action::Check, false),
        Operation::Failed(_) => make("Try again".into(), Action::Install, blocked),
        Operation::Idle | Operation::PastFailure(_) => match (&snapshot.check, latest) {
            (Check::Available { .. }, Some(latest)) => {
                make(format!("Update to {latest}"), Action::Install, blocked)
            }
            _ => None,
        },
    }
}

/// Why an available update cannot install right now, when the reason is
/// not already the card's headline.
fn blocker(snapshot: &Snapshot, server: bool) -> Option<Notice> {
    let available = matches!(snapshot.check, Check::Available { .. });
    if let Operation::PastFailure(error) = &snapshot.operation
        && available
        && snapshot.work == Work::Idle
    {
        return Some(Notice {
            label: "Previous attempt failed",
            detail: error.clone(),
            icon: Icon::Clock,
            tone: Tone::Muted,
        });
    }
    let waiting = server
        && snapshot.unavailable.is_none()
        && available
        && matches!(
            snapshot.operation,
            Operation::Idle | Operation::Failed(_) | Operation::PastFailure(_)
        );
    if !waiting {
        return None;
    }
    let (label, detail, icon, tone) = match &snapshot.work {
        Work::Idle => return None,
        Work::Checking => (
            "Checking for running work",
            "The update can start once this check finishes.".to_owned(),
            Icon::Clock,
            Tone::Muted,
        ),
        Work::Busy { turns, commands } => (
            "Can't update while bots are working",
            work_summary(*turns, *commands),
            Icon::Clock,
            Tone::Warning,
        ),
        Work::Unavailable(error) => (
            "Couldn't check for running work",
            format!("{error} The update stays unavailable until this check succeeds."),
            Icon::TriangleAlert,
            Tone::Warning,
        ),
    };
    Some(Notice {
        label,
        detail,
        icon,
        tone,
    })
}

/// Running work in plain counts, for a disabled update's explanation.
fn work_summary(turns: u64, commands: u64) -> String {
    let count = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    format!(
        "{} and {} on this server. Update once they finish.",
        count(turns, "active turn", "active turns"),
        count(commands, "running command", "running commands")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
            latest: "v0.0.20".into(),
        }
    }

    #[test]
    fn an_available_app_update_offers_to_install_it() {
        let pane = pane(
            &snapshot(available(), Work::Idle, Operation::Idle),
            Target::App,
            "The server",
            Some("v0.0.9"),
            false,
        );
        assert_eq!(pane.heading, "App updates");
        assert_eq!(pane.status.title, "v0.0.20 is available");
        assert_eq!(
            pane.status.description,
            "Your servers keep running while the app updates."
        );
        assert_eq!(pane.versions.as_deref(), Some("v0.0.9 → v0.0.20"));
        assert_eq!(
            pane.primary,
            Some(Primary {
                label: "Update to v0.0.20".into(),
                action: Action::Install,
                disabled: false,
            })
        );
        assert_eq!(pane.blocker, None);
        assert_eq!(pane.source, Some("Stable releases"));
        assert!(pane.idle && !pane.loading && !pane.output_relevant);
    }

    #[test]
    fn busy_bots_disable_a_server_update_and_say_why() {
        let pane = pane(
            &snapshot(
                available(),
                Work::Busy {
                    turns: 1,
                    commands: 2,
                },
                Operation::Idle,
            ),
            Target::Server,
            "Studio",
            None,
            false,
        );
        assert_eq!(
            pane.status.description,
            "Updating restarts Studio. The app tries to reconnect on its own."
        );
        assert!(pane.primary.unwrap().disabled);
        assert_eq!(
            pane.blocker,
            Some(Notice {
                label: "Can't update while bots are working",
                detail:
                    "1 active turn and 2 running commands on this server. Update once they finish."
                        .into(),
                icon: Icon::Clock,
                tone: Tone::Warning,
            })
        );
    }

    #[test]
    fn an_installed_app_update_offers_a_restart_and_a_server_one_does_not() {
        let ready = snapshot(
            Check::Current {
                latest: "v0.0.20".into(),
            },
            Work::Idle,
            Operation::Ready {
                version: "v0.0.20".into(),
            },
        );
        let app = pane(&ready, Target::App, "The server", Some("v0.0.9"), false);
        assert_eq!(app.status.title, "Update installed");
        assert_eq!(
            app.status.description,
            "v0.0.20 is installed. Restart the app to use it."
        );
        assert_eq!(app.primary.unwrap().label, "Restart app");
        assert_eq!(app.versions.as_deref(), Some("Running v0.0.9"));
        let server = pane(&ready, Target::Server, "Studio", None, false);
        assert_eq!(server.status.title, "Updated to v0.0.20");
        assert_eq!(server.primary, None);
    }

    #[test]
    fn a_failure_opens_its_output_and_can_be_retried() {
        let mut failed = snapshot(
            available(),
            Work::Idle,
            Operation::Failed("The update failed (exit status: 1).".into()),
        );
        failed.output = "error: sudo was refused\n".into();
        let pane = pane(&failed, Target::App, "The server", None, false);
        assert_eq!(pane.status.title, "Update failed");
        assert_eq!(pane.status.tone, Tone::Danger);
        assert!(pane.output_relevant && pane.output_opens);
        assert_eq!(pane.output_status, "Failed");
        assert_eq!(
            pane.primary,
            Some(Primary {
                label: "Try again".into(),
                action: Action::Install,
                disabled: false,
            })
        );
    }

    #[test]
    fn a_session_without_an_installation_has_nothing_to_check() {
        let why =
            "This development or test session names its own server; update its checkout instead.";
        let unavailable = Snapshot {
            unavailable: Some(why.into()),
            ..snapshot(Check::Failed(why.into()), Work::Idle, Operation::Idle)
        };
        let local = pane(&unavailable, Target::App, "The server", None, false);
        assert_eq!(local.status.title, "Updates managed outside this app");
        assert_eq!(local.status.description, why);
        assert_eq!(local.source, None);
        assert_eq!(local.primary, None);
        let remote = pane(&unavailable, Target::Server, "Studio", None, true);
        assert_eq!(remote.source, Some("Stable releases"));
    }

    #[test]
    fn installing_shows_live_output_and_no_action() {
        let pane = pane(
            &snapshot(available(), Work::Idle, Operation::Installing),
            Target::Server,
            "Studio",
            None,
            false,
        );
        assert_eq!(pane.status.title, "Installing v0.0.20");
        assert!(pane.loading && pane.output_relevant && !pane.idle);
        assert_eq!(pane.output_status, "Live");
        assert_eq!(pane.primary, None);
    }
}
