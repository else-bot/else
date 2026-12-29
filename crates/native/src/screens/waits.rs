//! What a bot waits on, docked above the composer: background jobs on MCP
//! servers, its computer or the owner's machine, and tasks it handed to other bots. Each can be
//! stopped on its own; the turn's update removes it.

use std::cell::RefCell;
use std::collections::HashMap;

use else_client::model::Wait;
use else_client::request::Request;
use else_wire::waits::{ComputerJobWait, McpWait};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::ids::parse_id;
use crate::scopes::Lease;
use crate::session::{self, Chat};

/// The tray's title: "<name> is waiting on <what>", while it waits.
pub fn header(chat: &Chat, name: &str) -> Option<String> {
    let conversation = chat.conversation()?;
    let waits = conversation.waiting_on();
    (!waits.is_empty()).then(|| format!("{name} is waiting on {}", Wait::summary(&waits)))
}

/// One wait as the tray shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WaitItem {
    /// What `stop` takes.
    pub id: String,
    /// What it is.
    pub title: String,
    /// What wakes the bot or where the job runs; none for a reply.
    pub source: Option<String>,
    /// Where it is, when known.
    pub status: Option<String>,
    /// The last lines its job printed.
    pub output: Option<String>,
    /// What its row shows once opened, in order.
    pub details: Vec<WaitDetail>,
    /// The first web link in its last result or purpose, such as a PR.
    pub link: Option<String>,
    /// A status check's last raw result, cut to `SHOWN_RESULT` characters.
    pub last_result: Option<String>,
    /// The owner can still stop it.
    pub stoppable: bool,
    /// Its stop is under way.
    pub stopping: bool,
    /// Why its stop failed.
    pub problem: Option<String>,
}

/// One line of an opened wait: "Purpose", "Wakes on", "Checks"….
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WaitDetail {
    pub label: String,
    pub value: String,
    /// The value is code, such as a command or a status value.
    pub mono: bool,
}

/// Characters of a check's last raw result shown.
const SHOWN_RESULT: usize = 600;
/// Characters of an unreadable check's first line shown in its details.
const SHOWN_LINE: usize = 160;

fn detail(label: &str, value: String, mono: bool) -> WaitDetail {
    WaitDetail {
        label: label.to_owned(),
        value,
        mono,
    }
}

/// "45s", "3m 05s", "1h 00m".
fn elapsed(seconds: i64) -> String {
    match seconds {
        ..60 => format!("{}s", seconds.max(0)),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

/// A time: alone when it is today, else with its day, and the year when
/// it is not this year's.
fn short_stamp<Tz: chrono::TimeZone>(
    at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<Tz>,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    use chrono::Datelike as _;
    let at = at.with_timezone(&now.timezone());
    if at.date_naive() == now.date_naive() {
        at.format("%H:%M").to_string()
    } else if at.year() == now.year() {
        at.format("%-d %b, %H:%M").to_string()
    } else {
        at.format("%-d %b %Y, %H:%M").to_string()
    }
}

/// The first non-empty line of `text`, trimmed.
fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// The first web link in `text`, such as a PR or thread URL in a status.
fn first_link(text: &str) -> Option<String> {
    let start = text.find("https://").or_else(|| text.find("http://"))?;
    let link: String = text[start..]
        .chars()
        .take_while(|c| {
            !c.is_whitespace()
                && !matches!(c, '"' | '\'' | '\\' | '<' | '>' | ')' | ']' | '}' | ',')
        })
        .collect();
    let link = link.trim_end_matches(['.', ';', ':']);
    (link.len() > "https://".len()).then(|| link.to_owned())
}

/// `text` cut to `limit` characters, with "…" when cut.
fn cut(text: &str, limit: usize) -> String {
    let shown: String = text.chars().take(limit).collect();
    if shown.len() < text.len() {
        format!("{shown}…")
    } else {
        shown
    }
}

/// A status check's details: why, what wakes the bot, what it checks and
/// how often, when it gives up, and where the last check stood.
fn mcp_details(wait: &McpWait) -> Vec<WaitDetail> {
    let mut details = vec![detail("Purpose", wait.purpose.clone(), false)];
    if let Some((label, event)) = else_client::waits::event_detail(wait) {
        details.push(detail(label, event, false));
    }
    if !wait.tool.is_empty() {
        let every = if wait.interval_seconds > 0 {
            format!(" every {}", elapsed(wait.interval_seconds))
        } else {
            String::new()
        };
        let label = if else_client::waits::waking_event(wait).is_some() {
            "Fallback"
        } else {
            "Checks"
        };
        details.push(detail(
            label,
            format!("{} on {}{every}", wait.tool, wait.mcp_id),
            false,
        ));
    }
    if let Some(deadline) = wait
        .deadline_at
        .as_deref()
        .and_then(|at| at.parse::<chrono::DateTime<chrono::Utc>>().ok())
    {
        details.push(detail(
            "Gives up",
            short_stamp(deadline, chrono::Local::now()),
            false,
        ));
    }
    if let Some(status) = else_client::waits::status_detail(wait) {
        details.push(detail("Status", status, true));
    } else if let Some(line) = wait.last_result.as_deref().and_then(first_line) {
        details.push(detail(
            "Last check",
            line.chars().take(SHOWN_LINE).collect(),
            true,
        ));
    }
    details
}

/// A job's details: why, its command and its id.
fn job_details(job: &ComputerJobWait) -> Vec<WaitDetail> {
    job.purpose
        .iter()
        .map(|purpose| detail("Purpose", purpose.clone(), false))
        .chain([
            detail("Command", job.command.clone(), true),
            detail("Job", job.job_id.to_string(), true),
        ])
        .collect()
}

/// `wait`'s row, its stop as `request` leaves it.
fn item(wait: &Wait<'_>, request: &Request<Uuid>) -> WaitItem {
    let (details, link, last_result) = match wait {
        Wait::Mcp(mcp) => (
            mcp_details(mcp),
            mcp.last_result
                .as_deref()
                .and_then(first_link)
                .or_else(|| first_link(&mcp.purpose)),
            mcp.last_result.as_deref().map(|r| cut(r, SHOWN_RESULT)),
        ),
        Wait::Job(job) => (
            job_details(job),
            job.purpose
                .as_deref()
                .and_then(first_link)
                .or_else(|| first_link(&job.command)),
            None,
        ),
        Wait::Task(_) => (Vec::new(), None, None),
    };
    WaitItem {
        id: wait.id().to_string(),
        title: wait.title(),
        source: Some(wait.source()).filter(|source| !source.is_empty()),
        status: wait.status(),
        output: wait.output().map(str::to_owned),
        details,
        link,
        last_result,
        stoppable: wait.stoppable(),
        stopping: request.busy(),
        problem: super::problem(request),
    }
}

/// The tray above the composer.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WaitTray {
    /// "<name> is waiting on …"; none hides the tray.
    pub header: Option<String>,
    /// Its waits, oldest first.
    pub waits: Vec<WaitItem>,
}

/// Each wait's stop, by wait.
type Requests = Signal<HashMap<Uuid, Signal<Request<Uuid>>>>;

/// The stops asked of an open chat, under that chat's owner.
struct Stops {
    owner: Owner,
    requests: Requests,
}

thread_local! {
    static STOPS: RefCell<HashMap<Uuid, Stops>> = RefCell::default();
}

/// The stops of `bot`'s open chat, made again for a chat opened anew.
fn stops(bot: Uuid) -> Result<(Owner, Signal<Chat>, Requests), String> {
    let (owner, chat) = crate::room::chat(bot)?;
    let requests = STOPS.with(|stops| {
        let mut stops = stops.borrow_mut();
        match stops.get(&bot) {
            Some(kept) if kept.owner == owner => kept.requests,
            _ => {
                let requests = owner.run(|| signal(HashMap::new()));
                stops.insert(bot, Stops { owner, requests });
                requests
            }
        }
    });
    Ok((owner, chat, requests))
}

/// The tray of what an open chat's bot waits on.
#[module]
pub struct Waits;

#[module]
impl Waits {
    /// The tray of the chat `lease` holds (`Chats.open`), live; `name`
    /// names the bot until the list has it.
    pub fn tray(lease: Lease, name: String, _cx: &mut ModuleCx) -> Result<Memo<WaitTray>, String> {
        let (room, page) = crate::room::leased(lease)?;
        let bot = room.bot();
        let (_, chat, requests) = stops(bot)?;
        Ok(page.run(move || {
            computed(move || {
                // Follows a rename.
                let name = session::bots().with(|b| {
                    b.list
                        .iter()
                        .find(|it| it.id == bot)
                        .map_or_else(|| name.clone(), |it| it.name.clone())
                });
                let requests = requests.get();
                chat.with(|chat| WaitTray {
                    header: header(chat, &name),
                    waits: chat
                        .conversation()
                        .map(|conversation| {
                            conversation
                                .waiting_on()
                                .iter()
                                .map(|wait| {
                                    let request = requests
                                        .get(&wait.id())
                                        .and_then(|r| r.try_get())
                                        .unwrap_or(Request::Idle);
                                    item(wait, &request)
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
            })
        }))
    }

    /// Stops wait `wait` of `bot`'s open chat; a stop whose answer was
    /// lost is sent again.
    pub fn stop(bot: String, wait: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let wait = Uuid::parse_str(&wait).map_err(|_| format!("{wait} is not a wait id."))?;
        let (owner, _, requests) = stops(bot)?;
        let client = session::current()?.client.clone();
        let request = match requests.with_untracked(|r| r.get(&wait).copied()) {
            Some(request) => request,
            None => {
                let made = owner.run(|| signal(Request::Idle));
                requests.update(|r| {
                    r.insert(wait, made);
                });
                made
            }
        };
        owner.run(|| {
            session::submit(
                request,
                wait,
                move |wait| async move {
                    match client.cancel_wait(bot, wait).await {
                        // It ended first; its update says how.
                        Err(err) if err.code() == Some("wait_ended") => Ok(()),
                        result => result,
                    }
                },
                // Read the chat again: the live update that removes the row
                // may not come (a proxy can serve HTTP while it blocks
                // WebSockets).
                move |()| {
                    // Ready again: a snapshot read before the server stopped it
                    // may still list it, and Stop must not stay disabled.
                    request.try_set(Request::Idle);
                    session::reload_chat(bot);
                },
            );
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{first_link, mcp_details, short_stamp};
    use else_wire::waits::{EventWatch, McpWait, McpWaitEvent};
    use uuid::Uuid;

    fn parked(event: Option<EventWatch>, status: Option<&str>) -> McpWait {
        McpWait {
            id: Uuid::from_u128(1),
            mcp_id: "t3code".into(),
            tool: "t3_thread_read".into(),
            purpose: "Codex run on #858".into(),
            status_pointer: "/thread/latestRunId".into(),
            interval_seconds: 3600,
            deadline_at: None,
            checks: 1,
            last_status: status.map(str::to_owned),
            last_result: Some("{\"error\":\"thread not found\"}\nmore".into()),
            event: event.map(|status| McpWaitEvent {
                name: "thread.run_settled".into(),
                status,
            }),
            created_at: None,
        }
    }

    fn labels(wait: &McpWait) -> Vec<(String, String)> {
        mcp_details(wait)
            .into_iter()
            .map(|d| (d.label, d.value))
            .collect()
    }

    fn pair(label: &str, value: &str) -> (String, String) {
        (label.to_owned(), value.to_owned())
    }

    #[test]
    fn an_event_wait_shows_its_poll_as_the_fallback() {
        assert_eq!(
            labels(&parked(Some(EventWatch::Watching), Some("run:1085"))),
            [
                pair("Purpose", "Codex run on #858"),
                pair("Wakes on", "thread.run_settled from t3code · watching"),
                pair("Fallback", "t3_thread_read on t3code every 1h 00m"),
                pair("Status", "/thread/latestRunId: run:1085"),
            ]
        );
        assert_eq!(
            labels(&parked(Some(EventWatch::Dropped), None))[1..],
            [
                pair(
                    "Event",
                    "thread.run_settled from t3code · subscription failed, only checks wake the bot"
                ),
                pair("Checks", "t3_thread_read on t3code every 1h 00m"),
                pair("Last check", "{\"error\":\"thread not found\"}"),
            ]
        );
        assert_eq!(
            labels(&parked(None, None))[1].0,
            "Checks",
            "a wait without an event keeps its checks line"
        );
    }

    #[test]
    fn a_link_ends_before_quotes_and_trailing_punctuation() {
        assert_eq!(
            first_link("{\"url\":\"https://github.com/o/r/pull/9\"}").as_deref(),
            Some("https://github.com/o/r/pull/9")
        );
        assert_eq!(
            first_link("see https://example.com/x.").as_deref(),
            Some("https://example.com/x")
        );
        assert_eq!(first_link("no link, just https://"), None);
    }

    #[test]
    fn a_deadline_today_shows_its_time_alone() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-13T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let at = |s: &str| {
            chrono::DateTime::parse_from_rfc3339(s)
                .unwrap()
                .with_timezone(&chrono::Utc)
        };
        assert_eq!(short_stamp(at("2026-12-13T18:30:00Z"), now), "18:30");
        assert_eq!(
            short_stamp(at("2026-12-14T08:05:00Z"), now),
            "14 Dec, 08:05"
        );
        assert_eq!(
            short_stamp(at("2027-01-02T08:05:00Z"), now),
            "2 Jan 2027, 08:05"
        );
    }
}
