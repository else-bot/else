//! What an owner message's turn says under it: queued, working, waiting
//! (on the owner, other bots or jobs), stopped, failed or unknown, and a
//! turn continued after the attempt limit. Shared by the desktop and the
//! phone.

use chrono::{DateTime, Utc};
use else_wire::outgoing::DraftStatus;
use else_wire::turns::{ActiveStep, StepKind, Turn, TurnStatus};

/// Format a non-negative duration for task rows and running steps.
pub fn format_elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

/// What a running tool step says in the chat, with its duration and whether
/// nothing has been heard from the provider for a while.
pub fn step_label(step: &ActiveStep, now: DateTime<Utc>) -> String {
    let what = match step.kind {
        StepKind::Command => "Running a command",
        StepKind::ReadFiles => "Reading files",
        StepKind::EditFiles => "Editing files",
        StepKind::SearchFiles => "Searching files",
        StepKind::Browser => "Using the browser",
        StepKind::Tool | StepKind::Unknown => "Running a tool",
    };
    let step_secs = (now - step.started_at).num_seconds().max(0);
    let elapsed = format_elapsed(step_secs);
    match step.quiet_since {
        Some(since) => {
            let quiet_secs = (now - since).num_seconds().max(0);
            if (step_secs - quiet_secs).abs() < 5 {
                format!("{what} · {elapsed} · no update")
            } else {
                format!(
                    "{what} · {elapsed} · no update for {}",
                    format_elapsed(quiet_secs)
                )
            }
        }
        None => format!("{what} · {elapsed}"),
    }
}

/// "Waiting for Scout and 2 jobs": what a bot waits on, by the bots its
/// open tasks went to, how many tasks, and how many jobs.
pub fn waiting_for(names: &[&str], tasks: usize, jobs: usize) -> String {
    let jobs_text = match jobs {
        1 => "a job".to_owned(),
        jobs => format!("{jobs} jobs"),
    };
    let who = match names {
        [] if jobs > 0 && tasks == 0 => return format!("Waiting on {jobs_text}"),
        [] => "another bot".to_owned(),
        [name] => (*name).to_owned(),
        many => format!("{} bots", many.len()),
    };
    if jobs > 0 {
        format!("Waiting for {who} and {jobs_text}")
    } else if tasks > names.len().max(1) {
        format!("Waiting for {who} · {tasks} tasks")
    } else {
        format!("Waiting for {who}")
    }
}

/// The turn's status line and whether it reports a failure.
pub fn label(turn: &Turn) -> (String, bool) {
    use else_wire::questions::QuestionUse;
    let (label, error) = status_label(turn);
    if !turn.status.is_unsuccessful() {
        return (label, error);
    }
    let used = |pick: fn(&QuestionUse) -> bool| {
        turn.questions
            .iter()
            .any(|q| q.used.as_ref().is_some_and(pick))
    };
    let note = if used(|u| matches!(u, QuestionUse::Completed { .. })) {
        "An approved action had already run."
    } else if used(|u| matches!(u, QuestionUse::Started { .. })) {
        "An approved action had started; its outcome is unknown."
    } else {
        return (label, error);
    };
    let label = label.trim_end().trim_end_matches('.');
    (format!("{label}. {note}"), error)
}

/// When the target reply's current step started, if `turn` waits to be read
/// mid-turn by a working reply whose provider steers mid-turn.
pub fn joined_step_started_at(turn: &Turn, target: Option<&Turn>) -> Option<DateTime<Utc>> {
    if !turn.waiting_to_be_read() {
        return None;
    }
    let reply = target?;
    if !reply.status.is_working() || !reply.steers_mid_turn {
        return None;
    }
    reply
        .active_step
        .as_ref()
        .map(|step| step.started_at)
        .or(reply.step_started_at)
        .or(reply.started_at)
}

/// Like [`label`], using the target reply's status, steering capability, and
/// step start time when `turn` joined another reply and has not been read yet.
pub fn label_in(turn: &Turn, target: Option<&Turn>, now: DateTime<Utc>) -> (String, bool) {
    if turn.waiting_to_be_read()
        && let Some(reply) = target
    {
        if reply.status == TurnStatus::Waiting {
            return ("Will read when this reply continues".into(), false);
        }
        if !reply.steers_mid_turn {
            return ("Will read when this reply finishes".into(), false);
        }
        if let Some(started) = joined_step_started_at(turn, Some(reply)) {
            let elapsed = format_elapsed((now - started).num_seconds());
            return (format!("Will read after current step · {elapsed}"), false);
        }
        return ("Will read after current step".into(), false);
    }
    label(turn)
}

fn waiting_label(turn: &else_wire::turns::Turn) -> String {
    let open = turn.open_delegations();
    let mut bots: Vec<(uuid::Uuid, &str)> = Vec::new();
    for task in &open {
        if !bots.iter().any(|(id, _)| *id == task.target_bot_id) {
            bots.push((task.target_bot_id, &task.target_name));
        }
    }
    let names: Vec<&str> = bots.into_iter().map(|(_, name)| name).collect();
    let jobs = turn.mcp_waits.len() + turn.computer_job_waits.len();
    waiting_for(&names, open.len(), jobs)
}

fn status_label(turn: &else_wire::turns::Turn) -> (String, bool) {
    let detail = turn
        .error
        .as_ref()
        .and_then(|e| e.message.clone())
        .unwrap_or_default();
    let continued = turn.limit_continued.map(|c| {
        format!(
            "Continued after the {}-minute limit ({}/{})",
            c.minutes, c.count, c.max
        )
    });
    match turn.status {
        TurnStatus::Queued if turn.taken_by_reply() => (String::new(), false),
        TurnStatus::Queued if turn.waiting_to_be_read() => (
            if turn.steers_mid_turn {
                "Will read after current step"
            } else {
                "Will read when this reply finishes"
            }
            .into(),
            false,
        ),
        TurnStatus::Queued | TurnStatus::Preparing | TurnStatus::Sending | TurnStatus::Running
            if continued.is_some() =>
        {
            (continued.unwrap_or_default(), false)
        }
        TurnStatus::Queued => ("Queued".into(), false),
        TurnStatus::Preparing | TurnStatus::Sending | TurnStatus::Running => {
            ("Working".into(), false)
        }
        TurnStatus::Waiting if turn.waits_on_job() => (waiting_label(turn), false),
        TurnStatus::Cancelling => ("Stopping…".into(), false),
        TurnStatus::Waiting
            if turn
                .skill_installs
                .iter()
                .any(|r| r.status == else_wire::skills::SkillInstallStatus::Pending) =>
        {
            ("Waiting for your skill approval…".into(), false)
        }
        TurnStatus::Waiting if turn.secret_requests.iter().any(|r| r.is_pending()) => (
            "Waiting for you to answer the secret request…".into(),
            false,
        ),
        TurnStatus::Waiting
            if turn
                .outgoing_drafts
                .iter()
                .any(|d| d.status == DraftStatus::Pending) =>
        {
            ("Waiting for your approval…".into(), false)
        }
        TurnStatus::Waiting
            if turn
                .questions
                .iter()
                .any(|q| q.is_pending() && q.is_approval()) =>
        {
            ("Waiting for your approval…".into(), false)
        }
        TurnStatus::Waiting if turn.questions.iter().any(|q| q.is_pending()) => {
            ("Waiting for your answer…".into(), false)
        }
        TurnStatus::Waiting if turn.social_setups.iter().any(|setup| setup.is_pending()) => {
            ("Waiting for you to connect an account…".into(), false)
        }
        TurnStatus::Waiting => (format!("{}…", waiting_label(turn)), false),
        TurnStatus::Interrupted => (
            if turn.error.as_ref().is_some_and(|e| e.code == "cancelled") {
                "Stopped before it ran".into()
            } else {
                "Stopped".into()
            },
            false,
        ),
        TurnStatus::Failed => (format!("Failed. {detail}"), true),
        TurnStatus::Uncertain => (format!("Outcome unknown. {detail}"), true),
        TurnStatus::Completed | TurnStatus::Unknown => (String::new(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::label as turn_label;

    #[test]
    fn social_setup_waits_for_the_owner_to_connect() {
        let turn = serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::nil(),
            "request_id": uuid::Uuid::nil(),
            "turn_no": 1,
            "provider_id": "synthetic",
            "status": "waiting",
            "error": null,
            "effect_uncertain": false,
            "social_setups": [{
                "id": uuid::Uuid::nil(),
                "provider": "telegram",
                "reason": "Summarize mentions",
                "status": "pending",
                "connection_id": null
            }]
        }))
        .unwrap();
        assert_eq!(
            turn_label(&turn),
            ("Waiting for you to connect an account…".into(), false)
        );
    }

    #[test]
    fn a_joined_message_status_reflects_steering_capability_and_target_state() {
        let queued = |steer_status: serde_json::Value, steers_mid_turn: bool| {
            serde_json::from_value(serde_json::json!({
                "id": uuid::Uuid::nil(),
                "request_id": uuid::Uuid::nil(),
                "turn_no": 2,
                "provider_id": if steers_mid_turn { "claude" } else { "grok" },
                "steers_mid_turn": steers_mid_turn,
                "status": "queued",
                "error": null,
                "effect_uncertain": false,
                "steered_into": uuid::Uuid::nil(),
                "steer_status": steer_status,
            }))
            .unwrap()
        };
        let standalone = serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::nil(),
            "request_id": uuid::Uuid::nil(),
            "turn_no": 2,
            "provider_id": "claude",
            "steers_mid_turn": true,
            "status": "queued",
            "error": null,
            "effect_uncertain": false,
        }))
        .unwrap();
        assert_eq!(turn_label(&standalone), ("Queued".into(), false));

        for status in ["pending", "sending"] {
            assert_eq!(
                turn_label(&queued(serde_json::json!(status), true)),
                ("Will read after current step".into(), false)
            );
            assert_eq!(
                turn_label(&queued(serde_json::json!(status), false)),
                ("Will read when this reply finishes".into(), false)
            );
        }
        assert_eq!(
            turn_label(&queued(serde_json::json!("delivered"), true)),
            (String::new(), false)
        );

        let now: chrono::DateTime<chrono::Utc> = "2026-12-29T10:05:12Z".parse().unwrap();
        let target: else_wire::turns::Turn = serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::nil(),
            "request_id": uuid::Uuid::nil(),
            "turn_no": 1,
            "provider_id": "claude",
            "steers_mid_turn": true,
            "status": "running",
            "started_at": "2026-12-29T10:00:00Z",
            "step_started_at": "2026-12-29T10:04:00Z",
            "error": null,
            "effect_uncertain": false,
        }))
        .unwrap();
        assert_eq!(
            super::label_in(
                &queued(serde_json::json!("sending"), true),
                Some(&target),
                now
            ),
            ("Will read after current step · 1m 12s".into(), false)
        );
        let active_step_target: else_wire::turns::Turn =
            serde_json::from_value(serde_json::json!({
                "id": uuid::Uuid::nil(),
                "request_id": uuid::Uuid::nil(),
                "turn_no": 1,
                "provider_id": "claude",
                "steers_mid_turn": true,
                "status": "running",
                "started_at": "2026-12-29T10:00:00Z",
                "step_started_at": "2026-12-29T10:04:00Z",
                "active_step": {
                    "kind": "command",
                    "started_at": "2026-12-29T10:01:02Z"
                },
                "error": null,
                "effect_uncertain": false,
            }))
            .unwrap();
        assert_eq!(
            super::label_in(
                &queued(serde_json::json!("sending"), true),
                Some(&active_step_target),
                now
            ),
            ("Will read after current step · 4m 10s".into(), false)
        );
        let fallback_target: else_wire::turns::Turn = serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::nil(),
            "request_id": uuid::Uuid::nil(),
            "turn_no": 1,
            "provider_id": "claude",
            "steers_mid_turn": true,
            "status": "running",
            "started_at": "2026-12-29T10:04:30Z",
            "error": null,
            "effect_uncertain": false,
        }))
        .unwrap();
        assert_eq!(
            super::label_in(
                &queued(serde_json::json!("pending"), true),
                Some(&fallback_target),
                now
            ),
            ("Will read after current step · 42s".into(), false)
        );
        let non_steering_target: else_wire::turns::Turn =
            serde_json::from_value(serde_json::json!({
                "id": uuid::Uuid::nil(),
                "request_id": uuid::Uuid::nil(),
                "turn_no": 1,
                "provider_id": "grok",
                "steers_mid_turn": false,
                "status": "running",
                "started_at": "2026-12-29T10:00:00Z",
                "step_started_at": "2026-12-29T10:04:00Z",
                "active_step": {
                    "kind": "command",
                    "started_at": "2026-12-29T10:04:00Z"
                },
                "error": null,
                "effect_uncertain": false,
            }))
            .unwrap();
        assert_eq!(
            super::label_in(
                &queued(serde_json::json!("pending"), false),
                Some(&non_steering_target),
                now
            ),
            ("Will read when this reply finishes".into(), false)
        );
        assert_eq!(
            super::joined_step_started_at(
                &queued(serde_json::json!("pending"), false),
                Some(&non_steering_target)
            ),
            None
        );
        let waiting_target: else_wire::turns::Turn = serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::nil(),
            "request_id": uuid::Uuid::nil(),
            "turn_no": 1,
            "provider_id": "claude",
            "steers_mid_turn": true,
            "status": "waiting",
            "started_at": "2026-12-29T10:00:00Z",
            "error": null,
            "effect_uncertain": false,
        }))
        .unwrap();
        assert_eq!(
            super::label_in(
                &queued(serde_json::json!("pending"), true),
                Some(&waiting_target),
                now
            ),
            ("Will read when this reply continues".into(), false)
        );
        assert_eq!(
            super::joined_step_started_at(
                &queued(serde_json::json!("pending"), true),
                Some(&waiting_target)
            ),
            None
        );
    }

    #[test]
    fn a_turn_continued_after_the_attempt_limit_says_so_until_it_ends() {
        let turn = |status: &str| {
            serde_json::from_value(serde_json::json!({
                "id": uuid::Uuid::nil(),
                "request_id": uuid::Uuid::nil(),
                "turn_no": 1,
                "provider_id": "codex",
                "status": status,
                "error": null,
                "effect_uncertain": false,
                "limit_continued": { "count": 2, "max": 4, "minutes": 30 },
            }))
            .unwrap()
        };
        for status in ["queued", "running"] {
            assert_eq!(
                turn_label(&turn(status)),
                ("Continued after the 30-minute limit (2/4)".into(), false)
            );
        }
        assert_eq!(turn_label(&turn("completed")), (String::new(), false));
    }

    #[test]
    fn a_failed_turn_says_whether_an_approved_action_ran() {
        let failed = |used: serde_json::Value| {
            serde_json::from_value(serde_json::json!({
                "id": uuid::Uuid::nil(),
                "request_id": uuid::Uuid::nil(),
                "turn_no": 1,
                "provider_id": "claude",
                "status": "failed",
                "error": { "code": "provider_policy",
                           "message": "Claude reported native agent activity (task_started)" },
                "effect_uncertain": false,
                "questions": [{
                    "id": uuid::Uuid::nil(), "kind": "external", "title": "Call github issue_write",
                    "choices": [], "status": "answered", "answer": "approve", "used": used
                }]
            }))
            .unwrap()
        };
        let reason = "Failed. Claude reported native agent activity (task_started)";
        let at = "2026-11-13T07:14:47Z";
        for (used, label) in [
            (serde_json::json!(null), reason.to_owned()),
            (
                serde_json::json!({ "outcome": "error", "at": at }),
                reason.to_owned(),
            ),
            (
                serde_json::json!({ "outcome": "completed", "at": at }),
                format!("{reason}. An approved action had already run."),
            ),
            (
                serde_json::json!({ "outcome": "started", "at": at }),
                format!("{reason}. An approved action had started; its outcome is unknown."),
            ),
        ] {
            assert_eq!(turn_label(&failed(used)), (label, true));
        }
    }

    #[test]
    fn a_running_tool_step_names_its_kind_duration_and_silence() {
        use super::step_label;
        use chrono::DateTime;
        use else_wire::turns::{ActiveStep, StepKind};

        let start = DateTime::parse_from_rfc3339("2026-12-29T10:00:00Z")
            .unwrap()
            .to_utc();
        let now = DateTime::parse_from_rfc3339("2026-12-29T10:04:10Z")
            .unwrap()
            .to_utc();
        for (kind, expected) in [
            (StepKind::Command, "Running a command · 4m 10s"),
            (StepKind::ReadFiles, "Reading files · 4m 10s"),
            (StepKind::EditFiles, "Editing files · 4m 10s"),
            (StepKind::SearchFiles, "Searching files · 4m 10s"),
            (StepKind::Browser, "Using the browser · 4m 10s"),
            (StepKind::Tool, "Running a tool · 4m 10s"),
            (StepKind::Unknown, "Running a tool · 4m 10s"),
        ] {
            let step = ActiveStep {
                kind,
                started_at: start,
                quiet_since: None,
            };
            assert_eq!(step_label(&step, now), expected);
        }

        let quiet_after_heartbeats = ActiveStep {
            kind: StepKind::Command,
            started_at: start,
            quiet_since: Some(
                DateTime::parse_from_rfc3339("2026-12-29T10:02:35Z")
                    .unwrap()
                    .to_utc(),
            ),
        };
        assert_eq!(
            step_label(&quiet_after_heartbeats, now),
            "Running a command · 4m 10s · no update for 1m 35s"
        );

        let quiet_from_start = ActiveStep {
            kind: StepKind::Command,
            started_at: start,
            quiet_since: Some(start),
        };
        assert_eq!(
            step_label(&quiet_from_start, now),
            "Running a command · 4m 10s · no update"
        );
    }
}
