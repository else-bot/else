//! How a bot's waits read to the owner: the tray's header, each wait's
//! title and where its job stands. Shared by the desktop and the phone.

use else_wire::waits::{ComputerJobWait, EventWatch, JobPlace, JobStatus, McpWait, McpWaitEvent};

use crate::model::Wait;

/// `text` on one line, its runs of whitespace as single spaces.
pub fn one_line(task: &str) -> String {
    task.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Wait<'_> {
    /// "2 jobs and 1 reply": what the tray's header says the bot waits on.
    pub fn summary(waits: &[Wait<'_>]) -> String {
        let replies = waits.iter().filter(|w| matches!(w, Wait::Task(_))).count();
        let jobs = waits.len() - replies;
        let count =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        match (jobs, replies) {
            (0, replies) => count(replies, "reply", "replies"),
            (jobs, 0) => count(jobs, "job", "jobs"),
            (jobs, replies) => format!(
                "{} and {}",
                count(jobs, "job", "jobs"),
                count(replies, "reply", "replies")
            ),
        }
    }

    /// What the bot said it waits for, as the row's label.
    pub fn title(&self) -> String {
        let wait = self;
        let purpose = match wait {
            Wait::Mcp(wait) if !wait.purpose.trim().is_empty() => one_line(&wait.purpose),
            Wait::Mcp(wait) => format!("{} job", wait.mcp_id),
            Wait::Job(job) => job
                .purpose
                .as_deref()
                .map(one_line)
                .filter(|purpose| !purpose.is_empty())
                .unwrap_or_else(|| job_source(job).to_owned()),
            Wait::Task(task) => one_line(&task.task),
        };
        format!("Waiting: {purpose}")
    }

    /// The row's line under its title: for a status check, what wakes the
    /// bot or the tool it checks; for a job, where it runs. Empty for a
    /// reply.
    pub fn source(&self) -> String {
        match self {
            Wait::Mcp(wait) => mcp_source(wait),
            Wait::Job(job) => job_source(job).to_owned(),
            Wait::Task(_) => String::new(),
        }
    }

    /// The last lines a job printed, for a row that shows its progress.
    pub fn output(&self) -> Option<&str> {
        match self {
            Wait::Job(job) => job.output.as_deref(),
            Wait::Mcp(_) | Wait::Task(_) => None,
        }
    }

    /// Where its job stands: its checks and last readable status.
    pub fn status(&self) -> Option<String> {
        let wait = self;
        match wait {
            Wait::Mcp(wait) => {
                let checks = match wait.checks {
                    0 => None,
                    1 => Some("1 check".to_owned()),
                    n => Some(format!("{n} checks")),
                };
                let status = wait.last_status.as_ref().map(|status| {
                    match status_key(&wait.status_pointer) {
                        Some(key) => format!("{key}: {status}"),
                        None => status.clone(),
                    }
                });
                let parts: Vec<String> = checks.into_iter().chain(status).collect();
                (!parts.is_empty()).then(|| parts.join(" · "))
            }
            Wait::Job(job) => Some(
                job.job_status
                    .as_ref()
                    .unwrap_or(&JobStatus::Running)
                    .as_str()
                    .to_owned(),
            ),
            Wait::Task(_) => None,
        }
    }
}

/// Where a job runs, as the row's line under its title.
fn job_source(job: &ComputerJobWait) -> &'static str {
    match job.place {
        Some(JobPlace::Host) => "Host job",
        _ => "Computer job",
    }
}

/// The name a status pointer gives its value: its last key, or the whole
/// pointer when that key is an array index.
fn status_key(pointer: &str) -> Option<String> {
    let key = pointer
        .rsplit('/')
        .next()?
        .replace("~1", "/")
        .replace("~0", "~");
    if key.is_empty() {
        None
    } else if key.bytes().all(|b| b.is_ascii_digit()) {
        Some(pointer.to_owned())
    } else {
        Some(key)
    }
}

/// The event that still wakes the bot before its next status check. An
/// unknown subscription state from a newer server is not counted.
pub fn waking_event(wait: &McpWait) -> Option<&McpWaitEvent> {
    wait.event
        .as_ref()
        .filter(|event| matches!(event.status, EventWatch::Watching | EventWatch::Gap))
}

/// A status check's line under its title: what wakes the bot, else the
/// status tool it checks, and a subscription that no longer watches.
fn mcp_source(wait: &McpWait) -> String {
    if let Some(event) = waking_event(wait) {
        return format!("{} · wakes on {}", wait.mcp_id, event.name);
    }
    let mut parts = vec![wait.mcp_id.clone()];
    if !wait.tool.is_empty() {
        parts.push(wait.tool.clone());
    }
    if let Some(event) = &wait.event {
        parts.push(format!("{} {}", event.name, subscription(&event.status)));
    }
    parts.join(" · ")
}

fn subscription(status: &EventWatch) -> &str {
    match status {
        EventWatch::Watching => "watching",
        EventWatch::Gap => "missed events, checking the status",
        EventWatch::Dropped => "subscription failed",
        EventWatch::Other(status) => status,
    }
}

/// The details line about its event: "Wakes on" while the event still
/// wakes the bot, else "Event" with why it does not.
pub fn event_detail(wait: &McpWait) -> Option<(&'static str, String)> {
    let event = wait.event.as_ref()?;
    let label = if waking_event(wait).is_some() {
        "Wakes on"
    } else {
        "Event"
    };
    let status = match &event.status {
        EventWatch::Dropped => "subscription failed, only checks wake the bot",
        status => subscription(status),
    };
    Some((
        label,
        format!("{} from {} · {status}", event.name, wait.mcp_id),
    ))
}

/// The status value of the last check under its full pointer, for the
/// details: "/thread/latestRunId: run:1085".
pub fn status_detail(wait: &McpWait) -> Option<String> {
    let status = wait.last_status.as_ref()?;
    Some(if wait.status_pointer.is_empty() {
        status.clone()
    } else {
        format!("{}: {status}", wait.status_pointer)
    })
}

#[cfg(test)]
mod tests {
    use super::{event_detail, status_detail};
    use crate::model::Wait;
    use else_wire::waits::{ComputerJobWait, EventWatch, JobPlace, McpWait, McpWaitEvent};
    use uuid::Uuid;

    fn mcp(purpose: &str, checks: i64, status: Option<&str>) -> McpWait {
        McpWait {
            id: Uuid::from_u128(1),
            mcp_id: "t3-code".into(),
            tool: "task_status".into(),
            purpose: purpose.into(),
            status_pointer: "/status".into(),
            interval_seconds: 30,
            deadline_at: None,
            checks,
            last_status: status.map(str::to_owned),
            last_result: None,
            event: None,
            created_at: None,
        }
    }

    #[test]
    fn a_wait_reads_as_its_purpose_and_status() {
        let wait = mcp("T3 thread for #465\n(else_status)", 2, Some("in_progress"));
        assert_eq!(
            Wait::Mcp(&wait).title(),
            "Waiting: T3 thread for #465 (else_status)"
        );
        assert_eq!(
            Wait::Mcp(&wait).status().as_deref(),
            Some("2 checks · status: in_progress")
        );
        let job = ComputerJobWait {
            id: Uuid::from_u128(2),
            job_id: Uuid::from_u128(3),
            command: "for i in $(seq 1 50); do curl -s https://api.github.com/x; done".into(),
            purpose: Some("CI checks on PR #482".into()),
            job_status: None,
            created_at: None,
            place: None,
            output: None,
            job_started_at: None,
        };
        assert_eq!(Wait::Job(&job).title(), "Waiting: CI checks on PR #482");
        assert_eq!(Wait::Job(&job).status().as_deref(), Some("running"));
        let unlabeled = ComputerJobWait {
            purpose: None,
            ..job
        };
        assert_eq!(
            Wait::Job(&unlabeled).title(),
            "Waiting: Computer job",
            "never the raw command"
        );
        let host = ComputerJobWait {
            place: Some(JobPlace::Host),
            ..unlabeled
        };
        assert_eq!(Wait::Job(&host).title(), "Waiting: Host job");
    }

    #[test]
    fn the_header_counts_jobs_and_replies() {
        let one = mcp("a", 1, None);
        let two = mcp("b", 1, None);
        assert_eq!(Wait::summary(&[Wait::Mcp(&one)]), "1 job");
        assert_eq!(Wait::summary(&[Wait::Mcp(&one), Wait::Mcp(&two)]), "2 jobs");
    }

    #[test]
    fn an_event_wait_says_what_wakes_the_bot() {
        let mut wait = McpWait {
            mcp_id: "t3code".into(),
            tool: "t3_thread_read".into(),
            status_pointer: "/thread/latestRunId".into(),
            interval_seconds: 3600,
            event: Some(McpWaitEvent {
                name: "thread.run_settled".into(),
                status: EventWatch::Watching,
            }),
            ..mcp("Codex run on #858", 1, Some("run:thread:t1:ordinal:1085"))
        };
        assert_eq!(
            Wait::Mcp(&wait).source(),
            "t3code · wakes on thread.run_settled"
        );
        assert_eq!(
            event_detail(&wait),
            Some((
                "Wakes on",
                "thread.run_settled from t3code · watching".to_owned()
            ))
        );
        assert_eq!(
            Wait::Mcp(&wait).status().as_deref(),
            Some("1 check · latestRunId: run:thread:t1:ordinal:1085")
        );
        assert_eq!(
            status_detail(&wait).as_deref(),
            Some("/thread/latestRunId: run:thread:t1:ordinal:1085")
        );

        wait.event.as_mut().unwrap().status = EventWatch::Gap;
        assert_eq!(
            Wait::Mcp(&wait).source(),
            "t3code · wakes on thread.run_settled"
        );
        assert_eq!(
            event_detail(&wait),
            Some((
                "Wakes on",
                "thread.run_settled from t3code · missed events, checking the status".to_owned()
            ))
        );

        wait.event.as_mut().unwrap().status = EventWatch::Dropped;
        assert_eq!(
            Wait::Mcp(&wait).source(),
            "t3code · t3_thread_read · thread.run_settled subscription failed",
            "a failed subscription shows without opening the row"
        );
        assert_eq!(
            event_detail(&wait),
            Some((
                "Event",
                "thread.run_settled from t3code · subscription failed, only checks wake the bot"
                    .to_owned()
            ))
        );

        wait.event.as_mut().unwrap().status = EventWatch::Other("paused".into());
        assert_eq!(
            Wait::Mcp(&wait).source(),
            "t3code · t3_thread_read · thread.run_settled paused",
            "an unknown state is not called a waker"
        );

        wait.event = None;
        assert_eq!(Wait::Mcp(&wait).source(), "t3code · t3_thread_read");
        assert_eq!(event_detail(&wait), None);
    }

    #[test]
    fn a_status_is_named_by_its_pointer() {
        let named = |pointer: &str| {
            let wait = McpWait {
                status_pointer: pointer.into(),
                ..mcp("a", 0, Some("running"))
            };
            Wait::Mcp(&wait).status()
        };
        assert_eq!(named("/jobs/0").as_deref(), Some("/jobs/0: running"));
        assert_eq!(named("/a~1b").as_deref(), Some("a/b: running"));
        assert_eq!(
            named("").as_deref(),
            Some("running"),
            "older servers send no pointer"
        );
    }
}
