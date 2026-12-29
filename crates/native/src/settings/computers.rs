//! Settings › Computers: each bot's computer, what it uses, whether it runs
//! the latest image, and the upgrade queue. Read every 3 seconds while the
//! pane shows. The wording follows the GPUI app's `connection/computers`.

use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use else_client::request::Request;
use else_wire::computers::{
    Computer, ComputerUpgrade, Computers, DesiredState, HostDiskState, RuntimeState,
};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::poll::{Loaded, Poll};
use super::{Status, request_status};
use crate::ids::parse_id;
use crate::scopes::{Lease, Registry as _, Scopes};
use crate::session::{self, Bots};
use crate::tsx::wire_name;

const REFRESH: Duration = Duration::from_secs(3);

/// The server's computers, or that it has none to offer.
#[derive(Debug, Clone, PartialEq)]
pub enum Availability {
    Available(Computers),
    Unavailable,
}

/// What the pane asks of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Upgrade(Uuid),
    UpgradeAll,
    CancelRemaining,
}

struct Open {
    poll: Rc<Poll<Availability>>,
    request: Signal<Request<Command>>,
}

thread_local! {
    static OPEN: Scopes<(), Open> = Scopes::new("The Computers pane is closed.");
}

/// Closes the pane, as a switch of servers does.
pub(crate) fn close_all() {
    OPEN.close_all();
}

async fn fetch() -> Result<Availability, String> {
    let client = session::current()?.client.clone();
    match client.computers().await {
        Ok(report) => Ok(Availability::Available(report)),
        Err(error) if error.code() == Some("computers_unavailable") => {
            Ok(Availability::Unavailable)
        }
        Err(error) => Err(error.to_string()),
    }
}

/// What an action does with a computer's upgrade.
#[derive(Debug, PartialEq, Eq)]
pub enum Action<'a> {
    Upgrade,
    Retry,
    Queued(usize),
    Waiting(&'a str),
    Running,
    Current,
}

pub fn action(computer: &Computer) -> Action<'_> {
    match &computer.upgrade {
        Some(ComputerUpgrade::Queued { position }) => Action::Queued(*position),
        Some(ComputerUpgrade::Waiting { reason }) => Action::Waiting(reason),
        Some(ComputerUpgrade::Running) => Action::Running,
        Some(ComputerUpgrade::Failed { .. }) => Action::Retry,
        Some(ComputerUpgrade::Unknown) => Action::Current,
        _ if computer.outdated() => Action::Upgrade,
        _ => Action::Current,
    }
}

pub fn upgrade_count(report: &Computers) -> usize {
    report
        .computers
        .iter()
        .filter(|c| c.outdated() && matches!(action(c), Action::Upgrade | Action::Retry))
        .count()
}

pub fn queue_active(report: &Computers) -> bool {
    report
        .computers
        .iter()
        .any(|c| matches!(action(c), Action::Queued(_) | Action::Waiting(_)))
}

/// Bytes as GB with one decimal, or none when it is about whole.
pub fn gb(bytes: u64) -> String {
    let value = bytes as f64 / 1024_f64.powi(3);
    if value.fract() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

pub fn summary(report: &Computers) -> String {
    let count = report.computers.len();
    let running = report
        .computers
        .iter()
        .filter(|c| c.state == RuntimeState::Running)
        .count();
    let outdated = report.computers.iter().filter(|c| c.outdated()).count();
    let disk: u64 = report
        .computers
        .iter()
        .filter_map(|c| c.disk_host_bytes.or(c.disk_used_bytes))
        .sum();
    let mut text = format!(
        "{count} {} · {running} running · {outdated} outdated · {} GB disk",
        if count == 1 { "computer" } else { "computers" },
        gb(disk)
    );
    if let Some(rollback) = report.rollback_bytes.filter(|bytes| *bytes > 0) {
        text.push_str(&format!(", plus {} GB kept for rollback", gb(rollback)));
    }
    if let Some(host) = &report.host_disk {
        text.push_str(&format!(" · {} GB free on the server", gb(host.free_bytes)));
    }
    text
}

/// The host space a computer's disk holds beyond its files, once that is a
/// GB or more: the blocks its deleted files left behind.
fn host_line(computer: &Computer) -> Option<String> {
    let used = computer.disk_used_bytes?;
    let host = computer.disk_host_bytes?;
    (host.saturating_sub(used) >= 1 << 30).then(|| {
        format!(
            "Holds {} GB on the host for {} GB of files.",
            gb(host),
            gb(used)
        )
    })
}

/// The warning while the server's disk nears or passes its reserve, and
/// the stronger tone once it passed it.
fn server_line(report: &Computers, name: impl Fn(Uuid) -> String) -> Option<Notice> {
    let host = report.host_disk.as_ref()?;
    let room = format!(
        "{} GB free of {} GB, and {}% ({} GB) is kept in reserve",
        gb(host.free_bytes),
        gb(host.total_bytes),
        host.reserve_percent,
        gb(host.reserve_bytes)
    );
    let (mut text, tone) = match host.state {
        HostDiskState::Low => (
            format!(
                "The server's disk is getting full: {room}. Bots were asked to clean their \
                 computers."
            ),
            "warning",
        ),
        HostDiskState::Full => (
            format!(
                "The server's disk is almost full: {room}. New computers, upgrades and \
                 background work wait until there is room. Free space on the server, or ask a \
                 bot to delete files on its computer: the server gets that space back once the \
                 computer stops."
            ),
            "danger",
        ),
        HostDiskState::Ok | HostDiskState::Unknown => return None,
    };
    let largest: Vec<String> = host
        .largest
        .iter()
        .map(|used| format!("{} {} GB", name(used.bot_id), gb(used.bytes)))
        .collect();
    if !largest.is_empty() {
        text.push_str(&format!(" Largest: {}.", largest.join(", ")));
    }
    Some(Notice {
        text,
        tone: tone.into(),
    })
}

pub fn queue_line(report: &Computers, name: impl Fn(Uuid) -> String) -> Option<String> {
    if !queue_active(report) {
        return None;
    }
    let mut next = None;
    let mut waiting = Vec::new();
    let mut failed = Vec::new();
    let mut running = None;
    let mut total = 0;
    for computer in &report.computers {
        match &computer.upgrade {
            None => continue,
            Some(ComputerUpgrade::Running) => running = Some(name(computer.bot_id)),
            Some(ComputerUpgrade::Queued { position }) => {
                if next.as_ref().is_none_or(|(best, _)| position < best) {
                    next = Some((*position, name(computer.bot_id)));
                }
            }
            Some(ComputerUpgrade::Waiting { .. }) => waiting.push(name(computer.bot_id)),
            Some(ComputerUpgrade::Failed { .. }) => failed.push(name(computer.bot_id)),
            Some(ComputerUpgrade::Completed { .. } | ComputerUpgrade::Unknown) => continue,
        }
        total += 1;
    }
    let mut text = match running {
        Some(bot) => format!("Upgrading {bot}, 1 of {total}."),
        None => "Upgrade queue is waiting.".into(),
    };
    if let Some((_, bot)) = next {
        text.push_str(&format!(" {bot} is next."));
    }
    if !waiting.is_empty() {
        text.push_str(&format!(" Waiting: {}.", waiting.join(", ")));
    }
    if !failed.is_empty() {
        text.push_str(&format!(" Failed: {}.", failed.join(", ")));
    }
    Some(text)
}

/// An image's name and a short digest: `else-guest@305dd19efe58`.
pub fn image_label(image: &str) -> String {
    let name = image.rsplit('/').next().unwrap_or(image);
    match name.split_once("@sha256:") {
        Some((repo, digest)) => format!("{repo}@{}", digest.get(..12).unwrap_or(digest)),
        None => name.into(),
    }
}

pub fn ordinal(position: usize) -> String {
    let suffix = match (position % 100, position % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{position}{suffix}")
}

fn short_reason(reason: &str) -> String {
    let text = reason.trim().trim_end_matches('.');
    let text = text.strip_prefix("The bot is ").unwrap_or(text);
    if text.chars().count() > 30 {
        format!("{}…", text.chars().take(29).collect::<String>())
    } else {
        text.into()
    }
}

fn status(computer: &Computer) -> (&'static str, &'static str) {
    match &computer.upgrade {
        Some(ComputerUpgrade::Running) => return ("Upgrading", "info"),
        Some(ComputerUpgrade::Failed { .. }) => return ("Upgrade failed", "danger"),
        _ => {}
    }
    match computer.state {
        RuntimeState::Running => ("Running", "success"),
        RuntimeState::Stopped => ("Stopped", "muted"),
        RuntimeState::Starting | RuntimeState::Creating | RuntimeState::Resuming => {
            ("Starting", "info")
        }
        RuntimeState::Stopping => ("Stopping", "info"),
        RuntimeState::Pausing | RuntimeState::Paused => ("Paused", "muted"),
        RuntimeState::Missing | RuntimeState::Error => ("Error", "danger"),
        RuntimeState::Absent | RuntimeState::Unknown => ("Unknown", "muted"),
    }
}

pub fn last_used(computer: &Computer, now: DateTime<Utc>) -> String {
    let Some(at) = computer.last_used_at else {
        return "Not used yet".into();
    };
    let seconds = (now - at).num_seconds().max(0);
    if seconds < 60
        && computer.state == RuntimeState::Running
        && computer.desired_state == DesiredState::Auto
    {
        return "In use now".into();
    }
    if seconds < 60 {
        "Used just now".into()
    } else if seconds < 3600 {
        format!("Used {} min ago", seconds / 60)
    } else if seconds < 86400 {
        format!("Used {} h ago", seconds / 3600)
    } else {
        let days = seconds / 86400;
        format!("Used {days} {} ago", if days == 1 { "day" } else { "days" })
    }
}

fn ratio(used: u64, size: u64) -> Option<f64> {
    (size > 0).then(|| used as f64 / size as f64 * 100.)
}

/// `value` percent: `38.5%`, `40%`.
pub fn percent(value: f64) -> String {
    let rounded = (value * 10.).round() / 10.;
    if rounded.fract() == 0. {
        format!("{rounded:.0}%")
    } else {
        format!("{rounded:.1}%")
    }
}

/// One bar of a card: disk, CPU or memory.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Meter {
    pub label: String,
    pub value: String,
    /// How full, 0-100; none when not reported.
    pub percent: Option<f64>,
    /// Over 90%.
    pub warning: bool,
}

/// A line on a card, in its tone (`"danger"`, `"warning"`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Notice {
    pub text: String,
    pub tone: String,
}

/// One computer.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ComputerCard {
    pub bot: String,
    pub name: String,
    pub avatar_shape: String,
    pub avatar_color: String,
    /// `Running`, `Stopped`, `Upgrading`…
    pub status: String,
    /// `"success"`, `"info"`, `"muted"` or `"danger"`.
    pub tone: String,
    pub last_used: String,
    /// Its image, short (`else-guest@305dd19efe58`), and in full.
    pub image: String,
    pub image_full: String,
    /// The latest image, short, when this one is behind.
    pub latest: Option<String>,
    /// Its button: `Upgrade` or `Retry`; none when it has a pill.
    pub button: Option<String>,
    /// Its pill instead: `Queued · 2nd`, `Waiting: busy`, `Upgrading…`,
    /// `Up to date`.
    pub pill: Option<String>,
    /// The upgrade is copying its files.
    pub upgrading: Option<String>,
    pub meters: Vec<Meter>,
    pub notices: Vec<Notice>,
}

/// The pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ComputersState {
    /// `"loading"`, `"failed"`, `"unavailable"`, `"empty"` or `"ready"`.
    pub view: String,
    /// Why the last read failed.
    pub error: Option<String>,
    pub summary: String,
    /// The server's disk nears or passed its reserve.
    pub server_disk: Option<Notice>,
    pub queue: Option<String>,
    /// Upgrade all (`Upgrade all (2)`) or `Cancel remaining`, with what it
    /// does (`"upgradeAll"`, `"cancel"`).
    pub action: Option<String>,
    pub action_kind: String,
    pub action_disabled: bool,
    pub computers: Vec<ComputerCard>,
    /// The last command, under way or why it failed (unless its card
    /// says).
    pub request: Status,
}

fn name_of(bots: &Bots, id: Uuid) -> String {
    bots.list
        .iter()
        .find(|bot| bot.id == id)
        .map(|bot| bot.name.clone())
        .unwrap_or_else(|| "Unknown bot".into())
}

fn card(
    computer: &Computer,
    report: &Computers,
    bots: &Bots,
    error: Option<&str>,
    now: DateTime<Utc>,
) -> ComputerCard {
    let id = computer.bot_id;
    let name = name_of(bots, id);
    let avatar = bots
        .list
        .iter()
        .find(|bot| bot.id == id)
        .map(|bot| bot.avatar)
        .unwrap_or_default();
    let (status, tone) = status(computer);
    let latest_ref = computer
        .latest_image
        .as_deref()
        .or(report.latest_image.as_deref());
    let latest = latest_ref.map_or_else(|| "the latest image".into(), image_label);
    let (button, pill) = match action(computer) {
        Action::Upgrade => (Some("Upgrade".into()), None),
        Action::Retry => (Some("Retry".into()), None),
        Action::Queued(position) => (None, Some(format!("Queued · {}", ordinal(position)))),
        Action::Waiting(reason) => (None, Some(format!("Waiting: {}", short_reason(reason)))),
        Action::Running => (None, Some("Upgrading…".into())),
        Action::Current => (None, Some("Up to date".into())),
    };
    let upgrading = matches!(action(computer), Action::Running).then(|| {
        format!("Copying {name}'s files to a new computer on {latest}. The bot can't use its computer until this ends.")
    });
    let disk_percent = computer
        .disk_used_bytes
        .zip(computer.disk_size_bytes)
        .and_then(|(used, size)| ratio(used, size));
    let memory_percent = computer
        .memory_used_bytes
        .and_then(|used| ratio(used, computer.memory_limit_bytes));
    let meters = vec![
        Meter {
            label: "Disk".into(),
            value: computer
                .disk_used_bytes
                .map(|used| match computer.disk_size_bytes {
                    Some(size) => format!("{} / {} GB", gb(used), gb(size)),
                    None => format!("{} GB", gb(used)),
                })
                .unwrap_or_else(|| "—".into()),
            percent: disk_percent,
            warning: disk_percent.is_some_and(|p| p > 90.),
        },
        Meter {
            label: "CPU".into(),
            value: computer
                .cpu_percent
                .map(percent)
                .unwrap_or_else(|| "—".into()),
            percent: computer.cpu_percent,
            warning: false,
        },
        Meter {
            label: "Memory".into(),
            value: computer
                .memory_used_bytes
                .map(|used| format!("{} / {} GB", gb(used), gb(computer.memory_limit_bytes)))
                .unwrap_or_else(|| "—".into()),
            percent: memory_percent,
            warning: memory_percent.is_some_and(|p| p > 90.),
        },
    ];
    let mut notices = Vec::new();
    let notice = |text: String, tone: &str| Notice {
        text,
        tone: tone.into(),
    };
    if let Some((used, size)) = computer
        .disk_used_bytes
        .zip(computer.disk_size_bytes)
        .filter(|(used, size)| used > size)
    {
        notices.push(notice(
            format!(
                "{name}'s computer uses {} GB, over the usual {} GB. Nothing is blocked.",
                gb(used),
                gb(size)
            ),
            "warning",
        ));
    }
    if let Some(line) = host_line(computer) {
        notices.push(notice(line, "muted"));
    }
    match &computer.upgrade {
        Some(ComputerUpgrade::Failed { error }) => notices.push(notice(
            format!("Upgrade failed: {error} The bot stayed on its previous computer."),
            "danger",
        )),
        Some(ComputerUpgrade::Waiting { reason }) => notices.push(notice(
            format!("Waiting. {reason} The queue retries {name} after the others."),
            "warning",
        )),
        Some(ComputerUpgrade::Completed { unrestored_packages }) if !unrestored_packages.is_empty() => {
            notices.push(notice(
                format!(
                    "Upgraded. These packages couldn't be installed again: {}. Ask {name} to install them.",
                    unrestored_packages.join(", ")
                ),
                "warning",
            ))
        }
        _ => {}
    }
    if let Some(error) = error {
        notices.push(notice(error.to_owned(), "danger"));
    }
    ComputerCard {
        bot: id.to_string(),
        name,
        avatar_shape: wire_name(&avatar.shape),
        avatar_color: wire_name(&avatar.color),
        status: status.into(),
        tone: tone.into(),
        last_used: last_used(computer, now),
        image: image_label(&computer.image),
        image_full: computer.image.clone(),
        latest: computer
            .outdated()
            .then(|| latest_ref.map(image_label))
            .flatten(),
        button,
        pill,
        upgrading,
        meters,
        notices,
    }
}

/// The pane's state from the report, the bot list and the last command.
pub fn state(
    loaded: &Loaded<Availability>,
    bots: &Bots,
    request: &Request<Command>,
    now: DateTime<Utc>,
) -> ComputersState {
    let error = loaded
        .error()
        .map(|error| format!("Couldn't refresh computers. {error}"));
    let status = request_status(request);
    // An unconfirmed upgrade shows on its computer's card; any other
    // problem above the cards.
    let card_error = match (request.unconfirmed_op(), &status.problem) {
        (Some(Command::Upgrade(bot)), Some(problem)) => Some((*bot, problem.clone())),
        _ => None,
    };
    let mut status = status;
    if card_error.is_some() {
        status.problem = None;
    }
    let report = match loaded.value() {
        None => {
            return ComputersState {
                view: if matches!(loaded, Loaded::Loading) {
                    "loading"
                } else {
                    "failed"
                }
                .into(),
                error,
                request: status,
                ..Default::default()
            };
        }
        Some(Availability::Unavailable) => {
            return ComputersState {
                view: "unavailable".into(),
                error,
                request: status,
                ..Default::default()
            };
        }
        Some(Availability::Available(report)) => report,
    };
    if report.computers.is_empty() {
        return ComputersState {
            view: "empty".into(),
            error,
            request: status,
            ..Default::default()
        };
    }
    let queued = queue_active(report);
    let count = upgrade_count(report);
    ComputersState {
        view: "ready".into(),
        error,
        summary: summary(report),
        server_disk: server_line(report, |id| name_of(bots, id)),
        queue: queue_line(report, |id| name_of(bots, id)),
        action: Some(if queued {
            "Cancel remaining".into()
        } else {
            format!("Upgrade all ({count})")
        }),
        action_kind: if queued { "cancel" } else { "upgradeAll" }.into(),
        action_disabled: status.busy || (!queued && count == 0),
        computers: report
            .computers
            .iter()
            .map(|computer| {
                let error = card_error
                    .as_ref()
                    .filter(|(bot, _)| *bot == computer.bot_id)
                    .map(|(_, problem)| problem.as_str());
                card(computer, report, bots, error, now)
            })
            .collect(),
        request: status,
    }
}

/// Settings › Computers.
#[module]
pub struct ComputersPane;

#[module]
impl ComputersPane {
    /// Opens the pane: reads the computers now and every 3 seconds while
    /// it shows. The page's lease.
    pub fn open(_cx: &mut ModuleCx) -> Result<Lease, String> {
        session::current()?;
        OPEN.open((), || {
            let poll = Poll::new();
            poll.start(fetch, |_| REFRESH);
            Ok(Open {
                poll,
                request: signal(Request::Idle),
            })
        })
    }

    /// Ends the page's `lease`; the last stops the reads.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        OPEN.release(lease);
    }

    /// The pane, live.
    pub fn state(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<ComputersState>, String> {
        let lent = OPEN.leased(lease)?;
        let (loaded, request) = (lent.poll.loaded, lent.request);
        Ok(lent.page().run(move || {
            computed(move || {
                let bots = session::bots().get();
                state(&loaded.get(), &bots, &request.get(), Utc::now())
            })
        }))
    }

    /// Upgrades `bot`'s computer (`"upgrade"`), every outdated one
    /// (`"upgradeAll"`), or cancels the rest of the queue (`"cancel"`).
    /// Each is safe to repeat; an unknown outcome is shown as one.
    pub fn command(kind: String, bot: Option<String>, _cx: &mut ModuleCx) -> Result<(), String> {
        let command = match (kind.as_str(), bot) {
            ("upgrade", Some(bot)) => Command::Upgrade(parse_id(&bot, "bot")?),
            ("upgradeAll", _) => Command::UpgradeAll,
            ("cancel", _) => Command::CancelRemaining,
            _ => return Err(format!("Unknown computers command `{kind}`.")),
        };
        let scope = OPEN.get(&())?;
        let poll = scope.poll.clone();
        let client = session::current()?.client.clone();
        scope.owner().run(|| {
            session::submit(
                scope.request,
                command,
                move |command| async move {
                    match command {
                        Command::Upgrade(bot) => client.upgrade_computer(bot).await,
                        Command::UpgradeAll => client.upgrade_all_computers().await.map(|_| ()),
                        Command::CancelRemaining => {
                            client.cancel_computer_upgrades().await.map(|_| ())
                        }
                    }
                },
                move |()| {
                    spawn(async move { poll.read(&fetch).await });
                },
            );
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn computer(id: u128, upgrade: serde_json::Value) -> Computer {
        serde_json::from_value(json!({
            "bot_id": Uuid::from_u128(id), "state": "running", "desired_state": "auto",
            "image": "else-guest:3", "latest_image": "else-guest:4", "upgrade": upgrade,
            "disk_used_bytes": 13314398208u64, "disk_size_bytes": 34359738368u64,
            "cpus": 2, "cpu_percent": 38.5, "memory_used_bytes": 2254857830u64,
            "memory_limit_bytes": 4294967296u64, "last_used_at": null
        }))
        .unwrap()
    }

    fn report() -> Computers {
        Computers {
            latest_image: Some("else-guest:4".into()),
            rollback_bytes: Some(19650000000),
            host_disk: None,
            computers: vec![
                computer(1, json!({"state":"running"})),
                computer(2, json!({"state":"queued","position":2})),
                computer(3, json!({"state":"waiting","reason":"Busy"})),
                computer(4, json!({"state":"failed","error":"No disk"})),
            ],
        }
    }

    fn bots() -> Bots {
        let list = ["Ledger", "Scout", "Ada", "Mira"]
            .iter()
            .enumerate()
            .map(|(at, name)| {
                serde_json::from_value(json!({
                    "id": Uuid::from_u128(at as u128 + 1), "name": name,
                    "avatar": {"shape": "star", "color": "blue"},
                    "created_at": "2026-11-01T00:00:00Z", "updated_at": "2026-11-01T00:00:00Z"
                }))
                .unwrap()
            })
            .collect();
        Bots {
            loaded: true,
            list,
            ..Default::default()
        }
    }

    #[test]
    fn the_summary_and_queue_follow_the_report() {
        let mut report = report();
        assert_eq!(
            summary(&report),
            "4 computers · 4 running · 4 outdated · 49.6 GB disk, plus 18.3 GB kept for rollback"
        );
        assert_eq!(
            queue_line(&report, |id| name_of(&bots(), id)).unwrap(),
            "Upgrading Ledger, 1 of 4. Scout is next. Waiting: Ada. Failed: Mira."
        );
        assert_eq!(upgrade_count(&report), 1);
        report.computers[1].upgrade = None;
        report.computers[2].upgrade = None;
        assert!(queue_line(&report, |_| "Bot".into()).is_none());
    }

    #[test]
    fn a_disk_holding_a_gb_more_than_its_files_shows_both() {
        let mut computer = computer(1, json!(null));
        assert_eq!(host_line(&computer), None, "an older server");
        computer.disk_host_bytes = Some(13314398208 + (1 << 30) - 1);
        assert_eq!(host_line(&computer), None);
        computer.disk_host_bytes = Some(40 << 30);
        assert_eq!(
            host_line(&computer).as_deref(),
            Some("Holds 40 GB on the host for 12.4 GB of files.")
        );
    }

    #[test]
    fn the_server_disk_warns_near_its_reserve() {
        let mut report = report();
        let names = |id: Uuid| ["Ledger", "Scout", "Ada", "Mira"][id.as_u128() as usize - 1].into();
        let used = |id, bytes| else_wire::computers::HostDiskUse {
            bot_id: Uuid::from_u128(id),
            bytes,
        };
        let host = |state| else_wire::computers::HostDisk {
            state,
            free_bytes: 30 << 30,
            total_bytes: 400 << 30,
            reserve_bytes: 40 << 30,
            reserve_percent: 10,
            largest: vec![used(3, 20 << 30), used(1, 13314398208)],
        };
        report.host_disk = Some(host(HostDiskState::Ok));
        assert_eq!(server_line(&report, names), None);
        assert!(summary(&report).ends_with(" · 30 GB free on the server"));
        report.host_disk = Some(host(HostDiskState::Full));
        assert_eq!(
            server_line(&report, names).unwrap(),
            Notice {
                text: "The server's disk is almost full: 30 GB free of 400 GB, and 10% (40 GB) is kept \
                 in reserve. New computers, upgrades and background work wait until there is \
                 room. Free space on the server, or ask a bot to delete files on its computer: the \
                 server gets that space back once the computer stops. Largest: Ada 20 GB, Ledger \
                 12.4 GB."
                    .into(),
                tone: "danger".into(),
            }
        );
        report.host_disk = Some(host(HostDiskState::Low));
        assert_eq!(server_line(&report, names).unwrap().tone, "warning");
        report.host_disk = None;
        assert_eq!(server_line(&report, names), None);
    }

    #[test]
    fn cards_read_as_the_desktop_words_them() {
        let loaded = Loaded::Ready(Availability::Available(report()));
        let state = state(&loaded, &bots(), &Request::Idle, Utc::now());
        assert_eq!(state.view, "ready");
        assert_eq!(
            (state.action.as_deref(), state.action_kind.as_str()),
            (Some("Cancel remaining"), "cancel")
        );
        let [running, queued, waiting, failed] = &state.computers[..] else {
            panic!("four cards");
        };
        assert_eq!(
            (running.status.as_str(), running.pill.as_deref()),
            ("Upgrading", Some("Upgrading…"))
        );
        assert_eq!(
            running.upgrading.as_deref(),
            Some(
                "Copying Ledger's files to a new computer on else-guest:4. The bot can't use its computer until this ends."
            )
        );
        assert_eq!(queued.pill.as_deref(), Some("Queued · 2nd"));
        assert_eq!(
            waiting.notices[0].text,
            "Waiting. Busy The queue retries Ada after the others."
        );
        assert_eq!(
            (failed.button.as_deref(), failed.tone.as_str()),
            (Some("Retry"), "danger")
        );
        assert_eq!(
            running
                .meters
                .iter()
                .map(|m| m.value.as_str())
                .collect::<Vec<_>>(),
            ["12.4 / 32 GB", "38.5%", "2.1 / 4 GB"]
        );
    }

    #[test]
    fn an_unconfirmed_upgrade_shows_on_its_card_and_a_failed_read_keeps_the_cards() {
        let mut loaded = Loaded::Ready(Availability::Available(report()));
        loaded.settle(Err("Offline.".into()));
        let request = Request::Unconfirmed {
            op: Command::Upgrade(Uuid::from_u128(4)),
            error: "The server did not answer.".into(),
        };
        let state = state(&loaded, &bots(), &request, Utc::now());
        assert_eq!(
            state.error.as_deref(),
            Some("Couldn't refresh computers. Offline.")
        );
        assert_eq!(state.computers.len(), 4);
        assert_eq!(
            state.computers[3].notices.last().unwrap().text,
            "The server did not answer. It may have gone through; trying again is safe."
        );
        assert_eq!(state.view, "ready");
        let none = state_of(Loaded::Ready(Availability::Unavailable));
        assert_eq!(none.view, "unavailable");
        let empty = state_of(Loaded::Ready(Availability::Available(Computers {
            latest_image: None,
            rollback_bytes: None,
            host_disk: None,
            computers: vec![],
        })));
        assert_eq!(empty.view, "empty");
    }

    fn state_of(loaded: Loaded<Availability>) -> ComputersState {
        state(&loaded, &bots(), &Request::Idle, Utc::now())
    }

    #[test]
    fn last_use_image_labels_and_ordinals() {
        let now = Utc::now();
        let mut computer = computer(1, json!(null));
        assert_eq!(last_used(&computer, now), "Not used yet");
        computer.last_used_at = Some(now - chrono::Duration::seconds(10));
        assert_eq!(last_used(&computer, now), "In use now");
        computer.last_used_at = Some(now - chrono::Duration::hours(3));
        assert_eq!(last_used(&computer, now), "Used 3 h ago");
        computer.last_used_at = Some(now - chrono::Duration::days(1));
        assert_eq!(last_used(&computer, now), "Used 1 day ago");
        assert_eq!(
            image_label(
                "ghcr.io/else-bot/else-guest@sha256:305dd19efe5856762299e5f4554a02a5ccb893107aa"
            ),
            "else-guest@305dd19efe58"
        );
        assert_eq!(
            image_label("ghcr.io/else-bot/else-guest:src-4cc9"),
            "else-guest:src-4cc9"
        );
        for (number, text) in [
            (1, "1st"),
            (2, "2nd"),
            (3, "3rd"),
            (11, "11th"),
            (12, "12th"),
            (21, "21st"),
        ] {
            assert_eq!(ordinal(number), text);
        }
    }
}
