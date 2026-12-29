//! What the bot list shows for each bot, decided from the server's bot
//! record alone so the list stays a plain function of `GET /v1/bots`.

use chrono::{DateTime, Datelike as _, Local, Utc};
use std::collections::HashSet;

use else_client::layout::Layout;
use else_client::turn_status::waiting_for;
use else_wire::bots::{Avatar, Bot, Category, Phase, ReplyPosition, SidebarStatus, WaitingOn};
use uuid::Uuid;

/// The line under a bot's name, most urgent first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The bot waits on the owner: an answer, an approval, a key.
    NeedsYou {
        need: Need,
        preview: String,
    },
    Working,
    Problem(String),
    /// The newest reply's preview.
    Preview(String),
    Empty,
}

/// What a waiting bot asks of the owner, as the desktop's sidebar names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Answer,
    Approval,
    Takeover,
    Credentials,
}

impl Need {
    /// The sidebar's short label ("Needs approval").
    pub fn label(self) -> &'static str {
        match self {
            Self::Answer => "Answer needed",
            Self::Approval => "Needs approval",
            Self::Takeover => "Needs your help",
            Self::Credentials => "Needs credentials",
        }
    }

    /// Its name for TSX (`"approval"`), which picks the icon.
    pub fn name(self) -> &'static str {
        match self {
            Self::Answer => "answer",
            Self::Approval => "approval",
            Self::Takeover => "takeover",
            Self::Credentials => "credentials",
        }
    }
}

/// Where the owner is in reading a bot's chat, whether or not the list
/// shows it (a muted bot never looks unread).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// Unread; marking it read goes through its newest reply, when it has one.
    Unread {
        newest: Option<ReplyPosition>,
    },
    Read,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRow {
    pub id: Uuid,
    pub name: String,
    pub avatar: Avatar,
    pub status: Status,
    pub unread: bool,
    pub reading: Reading,
    pub muted: bool,
    pub last_message_at: Option<DateTime<Utc>>,
    /// Since when it has waited on the owner, when the server says.
    pub waiting_since: Option<DateTime<Utc>>,
}

impl BotRow {
    pub fn of(bot: &Bot) -> Self {
        let status = match &bot.sidebar_status {
            Some(
                SidebarStatus::WaitingForAnswer { preview, .. }
                | SidebarStatus::NeedsYou { preview, .. },
            ) => Status::NeedsYou {
                need: Need::Answer,
                preview: one_line(preview),
            },
            Some(SidebarStatus::NeedsApproval { preview, .. }) => Status::NeedsYou {
                need: Need::Approval,
                preview: one_line(preview),
            },
            Some(SidebarStatus::NeedsTakeover { preview, .. }) => Status::NeedsYou {
                need: Need::Takeover,
                preview: one_line(preview),
            },
            Some(SidebarStatus::NeedsCredentials { preview, .. }) => Status::NeedsYou {
                need: Need::Credentials,
                preview: one_line(preview),
            },
            Some(SidebarStatus::Failed) => Status::Problem("The last reply failed".into()),
            Some(SidebarStatus::Uncertain) => {
                Status::Problem("The last reply's outcome is unknown".into())
            }
            _ if bot.activity.as_ref().is_some_and(|a| {
                matches!(a.phase, Phase::Queued | Phase::Working | Phase::Cancelling)
            }) =>
            {
                Status::Working
            }
            _ => match bot.read_state.as_ref().and_then(|r| r.latest.as_ref()) {
                Some(latest) if !latest.preview.trim().is_empty() => {
                    Status::Preview(latest.plain_preview())
                }
                _ => Status::Empty,
            },
        };
        let reading = match &bot.read_state {
            Some(read) if read.unread => Reading::Unread {
                newest: read.latest.as_ref().map(|latest| latest.position),
            },
            _ => Reading::Read,
        };
        let unread = reading != Reading::Read && !bot.silenced();
        Self {
            id: bot.id,
            name: bot.name.clone(),
            avatar: bot.avatar,
            status,
            unread,
            reading,
            muted: bot.muted,
            last_message_at: bot.last_message_at,
            waiting_since: bot.waiting().and_then(|waiting| waiting.since),
        }
    }

    /// What it asks of the owner, while it waits on them.
    pub fn need(&self) -> Option<Need> {
        match self.status {
            Status::NeedsYou { need, .. } => Some(need),
            _ => None,
        }
    }

    pub fn needs_you(&self) -> bool {
        matches!(self.status, Status::NeedsYou { .. })
    }

    pub fn subtitle(&self) -> String {
        match &self.status {
            Status::NeedsYou { preview, .. } => {
                if preview.is_empty() {
                    "Waiting for you".into()
                } else {
                    preview.clone()
                }
            }
            Status::Working => "Working…".into(),
            Status::Problem(text) | Status::Preview(text) => text.clone(),
            Status::Empty => "No replies yet".into(),
        }
    }
}

/// What a row of the desktop's sidebar says under the bot's name, as the
/// GPUI sidebar decides it (`sidebar/status.rs`): its kind picks the icon
/// and the tone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Message,
    Working,
    /// Parked on tasks other bots are doing or on its own jobs; nothing for
    /// the owner to do.
    Waiting,
    Queued,
    Answer,
    Approval,
    Takeover,
    HasComputer,
    Credentials,
    Stopping,
    Stopped,
    Failed,
    Uncertain,
    Deleting,
}

impl Kind {
    /// Its name for TSX (`"has_computer"`), which picks the icon and tone.
    pub fn name(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Queued => "queued",
            Self::Answer => "answer",
            Self::Approval => "approval",
            Self::Takeover => "takeover",
            Self::HasComputer => "has_computer",
            Self::Credentials => "credentials",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
            Self::Deleting => "deleting",
        }
    }
}

/// What a parked bot shows: `Waiting for Dev · 3 tasks`, `Waiting on 2
/// jobs`, `Waiting for Dev and a job`.
pub fn waiting_label(waiting: &WaitingOn) -> String {
    let names: Vec<&str> = waiting.bots.iter().map(|b| b.name.as_str()).collect();
    let tasks = waiting.bots.iter().map(|b| b.tasks as usize).sum();
    waiting_for(&names, tasks, waiting.jobs as usize)
}

/// The sidebar's line under a bot's name: its kind and its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subtitle {
    pub kind: Kind,
    pub text: String,
}

impl Subtitle {
    /// `connected`: the live connection is up, else what it says is the
    /// last known state. `stopping`: this app sent a stop for the turn at
    /// work.
    pub fn new(bot: &Bot, connected: bool, stopping: bool) -> Self {
        let mut subtitle = Self::current(bot, stopping);
        if !connected && subtitle.kind != Kind::Message {
            subtitle.text = format!("Last known · {}", subtitle.text);
        }
        subtitle
    }

    fn current(bot: &Bot, stopping: bool) -> Self {
        let label = |kind, text: &str| Self {
            kind,
            text: text.to_owned(),
        };
        if let Some(cleanup) = &bot.cleanup {
            return if cleanup.error.is_some() {
                label(Kind::Failed, "Deletion failed")
            } else {
                label(Kind::Deleting, "Deleting…")
            };
        }
        let phase = bot.activity.as_ref().map(|activity| activity.phase);
        if stopping || phase == Some(Phase::Cancelling) {
            return label(Kind::Stopping, "Stopping…");
        }
        match &bot.sidebar_status {
            Some(SidebarStatus::WaitingForAnswer { preview, .. }) => {
                return label(Kind::Answer, &format!("Waiting for you · {preview}"));
            }
            Some(SidebarStatus::NeedsApproval { preview, .. }) => {
                return label(Kind::Approval, &format!("Needs approval · {preview}"));
            }
            Some(SidebarStatus::NeedsTakeover { preview, .. }) => {
                return label(Kind::Takeover, &format!("Take over · {preview}"));
            }
            Some(SidebarStatus::NeedsYou { preview, .. }) => {
                return label(Kind::Answer, &format!("Needs you · {preview}"));
            }
            Some(SidebarStatus::NeedsCredentials { preview, .. }) => {
                return label(Kind::Credentials, &format!("Needs credentials · {preview}"));
            }
            Some(SidebarStatus::HasComputer { .. }) => {
                return label(Kind::HasComputer, "You have the computer");
            }
            _ => {}
        }
        if let Some(activity) = &bot.activity {
            match activity.phase {
                Phase::Working => {
                    let (kind, text) = match &activity.waiting_on {
                        Some(waiting) => (Kind::Waiting, waiting_label(waiting)),
                        None => (Kind::Working, "Working".to_owned()),
                    };
                    return label(kind, &queued(text, activity.queued_count));
                }
                Phase::Queued => {
                    return label(Kind::Queued, &format!("{} queued", activity.queued_count));
                }
                Phase::Idle | Phase::Cancelling | Phase::Unknown => {}
            }
        }
        match &bot.sidebar_status {
            Some(SidebarStatus::Failed) => label(Kind::Failed, "Task failed"),
            Some(SidebarStatus::Stopped) => label(Kind::Stopped, "Stopped"),
            Some(SidebarStatus::Uncertain) => label(Kind::Uncertain, "Result uncertain"),
            _ => {
                let text = match &bot.read_state {
                    Some(state) => match &state.latest {
                        Some(latest) => {
                            let text = latest.plain_preview();
                            if text.is_empty() {
                                "No text in last reply".to_owned()
                            } else {
                                text
                            }
                        }
                        None => "No replies yet".to_owned(),
                    },
                    None => "No message preview".to_owned(),
                };
                label(Kind::Message, &text)
            }
        }
    }
}

impl Subtitle {
    /// What the row shows: a need in its short words, as the GPUI sidebar
    /// draws it, else the text.
    pub fn row_text(&self) -> String {
        match self.kind {
            Kind::Answer => "Answer needed".to_owned(),
            Kind::Approval => "Needs approval".to_owned(),
            Kind::Credentials => "Needs credentials".to_owned(),
            Kind::Takeover => "Needs your help".to_owned(),
            _ => self.text.clone(),
        }
    }
}

fn queued(text: String, count: u32) -> String {
    if count > 0 {
        format!("{text} · {count} queued")
    } else {
        text
    }
}

/// Where the bot stands, under its name in the conversation's header, as
/// the GPUI app writes it: waiting on the owner, the computer handed over,
/// the bots and jobs it waits on, working, queued, stopping, or at rest.
pub fn header_status(bot: &Bot, main: bool) -> String {
    let idle = || if main { "Main assistant" } else { "Idle" }.to_owned();
    if bot.waiting().is_some() {
        return "Waiting for you".to_owned();
    }
    let Some(activity) = &bot.activity else {
        return idle();
    };
    if activity.phase == Phase::Working
        && matches!(bot.sidebar_status, Some(SidebarStatus::HasComputer { .. }))
    {
        return "You have the computer".to_owned();
    }
    let working = match &activity.waiting_on {
        Some(waiting) => waiting_label(waiting),
        None => "Working".into(),
    };
    match activity.phase {
        Phase::Working => queued(working, activity.queued_count),
        Phase::Queued => format!("{} queued", activity.queued_count),
        Phase::Cancelling => "Stopping…".into(),
        Phase::Idle | Phase::Unknown => idle(),
    }
}

/// The bots `bot` waits on, each once and at most three, among `bots`:
/// the faces before its status. None while it waits on the owner.
pub fn waited_on<'a>(bot: &Bot, bots: &'a [Bot]) -> Vec<&'a Bot> {
    let Some(waiting) = bot
        .activity
        .as_ref()
        .and_then(|a| a.waiting_on.as_ref())
        .filter(|_| bot.waiting().is_none())
    else {
        return Vec::new();
    };
    let mut shown: Vec<&Bot> = Vec::new();
    for id in waiting.bots.iter().map(|b| b.id) {
        if shown.len() < 3
            && !shown.iter().any(|b| b.id == id)
            && let Some(face) = bots.iter().find(|b| b.id == id)
        {
            shown.push(face);
        }
    }
    shown
}

/// The eye beside a watching bot's name: "Watching 2 things"; empty for
/// none.
pub fn watching_label(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "Watching 1 thing".to_owned(),
        n => format!("Watching {n} things"),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether `incoming` may replace `shown`: not when it is an older copy of
/// the bot's metadata, such as a slow answer landing after a live update.
pub fn is_newer(shown: &Bot, incoming: &Bot) -> bool {
    match (shown.metadata_revision, incoming.metadata_revision) {
        (Some(shown), Some(incoming)) => incoming >= shown,
        _ => true,
    }
}

/// One line of the bot list: a section's header, a bot, or an open
/// category's "No bots".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// A category's header; `None` is the unassigned bots, the waiting
    /// section has no category and its own key.
    Header {
        key: String,
        category: Option<Uuid>,
        title: String,
        count: usize,
        collapsible: bool,
    },
    /// A bot, keyed by its section, since a waiting bot also shows in its
    /// category. `group` is the category section it is listed in (`None`
    /// inside: Unassigned), which a bot dropped on it moves to; none for
    /// the main bot, the waiting ones, and a list without categories.
    Bot {
        key: String,
        row: BotRow,
        group: Option<Option<Uuid>>,
    },
    /// An open category without bots, in the sidebar: a bot dropped on it
    /// moves there.
    Empty { key: String, category: Uuid },
}

/// Which app lays the list out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListStyle {
    /// The phone's list: the waiting section headed only among categories,
    /// listed once without them, bots being deleted left out.
    Phone,
    /// The desktop's sidebar, as the GPUI app draws it: "Needs you" heads
    /// the waiting bots, each category lists all of its bots again, a bot
    /// being deleted stays (dimmed), and an open empty category says so.
    Sidebar,
}

/// The bot list as the apps lay it out (else_client::layout): the main
/// bot, the bots waiting on the owner oldest request first, then each
/// category in the owner's order and the unassigned bots. Without
/// categories the bots follow the waiting ones without headers. A
/// collapsed category keeps its header.
pub fn lines(
    bots: &[Bot],
    categories: &[Category],
    main: Option<Uuid>,
    collapsed: &HashSet<Option<Uuid>>,
    style: ListStyle,
) -> Vec<Line> {
    let layout = Layout::new(categories, bots, main).without_empty_unassigned();
    let grouped = !categories.is_empty();
    let sidebar = style == ListStyle::Sidebar;
    let shown = |b: &&Bot| sidebar || b.is_active();
    let bot = |section: &str, bot: &Bot, group: Option<Option<Uuid>>| Line::Bot {
        key: format!("{section}-{}", bot.id),
        row: BotRow::of(bot),
        group,
    };
    let mut lines: Vec<Line> = layout
        .pinned
        .filter(|b| b.is_active())
        .map(|b| bot("main", b, None))
        .into_iter()
        .collect();
    let waiting: Vec<&Bot> = layout
        .waiting
        .iter()
        .copied()
        .filter(|b| b.is_active())
        .collect();
    if !waiting.is_empty() && (grouped || sidebar) {
        lines.push(Line::Header {
            key: "waiting".into(),
            category: None,
            title: if sidebar {
                "Needs you"
            } else {
                "Waiting on you"
            }
            .into(),
            count: waiting.len(),
            collapsible: false,
        });
    }
    lines.extend(waiting.iter().map(|b| bot("waiting", b, None)));
    for group in &layout.groups {
        let listed: Vec<&Bot> = group.bots.iter().copied().filter(shown).collect();
        let category = group.category.map(|c| c.id);
        // Unassigned shows only with a bot in it; on the phone a deleted
        // bot's record does not count.
        if category.is_none() && listed.is_empty() {
            continue;
        }
        let section = category.map_or_else(|| "unassigned".to_owned(), |id| id.to_string());
        if grouped {
            lines.push(Line::Header {
                key: format!("header-{section}"),
                category,
                title: group
                    .category
                    .map_or_else(|| "Unassigned".to_owned(), |c| c.name.clone()),
                count: listed.len(),
                collapsible: true,
            });
            if collapsed.contains(&category) {
                continue;
            }
            if let Some(category) = category.filter(|_| sidebar && listed.is_empty()) {
                lines.push(Line::Empty {
                    key: format!("empty-{section}"),
                    category,
                });
            }
        } else if !sidebar {
            // Ungrouped, the phone lists a waiting bot once, above the rest.
            lines.extend(
                listed
                    .iter()
                    .filter(|b| !waiting.iter().any(|w| w.id == b.id))
                    .map(|b| bot(&section, b, None)),
            );
            continue;
        }
        let group = grouped.then_some(category);
        lines.extend(listed.iter().map(|b| bot(&section, b, group)));
    }
    lines
}

/// A message time as iOS lists show it: the time today, "Yesterday", the
/// weekday within a week, else the date.
pub fn time_label(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let at = at.with_timezone(&Local);
    let now = now.with_timezone(&Local);
    let days = now
        .date_naive()
        .signed_duration_since(at.date_naive())
        .num_days();
    match days {
        ..=0 => at.format("%H:%M").to_string(),
        1 => "Yesterday".into(),
        2..=6 => at.format("%A").to_string(),
        _ if at.year() == now.year() => at.format("%-d %b").to_string(),
        _ => at.format("%-d/%-m/%y").to_string(),
    }
}

/// How long a bot has waited on the owner, as the desktop's sidebar shows
/// it at the end of its name's line: "now", "5m", "3h", "25d".
pub fn waited(since: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let minutes = (now - since).num_minutes().max(0);
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

/// The active bots whose name holds `query`, ignoring case, in the list's
/// order (main first, then waiting and newest), without category headers.
pub fn found(bots: &[Bot], main: Option<Uuid>, query: &str) -> Vec<Line> {
    let query = query.trim().to_lowercase();
    lines(bots, &[], main, &HashSet::new(), ListStyle::Phone)
        .into_iter()
        .filter(|line| match line {
            Line::Bot { row, .. } => row.name.to_lowercase().contains(&query),
            Line::Header { .. } | Line::Empty { .. } => false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bot(name: &str, extra: serde_json::Value) -> Bot {
        let mut value = json!({
            "id": Uuid::new_v4(), "name": name, "avatar": { "shape": "star", "color": "green" },
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    fn names(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| match line {
                Line::Header { title, .. } => format!("# {title}"),
                Line::Bot { row, .. } => row.name.clone(),
                Line::Empty { .. } => "(No bots)".to_owned(),
            })
            .collect()
    }

    fn idle(extra: serde_json::Value) -> Bot {
        let mut value = json!({
            "id": Uuid::nil(), "name": "Else",
            "activity": { "phase": "idle", "active_turn_id": null, "queued_count": 0 },
            "read_state": { "latest": null, "read_through": { "item_seq": 0, "text_bytes": 0 }, "marked_unread": false }
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn an_idle_row_uses_the_reply_and_tells_empty_from_missing() {
        let mut bot = idle(json!({}));
        assert_eq!(Subtitle::new(&bot, true, false).text, "No replies yet");
        bot.read_state.as_mut().unwrap().latest = Some(else_wire::bots::LatestReply {
            turn_id: Uuid::nil(),
            item_id: Uuid::nil(),
            position: Default::default(),
            preview: "  Here is   your\nreport ✓".into(),
        });
        let subtitle = Subtitle::new(&bot, true, false);
        assert_eq!(subtitle.kind, Kind::Message);
        assert_eq!(subtitle.text, "Here is your report ✓");
        bot.read_state
            .as_mut()
            .unwrap()
            .latest
            .as_mut()
            .unwrap()
            .preview
            .clear();
        assert_eq!(
            Subtitle::new(&bot, true, false).text,
            "No text in last reply"
        );
        bot.read_state = None;
        assert_eq!(Subtitle::new(&bot, true, false).text, "No message preview");
    }

    #[test]
    fn activity_and_owner_requests_replace_the_reply() {
        for (phase, queued, kind, text) in [
            ("working", 0, Kind::Working, "Working"),
            ("working", 2, Kind::Working, "Working · 2 queued"),
            ("queued", 1, Kind::Queued, "1 queued"),
            ("cancelling", 0, Kind::Stopping, "Stopping…"),
        ] {
            let bot = idle(
                json!({ "activity": { "phase": phase, "active_turn_id": null, "queued_count": queued } }),
            );
            let subtitle = Subtitle::new(&bot, true, false);
            assert_eq!((subtitle.kind, subtitle.text.as_str()), (kind, text));
        }
        for (status, kind, text, row) in [
            (
                "waiting_for_answer",
                Kind::Answer,
                "Waiting for you",
                "Answer needed",
            ),
            (
                "needs_approval",
                Kind::Approval,
                "Needs approval",
                "Needs approval",
            ),
            (
                "needs_takeover",
                Kind::Takeover,
                "Take over",
                "Needs your help",
            ),
            (
                "needs_credentials",
                Kind::Credentials,
                "Needs credentials",
                "Needs credentials",
            ),
            ("needs_you", Kind::Answer, "Needs you", "Answer needed"),
        ] {
            let bot =
                idle(json!({ "sidebar_status": { "kind": status, "preview": "Which account?" } }));
            let subtitle = Subtitle::new(&bot, true, false);
            assert_eq!(subtitle.kind, kind);
            assert_eq!(subtitle.text, format!("{text} · Which account?"));
            assert_eq!(subtitle.row_text(), row);
            // A stop this app sent outranks the request.
            assert_eq!(Subtitle::new(&bot, true, true).kind, Kind::Stopping);
        }
    }

    #[test]
    fn a_taken_computer_replaces_working() {
        let bot = idle(json!({
            "activity": {"phase": "working", "active_turn_id": null, "queued_count": 0},
            "sidebar_status": {"kind": "has_computer", "since": "2026-11-13T12:00:00Z"}
        }));
        let subtitle = Subtitle::new(&bot, true, false);
        assert_eq!(
            (subtitle.kind, subtitle.row_text().as_str()),
            (Kind::HasComputer, "You have the computer")
        );
        assert_eq!(header_status(&bot, false), "You have the computer");
    }

    #[test]
    fn a_turn_parked_on_other_bots_or_jobs_waits_instead_of_working() {
        let waiting = |bots: serde_json::Value, jobs: Option<u32>, queued: u32| {
            let mut waiting_on = json!({ "since": "2026-11-13T12:00:00Z", "bots": bots });
            if let Some(jobs) = jobs {
                waiting_on["jobs"] = jobs.into();
            }
            let bot = idle(json!({ "activity": {
                "phase": "working", "active_turn_id": null, "queued_count": queued,
                "waiting_on": waiting_on } }));
            let subtitle = Subtitle::new(&bot, true, false);
            assert_eq!(header_status(&bot, false), subtitle.text);
            (subtitle.kind, subtitle.text)
        };
        let dev = |tasks| json!({ "id": Uuid::nil(), "name": "Dev", "tasks": tasks });
        let qa = json!({ "id": Uuid::max(), "name": "QA", "tasks": 1 });
        for (bots, jobs, queued, text) in [
            (json!([dev(1)]), None, 0, "Waiting for Dev"),
            (json!([dev(3)]), Some(0), 0, "Waiting for Dev · 3 tasks"),
            (json!([dev(1), qa.clone()]), None, 0, "Waiting for 2 bots"),
            (
                json!([dev(3), qa.clone()]),
                None,
                1,
                "Waiting for 2 bots · 4 tasks · 1 queued",
            ),
            (json!([]), Some(1), 0, "Waiting on a job"),
            (json!([]), Some(2), 1, "Waiting on 2 jobs · 1 queued"),
            (json!([dev(3)]), Some(1), 0, "Waiting for Dev and a job"),
            (
                json!([dev(1), qa]),
                Some(2),
                0,
                "Waiting for 2 bots and 2 jobs",
            ),
        ] {
            assert_eq!(
                waiting(bots, jobs, queued),
                (Kind::Waiting, text.to_owned())
            );
        }
    }

    #[test]
    fn a_parked_bot_shows_the_faces_it_waits_on_once_and_at_most_three() {
        let others: Vec<Bot> = (1..=4).map(|n| bot(&format!("B{n}"), json!({}))).collect();
        let on = |ids: &[Uuid]| {
            let bots: Vec<_> = ids
                .iter()
                .map(|id| json!({ "id": id, "name": "x", "tasks": 1 }))
                .collect();
            idle(
                json!({ "activity": { "phase": "working", "active_turn_id": null, "queued_count": 0,
                "waiting_on": { "since": "2026-11-13T12:00:00Z", "bots": bots } } }),
            )
        };
        let names = |bot: &Bot| -> Vec<String> {
            waited_on(bot, &others)
                .iter()
                .map(|b| b.name.clone())
                .collect()
        };
        let ids: Vec<Uuid> = others.iter().map(|b| b.id).collect();
        assert_eq!(
            names(&on(&[ids[0], ids[0], Uuid::max(), ids[1]])),
            ["B1", "B2"]
        );
        assert_eq!(names(&on(&ids)), ["B1", "B2", "B3"]);
        let mut asking = on(&ids);
        asking.sidebar_status =
            serde_json::from_value(json!({ "kind": "needs_you", "preview": "Pick" })).unwrap();
        assert!(names(&asking).is_empty());
    }

    #[test]
    fn the_header_says_where_the_bot_stands() {
        assert_eq!(header_status(&idle(json!({})), true), "Main assistant");
        assert_eq!(header_status(&idle(json!({})), false), "Idle");
        assert_eq!(
            header_status(&idle(json!({ "activity": null })), false),
            "Idle"
        );
        for (phase, queued, text) in [
            ("working", 0, "Working"),
            ("working", 3, "Working · 3 queued"),
            ("queued", 2, "2 queued"),
            ("cancelling", 0, "Stopping…"),
        ] {
            let bot = idle(
                json!({ "activity": { "phase": phase, "active_turn_id": null, "queued_count": queued } }),
            );
            assert_eq!(header_status(&bot, false), text);
        }
        let asking =
            idle(json!({ "sidebar_status": { "kind": "needs_approval", "preview": "Send?" } }));
        assert_eq!(header_status(&asking, false), "Waiting for you");
    }

    #[test]
    fn outcomes_cleanup_and_connection_loss_stay_explicit() {
        for (status, text) in [
            ("failed", "Task failed"),
            ("stopped", "Stopped"),
            ("uncertain", "Result uncertain"),
        ] {
            let bot = idle(json!({ "sidebar_status": { "kind": status } }));
            assert_eq!(Subtitle::new(&bot, true, false).text, text);
        }
        let deleting = idle(json!({ "cleanup": { "state": "pending", "error": null } }));
        assert_eq!(
            Subtitle::new(&deleting, true, false),
            Subtitle {
                kind: Kind::Deleting,
                text: "Deleting…".into()
            }
        );
        let failed =
            idle(json!({ "cleanup": { "state": "pending", "error": { "message": "failed" } } }));
        assert_eq!(Subtitle::new(&failed, true, false).text, "Deletion failed");
        let working = idle(
            json!({ "activity": { "phase": "working", "active_turn_id": null, "queued_count": 0 } }),
        );
        assert_eq!(
            Subtitle::new(&working, false, false).text,
            "Last known · Working"
        );
        assert_eq!(
            Subtitle::new(&idle(json!({})), false, false).text,
            "No replies yet"
        );
        let unknown = idle(json!({ "sidebar_status": { "kind": "new_status" } }));
        assert_eq!(Subtitle::new(&unknown, true, false).text, "No replies yet");
    }

    #[test]
    fn the_eye_counts_what_a_bot_watches() {
        assert_eq!(watching_label(0), "");
        assert_eq!(watching_label(1), "Watching 1 thing");
        assert_eq!(watching_label(3), "Watching 3 things");
    }

    #[test]
    fn the_sidebar_heads_its_waiting_bots_and_keeps_bots_being_deleted() {
        let growth: Category = serde_json::from_value(json!({
            "id": "00000000-0000-0000-0000-0000000000c1", "name": "Growth", "position": 0,
            "created_at": "2026-11-01T00:00:00Z", "updated_at": "2026-11-01T00:00:00Z",
        }))
        .unwrap();
        let bots = [
            bot(
                "Ledger",
                json!({
                    "last_message_at": "2026-11-22T10:00:00Z",
                    "sidebar_status": { "kind": "needs_you", "preview": "Pick one" },
                }),
            ),
            bot(
                "Gone",
                json!({ "cleanup": { "state": "pending", "error": null } }),
            ),
        ];
        let sidebar = |categories: &[Category], collapsed: HashSet<Option<Uuid>>| {
            names(&lines(
                &bots,
                categories,
                None,
                &collapsed,
                ListStyle::Sidebar,
            ))
        };
        // Without categories the phone lists the waiting bot once, unheaded.
        assert_eq!(
            names(&lines(&bots, &[], None, &HashSet::new(), ListStyle::Phone)),
            ["Ledger"]
        );
        assert_eq!(
            sidebar(&[], HashSet::new()),
            ["# Needs you", "Ledger", "Ledger", "Gone"]
        );
        assert_eq!(
            sidebar(std::slice::from_ref(&growth), HashSet::new()),
            [
                "# Needs you",
                "Ledger",
                "# Growth",
                "(No bots)",
                "# Unassigned",
                "Ledger",
                "Gone"
            ]
        );
        // A folded empty category says nothing.
        assert_eq!(
            sidebar(
                std::slice::from_ref(&growth),
                HashSet::from([Some(growth.id)])
            ),
            [
                "# Needs you",
                "Ledger",
                "# Growth",
                "# Unassigned",
                "Ledger",
                "Gone"
            ]
        );
    }

    #[test]
    fn a_search_finds_bots_by_name_ignoring_case_and_categories() {
        let bots = [
            bot("Scout", json!({ "category_id": Uuid::from_u128(1) })),
            bot("Ledger", json!({})),
            bot("Scoutmaster", json!({})),
        ];
        assert_eq!(
            names(&found(&bots, None, " scout ")),
            ["Scout", "Scoutmaster"]
        );
        assert!(found(&bots, None, "nobody").is_empty());
    }

    #[test]
    fn a_waiting_bot_shows_its_ask_and_sorts_first() {
        let bots = [
            bot(
                "Research",
                json!({ "last_message_at": "2026-11-22T10:00:00Z" }),
            ),
            bot(
                "Inbox",
                json!({
                    "last_message_at": "2026-11-20T10:00:00Z",
                    "sidebar_status": { "kind": "needs_approval", "preview": "Send the\nreply?" },
                }),
            ),
        ];
        let lines = lines(&bots, &[], None, &HashSet::new(), ListStyle::Phone);
        assert_eq!(names(&lines), ["Inbox", "Research"]);
        let Line::Bot { row, .. } = &lines[0] else {
            panic!("a bot first")
        };
        assert_eq!(row.subtitle(), "Send the reply?");
    }

    #[test]
    fn a_wait_reads_in_its_largest_whole_unit() {
        let now: DateTime<Utc> = "2026-12-09T12:00:00Z".parse().unwrap();
        for (since, label) in [
            ("2026-12-09T12:00:30Z", "now"),
            ("2026-12-09T11:59:30Z", "now"),
            ("2026-12-09T11:55:00Z", "5m"),
            ("2026-12-09T09:00:00Z", "3h"),
            ("2026-11-14T12:00:00Z", "25d"),
        ] {
            assert_eq!(waited(since.parse().unwrap(), now), label, "{since}");
        }
    }

    #[test]
    fn a_waiting_bot_names_what_it_needs() {
        for (kind, label) in [
            ("waiting_for_answer", Some("Answer needed")),
            ("needs_you", Some("Answer needed")),
            ("needs_approval", Some("Needs approval")),
            ("needs_takeover", Some("Needs your help")),
            ("needs_credentials", Some("Needs credentials")),
            ("failed", None),
        ] {
            let status = if kind == "failed" {
                json!({ "kind": kind })
            } else {
                json!({ "kind": kind, "preview": "Which account?" })
            };
            let row = BotRow::of(&bot("Inbox", json!({ "sidebar_status": status })));
            assert_eq!(row.need().map(Need::label), label, "{kind}");
        }
    }

    #[test]
    fn categories_group_the_list_and_a_collapsed_one_keeps_its_header() {
        let growth: Category = serde_json::from_value(json!({
            "id": "00000000-0000-0000-0000-0000000000c1", "name": "Growth", "position": 0,
            "created_at": "2026-11-01T00:00:00Z", "updated_at": "2026-11-01T00:00:00Z",
        }))
        .unwrap();
        let bots = [
            bot("Main", json!({})),
            bot("Scout", json!({ "category_id": growth.id })),
            bot(
                "Ledger",
                json!({ "sidebar_status": { "kind": "needs_you", "preview": "Pick one" } }),
            ),
        ];
        let main = Some(bots[0].id);
        let open = lines(
            &bots,
            std::slice::from_ref(&growth),
            main,
            &HashSet::new(),
            ListStyle::Phone,
        );
        assert_eq!(
            names(&open),
            [
                "Main",
                "# Waiting on you",
                "Ledger",
                "# Growth",
                "Scout",
                "# Unassigned",
                "Ledger"
            ]
        );
        // A bot dropped on a category's bot lands in that category; the main
        // bot and the waiting ones belong to none.
        let groups: Vec<_> = open
            .iter()
            .filter_map(|line| match line {
                Line::Bot { group, .. } => Some(*group),
                Line::Header { .. } | Line::Empty { .. } => None,
            })
            .collect();
        assert_eq!(groups, [None, None, Some(Some(growth.id)), Some(None)]);
        let folded = lines(
            &bots,
            std::slice::from_ref(&growth),
            main,
            &HashSet::from([Some(growth.id)]),
            ListStyle::Phone,
        );
        assert_eq!(
            names(&folded),
            [
                "Main",
                "# Waiting on you",
                "Ledger",
                "# Growth",
                "# Unassigned",
                "Ledger"
            ]
        );
    }

    #[test]
    fn an_older_copy_of_a_bot_never_replaces_a_newer_one() {
        let renamed = bot("Renamed", json!({ "metadata_revision": 5 }));
        let late = Bot {
            name: "Old name".into(),
            metadata_revision: Some(4),
            ..renamed.clone()
        };
        assert!(!is_newer(&renamed, &late));
        assert!(is_newer(&late, &renamed));
    }

    #[test]
    fn a_working_bot_says_so_over_its_preview() {
        let row = BotRow::of(&bot(
            "Code",
            json!({
                "activity": { "phase": "working", "active_turn_id": null, "queued_count": 0 },
                "read_state": {
                    "latest": { "turn_id": Uuid::nil(), "item_id": Uuid::nil(),
                        "position": { "item_seq": 1, "text_bytes": 2 }, "preview": "Done." },
                    "read_through": { "item_seq": 0, "text_bytes": 0 },
                    "marked_unread": false, "unread": true,
                },
            }),
        ));
        assert_eq!(row.subtitle(), "Working…");
        assert!(row.unread);
        // Marking it read goes through the newest reply.
        assert_eq!(
            row.reading,
            Reading::Unread {
                newest: Some(ReplyPosition {
                    item_seq: 1,
                    text_bytes: 2
                })
            }
        );
    }

    #[test]
    fn a_muted_bot_is_never_unread() {
        let row = BotRow::of(&bot(
            "Quiet",
            json!({
                "muted": true,
                "read_state": {
                    "latest": null, "read_through": { "item_seq": 0, "text_bytes": 0 },
                    "marked_unread": false, "unread": true,
                },
            }),
        ));
        assert!(!row.unread);
    }

    #[test]
    fn times_read_like_ios_lists() {
        let now: DateTime<Utc> = Local::now().with_timezone(&Utc);
        assert_eq!(
            time_label(now, now),
            now.with_timezone(&Local).format("%H:%M").to_string()
        );
        assert_eq!(
            time_label(now - chrono::Duration::days(1), now),
            "Yesterday"
        );
    }
}
