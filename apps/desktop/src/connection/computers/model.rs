use else_wire::computers::{Computer, ComputerUpgrade, Computers, HostDiskState, RuntimeState};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action<'a> {
    Upgrade,
    Retry,
    Queued(usize),
    Waiting(&'a str),
    Running,
    Current,
}

pub(super) fn action(computer: &Computer) -> Action<'_> {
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

pub(super) fn upgrade_count(report: &Computers) -> usize {
    report
        .computers
        .iter()
        .filter(|computer| {
            computer.outdated() && matches!(action(computer), Action::Upgrade | Action::Retry)
        })
        .count()
}

pub(super) fn queue_active(report: &Computers) -> bool {
    report
        .computers
        .iter()
        .any(|computer| matches!(action(computer), Action::Queued(_) | Action::Waiting(_)))
}

pub(super) fn gb(bytes: u64) -> String {
    let value = bytes as f64 / 1024_f64.powi(3);
    if value.fract() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

pub(super) fn summary(report: &Computers) -> String {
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
pub(super) fn host_line(computer: &Computer) -> Option<String> {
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
/// whether it passed it.
pub(super) fn server_line(
    report: &Computers,
    name: impl Fn(uuid::Uuid) -> String,
) -> Option<(String, bool)> {
    let host = report.host_disk.as_ref()?;
    let room = format!(
        "{} GB free of {} GB, and {}% ({} GB) is kept in reserve",
        gb(host.free_bytes),
        gb(host.total_bytes),
        host.reserve_percent,
        gb(host.reserve_bytes)
    );
    let (mut text, full) = match host.state {
        HostDiskState::Low => (
            format!(
                "The server's disk is getting full: {room}. Bots were asked to clean their \
                 computers."
            ),
            false,
        ),
        HostDiskState::Full => (
            format!(
                "The server's disk is almost full: {room}. New computers, upgrades and \
                 background work wait until there is room. Free space on the server, or ask a \
                 bot to delete files on its computer: the server gets that space back once the \
                 computer stops, unless it was restored from a backup."
            ),
            true,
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
    Some((text, full))
}

pub(super) fn queue_line(
    report: &Computers,
    name: impl Fn(uuid::Uuid) -> String,
) -> Option<String> {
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

pub(super) fn image_label(image: &str) -> String {
    let name = image.rsplit('/').next().unwrap_or(image);
    match name.split_once("@sha256:") {
        Some((repo, digest)) => format!("{repo}@{}", digest.get(..12).unwrap_or(digest)),
        None => name.into(),
    }
}

pub(super) fn ordinal(position: usize) -> String {
    let suffix = match (position % 100, position % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{position}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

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

    #[test]
    fn computers_summary_and_queue_follow_snapshot_states() {
        let mut report = report();
        assert_eq!(
            summary(&report),
            "4 computers · 4 running · 4 outdated · 49.6 GB disk, plus 18.3 GB kept for rollback"
        );
        assert_eq!(
            queue_line(&report, |id| ["Ledger", "Scout", "Ada", "Mira"]
                [id.as_u128() as usize - 1]
                .into())
            .unwrap(),
            "Upgrading Ledger, 1 of 4. Scout is next. Waiting: Ada. Failed: Mira."
        );
        assert_eq!(upgrade_count(&report), 1);
        report.rollback_bytes = Some(0);
        assert!(!summary(&report).contains("rollback"));
        report.rollback_bytes = None;
        assert!(!summary(&report).contains("rollback"));
        report.computers[1].upgrade = None;
        report.computers[2].upgrade = None;
        assert!(!queue_active(&report));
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
            (
                "The server's disk is almost full: 30 GB free of 400 GB, and 10% (40 GB) is kept \
                 in reserve. New computers, upgrades and background work wait until there is \
                 room. Free space on the server, or ask a bot to delete files on its computer: the \
                 server gets that space back once the computer stops, unless it was restored from \
                 a backup. Largest: Ada 20 GB, Ledger 12.4 GB."
                    .into(),
                true
            )
        );
        report.host_disk = Some(host(HostDiskState::Low));
        assert!(!server_line(&report, names).unwrap().1);
        report.host_disk = None;
        assert_eq!(server_line(&report, names), None);
    }

    #[test]
    fn computers_actions_cover_upgrade_retry_and_queue_states() {
        let report = report();
        assert_eq!(action(&report.computers[0]), Action::Running);
        assert_eq!(action(&report.computers[1]), Action::Queued(2));
        assert_eq!(action(&report.computers[2]), Action::Waiting("Busy"));
        assert_eq!(action(&report.computers[3]), Action::Retry);
        let mut computer = computer(1, json!(null));
        assert_eq!(action(&computer), Action::Upgrade);
        computer.upgrade = Some(ComputerUpgrade::Completed {
            unrestored_packages: vec![],
        });
        assert_eq!(action(&computer), Action::Upgrade);
        computer.image = "else-guest:4".into();
        assert_eq!(action(&computer), Action::Current);
        computer.latest_image = None;
        assert_eq!(action(&computer), Action::Current);
        for (number, text) in [
            (1, "1st"),
            (2, "2nd"),
            (3, "3rd"),
            (11, "11th"),
            (12, "12th"),
            (13, "13th"),
            (21, "21st"),
        ] {
            assert_eq!(ordinal(number), text);
        }
    }

    #[test]
    fn image_labels_keep_the_name_and_a_short_digest() {
        for (image, label) in [
            (
                "ghcr.io/else-bot/else-guest@sha256:305dd19efe5856762299e5f4554a02a5ccb893107aa",
                "else-guest@305dd19efe58",
            ),
            ("else-guest@sha256:f1bee6", "else-guest@f1bee6"),
            ("else-guest@sha256:0123456789aé", "else-guest@0123456789aé"),
            ("else-guest:4", "else-guest:4"),
            (
                "ghcr.io/else-bot/else-guest:src-4cc9",
                "else-guest:src-4cc9",
            ),
        ] {
            assert_eq!(image_label(image), label);
        }
    }
}
