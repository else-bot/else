//! Claude Code's `stream-json` events, validated against the turn's policy.

use std::collections::{HashMap, HashSet};

use else_wire::turns::StepKind;
use serde_json::Value;

use crate::app::providers::{FailureCode, LimitWindow, Steer, TurnOutcome, Usage};
use crate::app::tools::SERVER_NAME;
use crate::live_steps::step_kind_for_elsebot;
use crate::providers::cli::attempt::{Event, Protocol, StopCause, Violation};
use crate::providers::cli::json::Fields;
use crate::providers::cli::stream_json;

const FIELDS: Fields = Fields("Claude");

/// The placeholder model on assistant messages the CLI writes itself, such
/// as an API error, a usage limit, or an interruption. No model ran them.
const SYNTHETIC: &str = "<synthetic>";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultInfo {
    pub(super) success: bool,
    pub(super) message: String,
    /// Model turns the CLI ran; 0 means it ended before running any.
    pub(super) num_turns: Option<i64>,
    /// The CLI ended on an API error, not on the interruption it was sent.
    pub(super) api_error: bool,
}

/// A tool call the model made. The CLI answers a name outside its verified
/// inventory itself, with an error result and without running anything.
enum Call {
    Offered(String),
    Unoffered(String),
}

pub struct Tracker {
    expected_tools: Vec<String>,
    model: String,
    /// Models the CLI announced it switched to during this turn, latest
    /// last. It may go back to `model` at the start of each native turn.
    fallbacks: Vec<String>,
    message_uuid: String,
    pub(super) init_seen: bool,
    calls: HashMap<String, Call>,
    wrote_text: bool,
    separate: bool,
    activity: bool,
    /// Steered turns whose message was written to the CLI and not echoed
    /// yet. Each message's UUID is its turn's ID.
    steers: HashSet<uuid::Uuid>,
    /// else.bot's own notices written to the CLI and not echoed yet.
    notices: HashSet<uuid::Uuid>,
    /// The CLIProxyAPI root a proxied turn goes through.
    gateway: Option<String>,
}

impl Tracker {
    pub(super) fn new(expected_tools: Vec<String>, model: &str, message_uuid: &str) -> Self {
        let mut expected_tools = expected_tools;
        expected_tools.sort();
        Self {
            expected_tools,
            model: model.to_owned(),
            fallbacks: Vec::new(),
            message_uuid: message_uuid.to_owned(),
            init_seen: false,
            calls: HashMap::new(),
            wrote_text: false,
            separate: false,
            activity: false,
            steers: HashSet::new(),
            notices: HashSet::new(),
            gateway: None,
        }
    }

    /// Track a turn that goes through the CLIProxyAPI at `root`. The CLI
    /// retries a refused key for minutes; the gateway's refusal ends the
    /// turn at its first retry instead.
    pub(super) fn through(mut self, root: Option<String>) -> Self {
        self.gateway = root;
        self
    }

    fn on_retry(&self, event: &Value) -> Result<(), Violation> {
        let (Some(root), Some(status @ (401 | 403))) =
            (&self.gateway, event["error_status"].as_i64())
        else {
            return Ok(());
        };
        Err(Violation {
            code: FailureCode::ProviderFailed,
            message: format!(
                "The CLIProxyAPI gateway at {root} refused the credential (HTTP {status}). \
                 Check it in Settings → Providers."
            ),
        })
    }

    fn reported_model(&self) -> &str {
        self.fallbacks.last().unwrap_or(&self.model)
    }

    fn check_model(&self, event: &str, model: Option<&str>) -> Result<(), Violation> {
        let Some(model) = model else {
            return Ok(());
        };
        if model == self.model || self.fallbacks.iter().any(|f| f == model) {
            return Ok(());
        }
        tracing::warn!(event, model, requested = %self.model, "Claude reported an unannounced model");
        Err(Violation::profile(format!(
            "Claude answered with {model}, likely a fallback on Anthropic's side. else.bot \
             stopped the turn because this bot is set to {}. Send the message again, or \
             choose another model for this bot.",
            self.model
        )))
    }

    /// The CLI falls back to another model when the chosen one is busy,
    /// unavailable to the account, or refuses, and announces it first.
    fn on_fallback(
        &mut self,
        event: &Value,
        events: &mut Vec<Event<ResultInfo>>,
    ) -> Result<(), Violation> {
        let subtype = FIELDS.required(&event["subtype"], "model fallback")?;
        let model = FIELDS.required(&event["fallback_model"], "model fallback")?;
        tracing::warn!(
            event = subtype,
            trigger = event["trigger"].as_str(),
            from = event["original_model"].as_str(),
            to = model,
            requested = %self.model,
            "Claude switched models"
        );
        self.fallbacks.push(model.to_owned());
        events.push(Event::Rerouted {
            model: model.to_owned(),
            native_turn: self.message_uuid.clone(),
        });
        Ok(())
    }

    fn on_init(&mut self, event: &Value) -> Result<(), Violation> {
        self.init_seen = true;
        self.check_model(
            "init",
            Some(FIELDS.text(&event["model"], "model")?.unwrap_or("(none)")),
        )?;
        let mut tools = FIELDS
            .list(&event["tools"], "tool inventory")?
            .iter()
            .map(|tool| FIELDS.required(tool, "tool inventory").map(str::to_owned))
            .collect::<Result<Vec<_>, _>>()?;
        tools.sort();
        if tools != self.expected_tools {
            return Err(Violation::policy(format!(
                "Claude offered unexpected tools: {tools:?}"
            )));
        }
        let servers = stream_json::mcp_servers(FIELDS, event)?;
        let ok =
            stream_json::only_elsebot(&servers, !self.expected_tools.is_empty(), &["connected"]);
        if !ok {
            return Err(Violation::policy(format!(
                "Claude reported MCP servers {servers:?}"
            )));
        }
        Ok(())
    }

    fn on_user(
        &mut self,
        event: &Value,
        events: &mut Vec<Event<ResultInfo>>,
    ) -> Result<(), Violation> {
        let uuid = FIELDS.text(&event["uuid"], "user message")?;
        if event["isReplay"].as_bool() == Some(true) {
            if uuid == Some(self.message_uuid.as_str()) {
                events.push(Event::Accepted {
                    model: self.reported_model().to_owned(),
                    native_turn: self.message_uuid.clone(),
                });
            } else if let Some(id) = uuid.and_then(|uuid| uuid.parse().ok()) {
                if self.steers.remove(&id) {
                    events.push(Event::Steered(id));
                } else {
                    self.notices.remove(&id);
                }
            }
        }
        let prefix = format!("mcp__{SERVER_NAME}__");
        let blocks = match &event["message"]["content"] {
            Value::String(_) => &[],
            content => FIELDS.list_or_empty(content, "user message")?,
        };
        for block in blocks {
            if block["type"] != "tool_result" {
                continue;
            }
            let id = FIELDS.required(&block["tool_use_id"], "tool result")?;
            match self.calls.get(id) {
                Some(Call::Offered(name)) => {
                    events.push(Event::ToolFinished { id: id.to_owned() });
                    if name
                        .strip_prefix(&prefix)
                        .is_some_and(|t| crate::app::tools::parks(t, &block["content"]))
                    {
                        events.push(Event::Parked);
                    }
                }
                Some(Call::Unoffered(name)) if block["is_error"].as_bool() != Some(true) => {
                    return Err(Violation::policy(format!(
                        "Claude ran a tool outside else.bot's allowlist: {name}"
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn on_stream(
        &mut self,
        event: &Value,
        events: &mut Vec<Event<ResultInfo>>,
    ) -> Result<(), Violation> {
        self.activity = true;
        let inner = &event["event"];
        match FIELDS.required(&inner["type"], "stream event")? {
            "message_start" => {
                self.check_model(
                    "message_start",
                    FIELDS.text(&inner["message"]["model"], "model")?,
                )?;
            }
            "content_block_start" if inner["content_block"]["type"] == "text" => {
                self.separate = self.wrote_text;
            }
            "content_block_delta" if inner["delta"]["type"] == "text_delta" => {
                let delta = FIELDS.required(&inner["delta"]["text"], "text delta")?;
                if self.separate {
                    self.separate = false;
                    events.push(Event::EndMessage);
                }
                self.wrote_text = true;
                events.push(Event::Text(delta.to_owned()));
            }
            _ => {}
        }
        Ok(())
    }

    /// Claude Code asks before an offered tool writes a path it protects,
    /// such as `.git`, `.cargo` or a shell profile, even though the tool is
    /// pre-approved, and no hook or allow rule answers for it. else.bot
    /// allows a call to an offered tool: its own gates, the host shell hook
    /// and the task grant, already ran, as they do for Codex's full host
    /// access. Any other request stops the turn.
    fn on_permission_request(&self, event: &Value) -> Result<Event<ResultInfo>, Violation> {
        let request = &event["request"];
        let tool = request["tool_name"].as_str();
        let offered = matches!(
            (request["tool_use_id"].as_str().and_then(|id| self.calls.get(id)), tool),
            (Some(Call::Offered(name)), Some(tool)) if name == tool
        );
        if request["subtype"] != "can_use_tool" || !offered {
            let what = tool.or(request["subtype"].as_str()).unwrap_or("?");
            return Err(Violation::policy(format!(
                "Claude asked for permission: {what}"
            )));
        }
        let id = FIELDS.required(&event["request_id"], "permission request")?;
        Ok(Event::Answer(serde_json::json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": id,
                "response": { "behavior": "allow", "updatedInput": request["input"] },
            },
        })))
    }

    /// The CLI's progress heartbeat for a slow tool call is parented to that
    /// call. A sub-agent's events are parented to its `Agent` call, which is
    /// never offered.
    fn is_heartbeat(&self, event: &Value, parent: &str) -> Result<bool, Violation> {
        if event["type"] != "tool_progress" {
            return Ok(false);
        }
        let tool = FIELDS.required(&event["tool_name"], "tool progress")?;
        Ok(matches!(self.calls.get(parent), Some(Call::Offered(name)) if name == tool))
    }

    fn sub_agent(&self, call: Option<&str>) -> Violation {
        match call.and_then(|id| self.calls.get(id)) {
            Some(Call::Offered(name) | Call::Unoffered(name)) => {
                Violation::policy(format!("Claude ran a native sub-agent through {name}"))
            }
            None => Violation::policy("Claude ran a native sub-agent"),
        }
    }

    fn on_task(&self, subtype: &str, event: &Value) -> Result<(), Violation> {
        let task_type = event["task_type"].as_str();
        if task_type == Some("local_agent") {
            return Err(self.sub_agent(event["tool_use_id"].as_str()));
        }
        let detail = [task_type, event["description"].as_str()]
            .into_iter()
            .flatten()
            .map(|value| format!(", {value}"))
            .collect::<String>();
        Err(Violation::policy(format!(
            "Claude reported native agent activity ({subtype}{detail})"
        )))
    }

    /// The CLI reports a failed API call, such as an expired login, as an
    /// assistant message of its own with the model [`SYNTHETIC`]. The result
    /// event that follows carries the same error.
    fn on_assistant(
        &mut self,
        event: &Value,
        events: &mut Vec<Event<ResultInfo>>,
    ) -> Result<(), Violation> {
        self.activity = true;
        let model = FIELDS.text(&event["message"]["model"], "model")?;
        if model != Some(SYNTHETIC) {
            self.check_model("assistant", model)?;
        }
        for block in FIELDS.list_or_empty(&event["message"]["content"], "assistant message")? {
            if block["type"] != "tool_use" {
                continue;
            }
            let name = FIELDS.required(&block["name"], "tool call")?.to_owned();
            let id = FIELDS.required(&block["id"], "tool call")?;
            let call = if self.expected_tools.contains(&name) {
                Call::Offered(name)
            } else {
                Call::Unoffered(name)
            };
            let kind = match &call {
                Call::Offered(name) => Some(claude_step_kind(name)),
                Call::Unoffered(_) => None,
            };
            if self.calls.insert(id.to_owned(), call).is_none()
                && let Some(kind) = kind
            {
                events.push(Event::ToolStarted {
                    id: id.to_owned(),
                    kind,
                });
            }
        }
        Ok(())
    }
}

fn claude_step_kind(name: &str) -> StepKind {
    if let Some(tool) = name
        .strip_prefix("mcp__")
        .and_then(|rest| rest.strip_prefix(SERVER_NAME))
        .and_then(|rest| rest.strip_prefix("__"))
    {
        return step_kind_for_elsebot(tool);
    }
    match name {
        "Bash" => StepKind::Command,
        "Read" => StepKind::ReadFiles,
        "Write" | "Edit" | "NotebookEdit" => StepKind::EditFiles,
        "Glob" | "Grep" => StepKind::SearchFiles,
        _ => StepKind::Tool,
    }
}

fn result_info(event: &Value) -> ResultInfo {
    let success = event["subtype"] == "success" && event["is_error"].as_bool() != Some(true);
    let message = event["result"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            event["errors"].as_array().map(|errors| {
                errors
                    .iter()
                    .filter_map(|e| e.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            })
        })
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| {
            format!(
                "Claude ended the turn: {}",
                event["subtype"].as_str().unwrap_or("unknown")
            )
        });
    ResultInfo {
        success,
        message,
        num_turns: event["num_turns"].as_i64(),
        api_error: event["terminal_reason"] == "api_error",
    }
}

/// The 5-hour and weekly windows of a `rate_limit_event`. The CLI reports
/// each window's utilization as a fraction and its reset in Unix seconds.
fn limit_windows(event: &Value) -> Vec<LimitWindow> {
    let windows = &event["rate_limit_info"]["unifiedWindows"];
    [
        ("five_hour", LimitWindow::FIVE_HOURS),
        ("seven_day", LimitWindow::WEEK),
    ]
    .into_iter()
    .filter_map(|(key, minutes)| {
        let window = &windows[key];
        let used = window["utilization"].as_f64()?;
        Some(LimitWindow {
            minutes,
            used_basis_points: (used * 10_000.0).round() as i64,
            resets_at: chrono::DateTime::from_timestamp(window["resetsAt"].as_i64()?, 0)?,
        })
    })
    .collect()
}

impl Protocol for Tracker {
    type Message = Value;
    type Terminal = ResultInfo;
    const STEERS_MID_TURN: bool = true;

    fn on(&mut self, event: &Value) -> Result<Vec<Event<ResultInfo>>, Violation> {
        if let Some(parent) = stream_json::parent_tool_use(FIELDS, event)? {
            if self.is_heartbeat(event, parent)? {
                return Ok(vec![Event::ToolProgress {
                    id: parent.to_owned(),
                }]);
            }
            return Err(self.sub_agent(Some(parent)));
        }
        let mut events = Vec::new();
        match FIELDS.required(&event["type"], "event")? {
            "system" => match FIELDS
                .text(&event["subtype"], "system event")?
                .unwrap_or_default()
            {
                "init" => self.on_init(event)?,
                "compact_boundary" => events.push(Event::Compacted),
                "api_retry" => self.on_retry(event)?,
                "model_fallback" | "model_refusal_fallback" | "model_consent_fallback" => {
                    self.on_fallback(event, &mut events)?;
                }
                sub if stream_json::agent_activity(sub) => self.on_task(sub, event)?,
                _ => {}
            },
            "user" => self.on_user(event, &mut events)?,
            "stream_event" => self.on_stream(event, &mut events)?,
            "assistant" => self.on_assistant(event, &mut events)?,
            "control_request" => events.push(self.on_permission_request(event)?),
            "rate_limit_event" => {
                let windows = limit_windows(event);
                if !windows.is_empty() {
                    events.push(Event::Limits(windows));
                }
            }
            "result" => {
                events.extend(Usage::from_result(event).map(Event::Usage));
                events.push(Event::Finished(result_info(event)));
            }
            _ => {}
        }
        Ok(events)
    }

    /// A steered message is a user line of its own, with its images inline
    /// as in a first message. The CLI takes it at the next tool boundary, or
    /// as one more native turn after the current result, and echoes it
    /// either way.
    fn steer_input(&self, steer: &Steer) -> Option<Value> {
        Some(super::user_value(
            &steer.turn_id.to_string(),
            super::message_content(&crate::providers::prompt::steer_segments(steer)),
        ))
    }

    fn steer_sent(&mut self, steer: &Steer) {
        self.steers.insert(steer.turn_id);
    }

    /// A notice is a user line like a steered message, awaited the same way
    /// once written.
    fn notice_input(&self, text: &str) -> Option<Value> {
        Some(super::user_value(
            &uuid::Uuid::new_v4().to_string(),
            super::message_content(&[crate::providers::prompt::Segment::Text(text.to_owned())]),
        ))
    }

    fn notice_sent(&mut self, input: &Value) {
        if let Some(id) = input["uuid"].as_str().and_then(|id| id.parse().ok()) {
            self.notices.insert(id);
        }
    }

    /// Claude Code sends `tool_progress` every 30 s while a slow call runs,
    /// so 90 s allows two missed heartbeats before reporting silence.
    fn tool_quiet_after(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(90))
    }

    /// A result before a written steer's echo means the CLI will answer it
    /// in one more native turn.
    fn continues(&self, info: &ResultInfo) -> bool {
        info.success && !(self.steers.is_empty() && self.notices.is_empty())
    }

    fn outcome(
        &self,
        info: ResultInfo,
        stopping: Option<StopCause>,
        accepted: bool,
    ) -> TurnOutcome {
        if !accepted {
            let refused =
                !info.success && stopping.is_none() && !self.activity && info.num_turns == Some(0);
            return if refused {
                TurnOutcome::failed(FailureCode::ProviderRefused, info.message)
            } else {
                TurnOutcome::Uncertain {
                    message: "Claude ended without acknowledging the message.".into(),
                }
            };
        }
        if !self.init_seen {
            return TurnOutcome::failed(
                FailureCode::PolicyViolation,
                "Claude did not report its tool set and model.",
            );
        }
        if info.success {
            TurnOutcome::Completed
        } else if stopping.is_some() && !info.api_error {
            TurnOutcome::Interrupted
        } else {
            TurnOutcome::failed(FailureCode::ProviderFailed, info.message)
        }
    }
}

/// Byte cap for the CLI's output before it answers `initialize`; the answer
/// itself lists every skill and command, so it is large.
pub const MODELS_LIMIT: usize = 4 * 1024 * 1024;

/// The `initialize` control request, whose answer lists the CLI's models.
pub fn initialize_request(id: &str) -> String {
    serde_json::json!({
        "type": "control_request",
        "request_id": id,
        "request": { "subtype": "initialize" },
    })
    .to_string()
}

/// The models in the answer to `initialize` request `id`, by the exact ID
/// each resolves to: `fable` and `default` are aliases that move. A model
/// without effort levels lists none, so the adapter, which always sends
/// one, cannot run it. `None` for any other line.
pub fn listed_models(
    line: &str,
    id: &str,
) -> Option<Result<Vec<crate::providers::models::Listed>, String>> {
    let message: Value = serde_json::from_str(line).ok()?;
    if message["type"] != "control_response" || message["response"]["request_id"] != id {
        return None;
    }
    let response = &message["response"];
    if response["subtype"] != "success" {
        let error = response["error"].as_str().unwrap_or("initialize failed");
        return Some(Err(error.to_owned()));
    }
    let Some(models) = response["response"]["models"].as_array() else {
        return Some(Err("its answer lists no models".into()));
    };
    let strings = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let listed = models
        .iter()
        .filter_map(|model| {
            let id = model["resolvedModel"]
                .as_str()
                .or(model["value"].as_str())?;
            let efforts = if model["supportsEffort"] == true {
                strings(&model["supportedEffortLevels"])
            } else {
                Vec::new()
            };
            Some(crate::providers::models::Listed {
                id: id.to_owned(),
                efforts: Some(efforts),
                tiers: None,
            })
        })
        .collect();
    Some(Ok(listed))
}
