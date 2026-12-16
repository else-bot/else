//! Routine schedules as people read them: a cron expression, active
//! hours, and a moment in the routine's time zone.

use crate::routines::{
    ActiveHours, CheckOutcome, LastCheck, LastRun, PausedReason, RecentRun, Routine, RunStatus,
    SkipReason, Watcher, WatcherStatus,
};
use chrono::{DateTime, Utc};

pub fn local_time(at: DateTime<Utc>, timezone: &str) -> String {
    match timezone.parse::<chrono_tz::Tz>() {
        Ok(tz) => at.with_timezone(&tz).format("%a %-d %b, %H:%M").to_string(),
        Err(_) => at.format("%a %-d %b, %H:%M UTC").to_string(),
    }
}

const MONTHS: [(&str, u8); 12] = [
    ("January", 31),
    ("February", 29),
    ("March", 31),
    ("April", 30),
    ("May", 31),
    ("June", 30),
    ("July", 31),
    ("August", 31),
    ("September", 30),
    ("October", 31),
    ("November", 30),
    ("December", 31),
];

const WEEKDAYS: [&str; 7] = [
    "Sundays",
    "Mondays",
    "Tuesdays",
    "Wednesdays",
    "Thursdays",
    "Fridays",
    "Saturdays",
];

/// A short phrase for the common schedules. Any other schedule the server
/// accepts shows croner's description beside its expression, because that
/// description can blur cron's rules (`*/7` restarts every hour). Any other
/// expression shows as written.
pub fn describe_cron(expr: &str) -> String {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    let server_grammar = fields.len() == 5
        && fields.iter().all(|field| {
            field
                .chars()
                .all(|c| c.is_ascii_digit() || "*,-/".contains(c))
        });
    fields
        .try_into()
        .ok()
        .and_then(describe_cron_fields)
        .or_else(|| {
            if !server_grammar {
                return None;
            }
            use croner::parser::{CronParser, Seconds, Year};
            let parser = CronParser::builder()
                .seconds(Seconds::Disallowed)
                .year(Year::Disallowed)
                .build();
            let cron = parser.parse(expr).ok()?;
            let description = cron.describe();
            Some(format!(
                "{} ({})",
                description.trim_end_matches('.'),
                expr.trim()
            ))
        })
        .unwrap_or_else(|| expr.to_owned())
}

fn describe_cron_fields([minute, hour, day, month, weekday]: [&str; 5]) -> Option<String> {
    let number = |field: &str, min: u8, max: u8| {
        field
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| field.parse::<u8>().ok())
            .flatten()
            .filter(|n| (min..=max).contains(n))
    };
    let step = |field: &str, cycle: u8| match field {
        "*" => Some(1),
        _ => number(field.strip_prefix("*/")?, 1, cycle - 1).filter(|n| cycle.is_multiple_of(*n)),
    };
    let every = |n: u8, unit: &str| match n {
        1 => format!("Every {unit}"),
        _ => format!("Every {n} {unit}s"),
    };
    let unrestricted = (day, month, weekday) == ("*", "*", "*");
    if unrestricted
        && hour == "*"
        && let Some(n) = step(minute, 60)
    {
        return Some(every(n, "minute"));
    }
    let minute = number(minute, 0, 59)?;
    if unrestricted && let Some(n) = step(hour, 24) {
        let at = match minute {
            0 => String::new(),
            _ => format!(" at :{minute:02}"),
        };
        return Some(format!("{}{at}", every(n, "hour")));
    }
    let at = format!("{:02}:{minute:02}", number(hour, 0, 23)?);
    match (day, month, weekday) {
        ("*", "*", "*") => Some(format!("Daily at {at}")),
        ("*", "*", "1-5") => Some(format!("Weekdays at {at}")),
        ("*", "*", weekday) => {
            let weekday = WEEKDAYS[usize::from(number(weekday, 0, 7)? % 7)];
            Some(format!("{weekday} at {at}"))
        }
        (day, "*", "*") => Some(format!("Monthly on day {} at {at}", number(day, 1, 31)?)),
        (day, month, "*") => {
            let (name, days) = MONTHS[usize::from(number(month, 1, 12)? - 1)];
            Some(format!(
                "Yearly on {} {name} at {at}",
                number(day, 1, days)?
            ))
        }
        _ => None,
    }
}

pub fn describe_hours(hours: &ActiveHours) -> String {
    let has = |names: &[&str]| {
        hours.days.len() == names.len() && names.iter().all(|n| hours.days.iter().any(|d| d == n))
    };
    let days = if has(&["mon", "tue", "wed", "thu", "fri"]) {
        "Weekdays".to_owned()
    } else if has(&["sat", "sun"]) {
        "Weekends".to_owned()
    } else if hours.days.len() == 7 {
        "Every day".to_owned()
    } else {
        hours
            .days
            .iter()
            .map(|day| {
                let mut chars = day.chars();
                chars
                    .next()
                    .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!("{days} {} to {}", hours.start, hours.end)
}

impl Routine {
    /// When it runs, in parts: a reminder's moment, else its schedule and
    /// active hours. Times are in its own time zone.
    pub fn when(&self) -> Vec<String> {
        match (self.run_at, &self.active_hours) {
            (Some(at), _) => vec!["Once".to_owned(), local_time(at, &self.timezone)],
            (None, Some(hours)) => vec![describe_cron(&self.cron), describe_hours(hours)],
            (None, None) => vec![describe_cron(&self.cron)],
        }
    }

    /// [`Routine::when`] on one line, ending with the time zone.
    pub fn schedule(&self) -> String {
        format!("{} · {}", self.when().join(" · "), self.timezone)
    }

    /// A routine's next run; `None` for a paused routine or a reminder.
    pub fn next_run(&self) -> Option<String> {
        match (self.enabled, self.next_run_at) {
            (false, _) => None,
            _ if self.run_at.is_some() => None,
            (true, Some(at)) => Some(format!("Next run {}", local_time(at, &self.timezone))),
            (true, None) => Some("No further runs".to_owned()),
        }
    }

    /// The last run as a line for the owner, and whether it needs them:
    /// a retry in progress, a pause and why, or what became of the last due
    /// run. `None` before the first run.
    pub fn last_run_line(&self) -> Option<(String, bool)> {
        let routine = self;
        let run = routine.last_run.as_ref()?;
        let when = local_time(run.due_at, &routine.timezone);
        let error = run.error.as_ref().and_then(|e| e.message.clone());
        if routine.retrying {
            let progress = match run.status {
                RunStatus::Queued => "Retrying: waiting to start",
                RunStatus::Checking | RunStatus::Running => "Retrying: running now",
                _ => "Retrying: checking the result",
            };
            return Some((progress.to_owned(), false));
        }
        if !routine.enabled
            && let Some(reason) = &routine.paused_reason
        {
            let why = match reason {
                PausedReason::Repeated => {
                    format!("Paused after {} failed runs", routine.failed_runs)
                }
                _ => "Paused: retrying won't fix the last failure".to_owned(),
            };
            let detail = error.map_or_else(String::new, |e| format!(" ({e})"));
            return Some((format!("{why}{detail}"), true));
        }
        let (mut text, attention) = last_run_status(run, &when, error);
        if let Some(check) = run
            .check
            .as_ref()
            .and_then(|check| check_note(&run.status, check))
        {
            text = format!("{text} · {check}");
        }
        Some((
            text,
            attention && (routine.failed_runs > 0 || run.status == RunStatus::Skipped),
        ))
    }

    /// The row's note that a check runs first, with how many Vault entries
    /// it reads; `None` without a check.
    pub fn check_label(&self) -> Option<String> {
        self.check.as_ref()?;
        Some(match self.check_secrets.len() {
            0 => "Check".to_owned(),
            1 => "Check · 1 Vault entry".to_owned(),
            n => format!("Check · {n} Vault entries"),
        })
    }

    /// The Vault entries its check reads, by name; `None` when it reads none.
    pub fn check_secrets_line(&self) -> Option<String> {
        (self.check.is_some() && !self.check_secrets.is_empty())
            .then(|| format!("Reads from Vault: {}", self.check_secrets.join(", ")))
    }

    /// Each of `runs` on one line, in order: when it was due, how it
    /// ended, and what it cost.
    pub fn recent_run_lines(&self, runs: &[RecentRun]) -> Vec<String> {
        runs.iter()
            .map(|run| recent_run_line(run, &self.timezone))
            .collect()
    }
}

/// How a run's check ended and how long it ran, once it ended.
fn check_note(status: &RunStatus, check: &LastCheck) -> Option<String> {
    let took = check.duration_ms.map(duration);
    let what = match &check.outcome {
        CheckOutcome::Running => return None,
        _ if *status == RunStatus::Skipped => {
            return took.map(|took| format!("check took {took}"));
        }
        CheckOutcome::NothingNew => "nothing new".to_owned(),
        CheckOutcome::Found => "found work".to_owned(),
        CheckOutcome::Failed => match check.exit_code {
            Some(code) => format!("failed with exit code {code}"),
            None => "failed".to_owned(),
        },
        CheckOutcome::Stopped => "stopped".to_owned(),
        CheckOutcome::Unknown => "unknown outcome".to_owned(),
        CheckOutcome::NotStarted => "did not start".to_owned(),
        CheckOutcome::Other(outcome) => outcome.replace('_', " "),
    };
    Some(match took {
        Some(took) => format!("check {what} in {took}"),
        None => format!("check {what}"),
    })
}

fn duration(ms: i64) -> String {
    match ms / 1000 {
        0 => "under 1s".to_owned(),
        s @ 1..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m {}s", s / 60, s % 60),
        s => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

fn recent_run_line(run: &RecentRun, timezone: &str) -> String {
    let status = match &run.status {
        RunStatus::Checking => "Checking".to_owned(),
        RunStatus::Queued => "Waiting to start".to_owned(),
        RunStatus::Running => "Running".to_owned(),
        RunStatus::Skipped => match run.skip_reason {
            Some(SkipReason::NothingNew) => "Nothing new".to_owned(),
            skip => format!("Skipped: {}", skip_reason(skip)),
        },
        RunStatus::NoNews => "No news".to_owned(),
        RunStatus::Completed => "Completed".to_owned(),
        RunStatus::Interrupted => "Stopped".to_owned(),
        RunStatus::Failed => "Failed".to_owned(),
        RunStatus::Uncertain => "Outcome unknown".to_owned(),
        RunStatus::Other(status) => status.clone(),
    };
    let check = match run.status {
        RunStatus::Skipped => None,
        _ => run
            .check
            .as_ref()
            .and_then(|check| check_note(&run.status, check)),
    };
    let tokens = match (run.input_tokens, run.output_tokens) {
        (Some(0), Some(0)) => Some("0 tokens".to_owned()),
        (Some(input), Some(output)) => {
            Some(format!("{} in, {} out tokens", count(input), count(output)))
        }
        _ => None,
    };
    let tools = run.tool_calls.map(|calls| match calls {
        1 => "1 tool call".to_owned(),
        calls => format!("{calls} tool calls"),
    });
    [Some(local_time(run.due_at, timezone)), Some(status), check]
        .into_iter()
        .chain([run.duration_ms.map(duration), tokens, tools])
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn skip_reason(skip: Option<SkipReason>) -> &'static str {
    match skip {
        Some(SkipReason::Overlap) => "the previous run was still going",
        Some(SkipReason::QueueFull) => "too many messages were waiting",
        Some(SkipReason::ProviderUnavailable) => "no provider was available",
        Some(SkipReason::CheckCancelled) => "its check was stopped",
        Some(SkipReason::CheckUnavailable) => "its check could not start",
        Some(SkipReason::NothingNew | SkipReason::Unknown) | None => "it could not start",
    }
}

/// A count of tokens, rounded past a thousand: 950, 2.4k, 1.3M.
fn count(n: i64) -> String {
    match n {
        ..1_000 => n.to_string(),
        // Up to where one decimal would round to "1000.0k".
        1_000..999_950 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

fn last_run_status(run: &LastRun, when: &str, error: Option<String>) -> (String, bool) {
    let status = run.status.as_str();
    match run.status {
        RunStatus::Skipped if run.skip_reason == Some(SkipReason::NothingNew) => {
            (format!("Last run {when}: nothing new"), false)
        }
        RunStatus::NoNews => (format!("Last run {when}: no news"), false),
        RunStatus::Failed | RunStatus::Uncertain | RunStatus::Interrupted => {
            let detail = error.unwrap_or_else(|| status.to_owned());
            (format!("Last run {when} {status}: {detail}"), true)
        }
        // Someone stopped it: Stop, a pause, a deletion or a removed check.
        RunStatus::Skipped if run.skip_reason == Some(SkipReason::CheckCancelled) => (
            format!("Skipped {when}: {}", skip_reason(run.skip_reason)),
            false,
        ),
        RunStatus::Skipped => (
            format!("Skipped {when}: {}", skip_reason(run.skip_reason)),
            true,
        ),
        RunStatus::Checking => (format!("Checking for new work (due {when})"), false),
        RunStatus::Queued | RunStatus::Running => (format!("Running now (due {when})"), false),
        RunStatus::Completed | RunStatus::Other(_) => (format!("Last run {when}: {status}"), false),
    }
}

/// When a trigger last woke its bot, in the device's time zone.
pub fn last_woke(at: DateTime<Utc>) -> String {
    format!(
        "Last woke {}",
        at.with_timezone(&chrono::Local).format("%a %-d %b, %H:%M")
    )
}

/// A watcher's deadline: its time when it is today, else its date.
pub fn watcher_deadline<Tz: chrono::TimeZone>(
    until: DateTime<Tz>,
    today: chrono::NaiveDate,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    if until.date_naive() == today {
        until.format("%H:%M").to_string()
    } else {
        until.format("%b %-d").to_string()
    }
}

fn watcher_duration(minutes: i64) -> String {
    match minutes {
        ..=59 => format!("{minutes} min"),
        60..1440 => format!("{} hr", minutes / 60),
        1440..2880 => "1 day".to_owned(),
        _ => format!("{} days", minutes / 1440),
    }
}

/// When a watcher last checked and what it found, or why it has not.
pub fn watcher_last_check(watcher: &Watcher, now: DateTime<Utc>) -> String {
    let Some(at) = watcher.last_checked_at else {
        return match &watcher.last_status {
            Some(status) => format!("not checked yet: {status}"),
            None => "not checked yet".to_owned(),
        };
    };
    let minutes = (now - at).num_minutes();
    let when = if minutes <= 0 {
        "just now".to_owned()
    } else {
        format!("{} ago", watcher_duration(minutes))
    };
    match &watcher.last_status {
        Some(status) => format!("checked {when}: {status}"),
        None => format!("checked {when}"),
    }
}

/// When a watcher checks next, or that it is checking now.
pub fn watcher_next(watcher: &Watcher, now: DateTime<Utc>) -> Option<String> {
    let at = match watcher.status {
        WatcherStatus::Checking => return Some("checking now".to_owned()),
        WatcherStatus::Waiting => watcher.next_check_at?,
        WatcherStatus::Waking | WatcherStatus::Ended | WatcherStatus::Unknown => return None,
    };
    Some(match (at - now).num_minutes() {
        _ if at <= now => "next check due now".to_owned(),
        0 => "next check in <1 min".to_owned(),
        minutes => format!("next check in {}", watcher_duration(minutes)),
    })
}

/// How often a webhook may wake the bot, at most.
pub fn webhook_pace(minutes: i64) -> String {
    match minutes {
        1 => "at most every minute".to_owned(),
        m if m % 60 == 0 && m > 60 => format!("at most every {} hours", m / 60),
        60 => "at most hourly".to_owned(),
        m => format!("at most every {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::{describe_cron, describe_hours};
    use super::{watcher_deadline, watcher_last_check, watcher_next};
    use crate::routines::{ActiveHours, RecentRun, Routine, Watcher};
    use serde_json::json;

    #[test]
    fn common_cron_schedules_read_as_prose() {
        for (cron, readable) in [
            ("0 */6 * * *", "Every 6 hours"),
            ("* * * * *", "Every minute"),
            ("*/1 * * * *", "Every minute"),
            ("*/15 * * * *", "Every 15 minutes"),
            ("0 * * * *", "Every hour"),
            ("0 */1 * * *", "Every hour"),
            ("30 * * * *", "Every hour at :30"),
            ("5 */2 * * *", "Every 2 hours at :05"),
            ("0 0 * * *", "Daily at 00:00"),
            ("59 23 * * *", "Daily at 23:59"),
            ("0 9 * * 1-5", "Weekdays at 09:00"),
            ("0 9 * * 1", "Mondays at 09:00"),
            ("0 9 * * 0", "Sundays at 09:00"),
            ("0 9 * * 7", "Sundays at 09:00"),
            ("0 9 15 * *", "Monthly on day 15 at 09:00"),
            ("0 9 1 1 *", "Yearly on 1 January at 09:00"),
            ("0 9 29 2 *", "Yearly on 29 February at 09:00"),
            ("  0\t*/6  * *   * ", "Every 6 hours"),
        ] {
            assert_eq!(describe_cron(cron), readable, "{cron}");
        }
    }

    #[test]
    fn active_hours_read_as_days_and_a_span() {
        let hours = |days: &[&str], start: &str, end: &str| ActiveHours {
            days: days.iter().map(|d| (*d).to_owned()).collect(),
            start: start.to_owned(),
            end: end.to_owned(),
        };
        for (value, readable) in [
            (
                hours(&["mon", "tue", "wed", "thu", "fri"], "08:00", "18:00"),
                "Weekdays 08:00 to 18:00",
            ),
            (
                hours(&["sat", "sun"], "10:00", "12:00"),
                "Weekends 10:00 to 12:00",
            ),
            (
                hours(
                    &["mon", "tue", "wed", "thu", "fri", "sat", "sun"],
                    "07:00",
                    "22:00",
                ),
                "Every day 07:00 to 22:00",
            ),
            (
                hours(&["mon", "wed"], "09:00", "17:30"),
                "Mon, Wed 09:00 to 17:30",
            ),
        ] {
            assert_eq!(describe_hours(&value), readable);
        }
    }

    #[test]
    fn uncommon_schedules_show_a_description_beside_their_cron() {
        for (cron, readable) in [
            ("*/7 * * * *", "At every 7 minutes (*/7 * * * *)"),
            (
                "0 9 * * 1,3",
                "At 09:00, on Monday and Wednesday (0 9 * * 1,3)",
            ),
            ("0 9-17 * * *", "At minute 0, of hour 9-17 (0 9-17 * * *)"),
        ] {
            assert_eq!(describe_cron(cron), readable, "{cron}");
        }
    }

    #[test]
    fn schedules_croner_or_the_server_rejects_keep_their_cron() {
        for cron in [
            "@daily",
            "0 9 * * MON",
            "*/0 * * * *",
            "60 9 * * *",
            "0 24 * * *",
            "0 9 0 * *",
            "0 9 32 * *",
            "0 9 1 13 *",
            "0 9 * * 8",
            "+5 9 * * *",
            "0 9 * *",
            "0 9 * * * *",
            "",
        ] {
            assert_eq!(describe_cron(cron), cron);
        }
    }

    #[test]
    fn a_routine_card_flags_pauses_and_undismissed_failures_only() {
        let routine = |extra: serde_json::Value| -> Routine {
            let mut value = serde_json::json!({
                "id": uuid::Uuid::nil(), "name": "Tickets", "prompt": "p",
                "cron": "0 * * * *", "timezone": "Europe/Paris", "enabled": true,
                "next_run_at": null, "updated_at": "2026-11-08T03:00:00Z",
                "last_run": { "due_at": "2026-11-08T02:00:00Z", "status": "failed",
                              "skip_reason": null,
                              "error": { "code": "provider_unavailable",
                                         "message": "the provider process exited" } },
            });
            for (key, field) in extra.as_object().unwrap() {
                value[key] = field.clone();
            }
            serde_json::from_value(value).unwrap()
        };
        let (text, attention) = routine(serde_json::json!({ "failed_runs": 1 }))
            .last_run_line()
            .unwrap();
        assert!(attention);
        assert!(
            text.ends_with("failed: the provider process exited"),
            "{text}"
        );
        let (_, attention) = routine(serde_json::json!({})).last_run_line().unwrap();
        assert!(!attention, "dismissed failures stay visible but quiet");
        let (text, attention) = routine(serde_json::json!({
            "enabled": false, "failed_runs": 3, "paused_reason": "repeated",
        }))
        .last_run_line()
        .unwrap();
        assert!(attention);
        assert_eq!(
            text,
            "Paused after 3 failed runs (the provider process exited)"
        );
        let (text, attention) = routine(serde_json::json!({
            "enabled": false, "failed_runs": 1, "paused_reason": "needs_action", "retrying": true,
            "last_run": { "due_at": "2026-11-08T02:00:00Z", "status": "running",
                          "skip_reason": null, "error": null },
        }))
        .last_run_line()
        .unwrap();
        assert!(!attention, "a retry in progress hides the old failure");
        assert_eq!(text, "Retrying: running now");
        let skipped = |reason: &str| {
            routine(serde_json::json!({
                "last_run": { "due_at": "2026-11-08T02:00:00Z", "status": "skipped",
                              "skip_reason": reason, "error": null },
            }))
            .last_run_line()
            .unwrap()
        };
        let (text, attention) = skipped("nothing_new");
        assert!(!attention, "a check that found nothing is a normal run");
        assert!(text.ends_with(": nothing new"), "{text}");
        let (text, attention) = skipped("check_unavailable");
        assert!(attention);
        assert!(text.ends_with(": its check could not start"), "{text}");
        let (text, attention) = skipped("check_cancelled");
        assert!(!attention, "a check someone stopped needs no action");
        assert_eq!(text, "Skipped Sun 8 Nov, 03:00: its check was stopped");
        let (text, attention) = routine(serde_json::json!({
            "quiet": true,
            "last_run": { "due_at": "2026-11-08T02:00:00Z", "status": "no_news",
                          "skip_reason": null, "error": null },
        }))
        .last_run_line()
        .unwrap();
        assert!(!attention, "a run with no news is a normal run");
        assert_eq!(text, "Last run Sun 8 Nov, 03:00: no news");
    }

    #[test]
    fn a_routine_card_says_how_its_last_check_ended_and_how_long_it_ran() {
        let line = |status: &str, skip: Option<&str>, check: serde_json::Value| -> String {
            let routine: Routine = serde_json::from_value(serde_json::json!({
                "id": uuid::Uuid::nil(), "name": "Leads", "prompt": "p", "check": "./leads.sh",
                "cron": "0 9 * * *", "timezone": "UTC", "enabled": true,
                "next_run_at": null, "updated_at": "2026-11-08T03:00:00Z",
                "last_run": { "due_at": "2026-11-08T09:00:00Z", "status": status,
                              "skip_reason": skip, "error": null, "check": check },
            }))
            .unwrap();
            routine.last_run_line().unwrap().0
        };
        assert_eq!(
            line(
                "skipped",
                Some("nothing_new"),
                serde_json::json!({ "outcome": "nothing_new", "duration_ms": 2400 })
            ),
            "Last run Sun 8 Nov, 09:00: nothing new · check took 2s"
        );
        assert_eq!(
            line(
                "completed",
                None,
                serde_json::json!({ "outcome": "found", "duration_ms": 95_000 })
            ),
            "Last run Sun 8 Nov, 09:00: completed · check found work in 1m 35s"
        );
        assert_eq!(
            line(
                "completed",
                None,
                serde_json::json!({ "outcome": "failed", "exit_code": 6, "duration_ms": 300 })
            ),
            "Last run Sun 8 Nov, 09:00: completed · check failed with exit code 6 in under 1s"
        );
        assert_eq!(
            line(
                "checking",
                None,
                serde_json::json!({ "outcome": "running" })
            ),
            "Checking for new work (due Sun 8 Nov, 09:00)"
        );
    }

    #[test]
    fn a_routine_card_shows_its_check_and_the_vault_entries_it_reads() {
        let routine = |extra: serde_json::Value| -> Routine {
            let mut value = serde_json::json!({
                "id": uuid::Uuid::nil(), "name": "Leads", "prompt": "p",
                "cron": "0 9 * * *", "timezone": "UTC", "enabled": true,
                "next_run_at": null, "updated_at": "2026-11-08T03:00:00Z",
            });
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value(value).unwrap()
        };
        let both = routine(serde_json::json!({
            "check": "./leads.sh", "check_secrets": ["crm", "crm-backup"]
        }));
        assert_eq!(both.check.as_deref(), Some("./leads.sh"));
        assert_eq!(
            both.check_label().as_deref(),
            Some("Check · 2 Vault entries")
        );
        assert_eq!(
            both.check_secrets_line().as_deref(),
            Some("Reads from Vault: crm, crm-backup")
        );
        let one = routine(serde_json::json!({ "check": "./leads.sh", "check_secrets": ["crm"] }));
        assert_eq!(one.check_label().as_deref(), Some("Check · 1 Vault entry"));
        let bare = routine(serde_json::json!({ "check": "./leads.sh" }));
        assert_eq!(
            (bare.check_label().as_deref(), bare.check_secrets_line()),
            (Some("Check"), None)
        );
        let neither = routine(serde_json::json!({}));
        assert_eq!(
            (
                neither.check.as_deref(),
                neither.check_label(),
                neither.check_secrets_line()
            ),
            (None, None, None)
        );
    }

    #[test]
    fn watcher_labels_show_the_deadline_and_check_times() {
        let now = "2026-11-20T08:00:00Z".parse().unwrap();
        let watcher: Watcher = serde_json::from_value(json!({
            "id": "c7947c9e-2f91-4fb5-8fcc-ec4b20ca9307", "purpose": "Domain availability",
            "until": "2026-12-04T10:00:00Z", "status": "waiting",
            "last_status": "unavailable", "last_checked_at": "2026-11-20T07:58:00Z",
            "next_check_at": "2026-11-20T08:13:00Z", "last_output": null,
        }))
        .unwrap();
        let today = "2026-11-20".parse().unwrap();
        assert_eq!(watcher_deadline(watcher.until, today), "Dec 4");
        let tonight: chrono::DateTime<chrono::Utc> = "2026-11-20T18:30:00Z".parse().unwrap();
        assert_eq!(watcher_deadline(tonight, today), "18:30");
        assert_eq!(
            watcher_last_check(&watcher, now),
            "checked 2 min ago: unavailable"
        );
        assert_eq!(
            watcher_next(&watcher, now).as_deref(),
            Some("next check in 13 min")
        );
        assert_eq!(
            watcher_next(&watcher, "2026-11-20T08:13:01Z".parse().unwrap()).as_deref(),
            Some("next check due now")
        );
    }

    #[test]
    fn watcher_labels_show_a_first_check_in_progress() {
        let now = "2026-11-20T08:00:00Z".parse().unwrap();
        let watcher: Watcher = serde_json::from_value(json!({
            "id": "c7947c9e-2f91-4fb5-8fcc-ec4b20ca9307", "purpose": "Domain availability",
            "until": "2026-12-04T10:00:00Z", "status": "checking",
            "last_status": null, "last_checked_at": null, "next_check_at": null, "last_output": null,
        })).unwrap();
        assert_eq!(watcher_last_check(&watcher, now), "not checked yet");
        assert_eq!(watcher_next(&watcher, now).as_deref(), Some("checking now"));
    }

    #[test]
    fn a_watcher_that_never_ran_says_why() {
        let now = "2026-11-20T08:00:00Z".parse().unwrap();
        let watcher: Watcher = serde_json::from_value(json!({
            "id": "c7947c9e-2f91-4fb5-8fcc-ec4b20ca9307", "purpose": "Domain availability",
            "until": "2026-12-04T10:00:00Z", "status": "waiting",
            "last_status": "check did not run: the computer was not available",
            "last_checked_at": null, "next_check_at": "2026-11-20T08:01:00Z", "last_output": null,
        }))
        .unwrap();
        assert_eq!(
            watcher_last_check(&watcher, now),
            "not checked yet: check did not run: the computer was not available"
        );
    }

    #[test]
    fn recent_runs_show_how_each_ended_and_what_it_cost() {
        let routine: Routine = serde_json::from_value(json!({
            "id": uuid::Uuid::nil(), "name": "Leads", "prompt": "p",
            "cron": "0 9 * * *", "timezone": "Europe/Paris", "enabled": true,
            "next_run_at": null, "updated_at": "2026-11-08T03:00:00Z", "last_run": null,
        }))
        .unwrap();
        let runs: Vec<RecentRun> = serde_json::from_value(json!([
                { "due_at": "2026-11-10T08:00:00Z", "status": "completed", "skip_reason": null,
                  "check": { "outcome": "found", "duration_ms": 2_300 }, "duration_ms": 192_400, "input_tokens": 24_310,
                  "output_tokens": 850, "tool_calls": 7 },
                { "due_at": "2026-11-09T08:00:00Z", "status": "skipped",
                  "skip_reason": "nothing_new", "check": { "outcome": "nothing_new", "duration_ms": 1_200 }, "duration_ms": 1_200,
                  "input_tokens": 0, "output_tokens": 0, "tool_calls": 0 },
                { "due_at": "2026-11-08T08:00:00Z", "status": "uncertain", "skip_reason": null,
                  "check": { "outcome": "unknown" }, "duration_ms": null, "input_tokens": null,
                  "output_tokens": null, "tool_calls": 1 },
                { "due_at": "2026-11-07T08:00:00Z", "status": "skipped",
                  "skip_reason": "queue_full", "check": null, "duration_ms": 0,
                  "input_tokens": 0, "output_tokens": 0, "tool_calls": 0 },
        ]))
        .unwrap();
        assert_eq!(
            routine.recent_run_lines(&runs),
            [
                "Tue 10 Nov, 09:00 · Completed · check found work in 2s · 3m 12s \
                 · 24.3k in, 850 out tokens · 7 tool calls",
                "Mon 9 Nov, 09:00 · Nothing new · 1s · 0 tokens · 0 tool calls",
                "Sun 8 Nov, 09:00 · Outcome unknown · check unknown outcome · 1 tool call",
                "Sat 7 Nov, 09:00 · Skipped: too many messages were waiting · under 1s \
                 · 0 tokens · 0 tool calls",
            ]
        );
    }
}
