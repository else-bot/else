//! Antigravity's `stream-json` events, validated against the turn's
//! policy: one `init`, then `step_update`s for the conversation, then one
//! `result`. Known events must be well formed; unknown events and step
//! types are progress notes and are ignored.

use std::collections::{HashMap, HashSet};

use else_wire::turns::StepKind;
use serde_json::{Value, json};

use super::antigravity_home::{self, AGENT, ALWAYS_STEPS, HOST_STEPS};
use crate::app::providers::{FailureCode, TurnOutcome, Usage};
use crate::app::tools::{SERVER_NAME, TOOL_NAMES};
use crate::live_steps::step_kind_for_elsebot;
use crate::providers::cli::attempt::{Event, Protocol, StopCause, Violation};
use crate::providers::cli::json::Fields;
use crate::providers::cli::turn::ToolSet;

const FIELDS: Fields = Fields("Antigravity");

/// Antigravity's terminal `result`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    pub status: String,
    pub error: String,
    pub finished_reason: Option<String>,
}

impl Terminal {
    fn interrupted(&self) -> bool {
        matches!(self.status.as_str(), "INTERRUPTED" | "CANCELED")
            || matches!(
                self.finished_reason.as_deref(),
                Some("interrupted" | "canceled" | "cancelled")
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Start {
    Pending,
    /// The conversation the CLI reported.
    Opened(String),
    /// The CLI ended before opening a conversation, as it does without a
    /// sign-in or for a model it does not know.
    Unopened,
}

pub struct Tracker {
    model: String,
    /// The conversation a resumed session must continue.
    resume: Option<String>,
    tools: ToolSet,
    start: Start,
    /// else.bot tools by the step that called them; a step reports its
    /// call again with its result.
    calls: HashMap<i64, String>,
    /// Every tool step seen, so each call counts once.
    tool_steps: HashSet<i64>,
    /// Whether the current reply has streamed text since it began.
    texted: bool,
}

impl Tracker {
    pub fn new(model: &str, resume: Option<&str>, tools: ToolSet) -> Self {
        Self {
            model: model.into(),
            resume: resume.map(str::to_owned),
            tools,
            start: Start::Pending,
            calls: HashMap::new(),
            tool_steps: HashSet::new(),
            texted: false,
        }
    }

    /// The conversation the CLI opened, once it has.
    pub fn conversation(&self) -> Option<&str> {
        match &self.start {
            Start::Opened(id) => Some(id),
            Start::Pending | Start::Unopened => None,
        }
    }

    fn on_init(&mut self, event: &Value) -> Result<(), Violation> {
        if self.start != Start::Pending {
            return Err(Violation::policy(
                "Antigravity started a second conversation",
            ));
        }
        let id = FIELDS.required(&event["conversation_id"], "init")?;
        if uuid::Uuid::parse_str(id).is_err() {
            return Err(FIELDS.malformed("conversation ID"));
        }
        if self.resume.as_deref().is_some_and(|resume| resume != id) {
            return Err(Violation::policy(
                "Antigravity opened a different conversation than the one resumed",
            ));
        }
        let init = &event["init"];
        match FIELDS.text(&init["model"], "model")? {
            Some(model) if model == self.model => {}
            Some(model) => {
                return Err(Violation::profile(format!(
                    "Antigravity used {model} instead of {}.",
                    self.model
                )));
            }
            None => return Err(Violation::profile("Antigravity did not report its model.")),
        }
        if FIELDS.text(&init["agent"], "agent")? != Some(AGENT) {
            return Err(Violation::policy(
                "Antigravity did not run as else.bot's agent",
            ));
        }
        if FIELDS.text(&init["permission_mode"], "permission mode")? != Some("request-review") {
            return Err(Violation::policy(
                "Antigravity approves tools without else.bot's permission rules",
            ));
        }
        self.start = Start::Opened(id.to_owned());
        Ok(())
    }

    /// The else.bot tool a step calls, `None` for an allowed built-in, or
    /// the violation of calling anything else.
    fn tool(&self, name: &str, parameters: &Value) -> Result<Option<String>, Violation> {
        let elsebot = |tool: &str| {
            (self.tools.elsebot() && TOOL_NAMES.contains(&tool)).then(|| tool.to_owned())
        };
        if let Some(tool) = name.strip_prefix(&antigravity_home::mcp_prefix()) {
            return elsebot(tool).map(Some).ok_or_else(|| {
                Violation::policy(format!(
                    "Antigravity called an unknown else.bot tool: {tool}"
                ))
            });
        }
        if name == "call_mcp_tool" {
            let server = FIELDS.text(&parameters["ServerName"], "MCP call")?;
            let tool = FIELDS.text(&parameters["ToolName"], "MCP call")?;
            return match (server, tool.and_then(elsebot)) {
                (Some(SERVER_NAME), Some(tool)) => Ok(Some(tool)),
                _ => Err(Violation::policy(format!(
                    "Antigravity called an MCP tool outside else.bot: {}/{}",
                    server.unwrap_or_default(),
                    tool.unwrap_or_default()
                ))),
            };
        }
        let host = self.tools.host() && HOST_STEPS.contains(&name);
        if host || ALWAYS_STEPS.contains(&name) {
            return Ok(None);
        }
        Err(Violation::policy(format!(
            "Antigravity called a tool else.bot does not allow: {name}"
        )))
    }

    fn on_step(&mut self, step: &Value) -> Result<Vec<Event<Terminal>>, Violation> {
        let Start::Opened(conversation) = &self.start else {
            return Err(Violation::policy(
                "Antigravity produced output before opening its conversation",
            ));
        };
        if FIELDS.required(&step["conversation_id"], "step")? != conversation {
            return Err(Violation::policy(
                "Antigravity reported steps of another conversation",
            ));
        }
        if !step["subagent_info"].is_null() {
            return Err(Violation::policy("Antigravity ran a native subagent"));
        }
        let state = FIELDS.required(&step["state"], "step")?;
        let settled = matches!(state, "DONE" | "ERROR");
        let mut events = Vec::new();
        match FIELDS.required(&step["step_type"], "step")? {
            "user_input" if settled => events.push(Event::Accepted {
                model: self.model.clone(),
                native_turn: conversation.clone(),
            }),
            "agent_response" => {
                if let Some(delta) = FIELDS.text(&step["text_delta"], "text delta")?
                    && !delta.is_empty()
                {
                    self.texted = true;
                    events.push(Event::Text(delta.to_owned()));
                }
                if settled && std::mem::take(&mut self.texted) {
                    events.push(Event::EndMessage);
                }
            }
            "tool" => events.extend(self.on_tool(step, state)?),
            _ => {}
        }
        if settled {
            events.extend(usage(&step["usage"]).map(Event::Usage));
        }
        Ok(events)
    }

    fn on_tool(&mut self, step: &Value, state: &str) -> Result<Vec<Event<Terminal>>, Violation> {
        let index = step["step_index"]
            .as_i64()
            .ok_or_else(|| FIELDS.malformed("tool step"))?;
        let name = FIELDS.required(&step["tool_name"], "tool step")?;
        let info = &step["tool_info"];
        let tool = self.tool(name, &info["parameters"])?;
        let settled = matches!(state, "DONE" | "ERROR");
        let first = self.tool_steps.insert(index);
        let kind = antigravity_step_kind(name, tool.as_deref());
        let mut events = Vec::new();
        match (first, settled) {
            (true, false) => events.push(Event::ToolStarted {
                id: index.to_string(),
                kind,
            }),
            (true, true) => events.push(Event::ToolCalled),
            (false, false) => events.push(Event::ToolProgress {
                id: index.to_string(),
            }),
            (false, true) => events.push(Event::ToolFinished {
                id: index.to_string(),
            }),
        }
        if let Some(tool) = tool {
            self.calls.insert(index, tool);
        }
        let parked = match (state, self.calls.get(&index)) {
            ("DONE", Some(tool)) => {
                let output = FIELDS.text(&info["output"], "tool output")?;
                crate::app::tools::parks(tool, &json!({ "content": output }))
            }
            _ => false,
        };
        if parked {
            events.push(Event::Parked);
        }
        Ok(events)
    }
}

fn antigravity_step_kind(name: &str, elsebot: Option<&str>) -> StepKind {
    if let Some(tool) = elsebot {
        return step_kind_for_elsebot(tool);
    }
    match name {
        "run_command" | "manage_task" => StepKind::Command,
        "read_file" | "view_file" => StepKind::ReadFiles,
        "write_file" | "edit_file" => StepKind::EditFiles,
        _ => StepKind::Tool,
    }
}

/// A step's token usage. Antigravity's `input_tokens` leaves out cache
/// reads; its `output_tokens` already counts thinking.
fn usage(value: &Value) -> Option<Usage> {
    let usage = value.as_object()?;
    let count = |key: &str| usage.get(key).and_then(Value::as_i64).unwrap_or(0).max(0);
    let cached_input = count("cache_read_tokens");
    Some(Usage {
        input: count("input_tokens") + cached_input,
        cached_input,
        cache_write: 0,
        output: count("output_tokens"),
    })
}

fn terminal(event: &Value) -> Result<Terminal, Violation> {
    let result = &event["result"];
    Ok(Terminal {
        status: FIELDS.required(&result["status"], "result")?.to_owned(),
        error: FIELDS
            .text(&result["error"], "result")?
            .unwrap_or_default()
            .to_owned(),
        finished_reason: FIELDS
            .text(&result["finished_reason"], "result")?
            .map(str::to_owned),
    })
}

impl Protocol for Tracker {
    type Message = Value;
    type Terminal = Terminal;

    fn on(&mut self, event: &Value) -> Result<Vec<Event<Terminal>>, Violation> {
        match FIELDS.required(&event["event"], "event")? {
            "init" => self.on_init(event).map(|()| Vec::new()),
            "step_update" => self.on_step(&event["step_update"]),
            "result" => {
                let terminal = terminal(event)?;
                match &self.start {
                    Start::Pending => self.start = Start::Unopened,
                    Start::Opened(id) => {
                        if FIELDS
                            .text(&event["result"]["conversation_id"], "result")?
                            .is_some_and(|reported| reported != id)
                        {
                            return Err(Violation::policy(
                                "Antigravity ended another conversation",
                            ));
                        }
                    }
                    Start::Unopened => {}
                }
                Ok(vec![Event::Finished(terminal)])
            }
            "control_request" => Err(Violation::policy(
                "Antigravity requested interactive permission",
            )),
            _ => Ok(Vec::new()),
        }
    }

    fn outcome(
        &self,
        terminal: Terminal,
        stopping: Option<StopCause>,
        accepted: bool,
    ) -> TurnOutcome {
        let error = &terminal.error;
        // A stop the CLI confirmed ends the turn wherever it was, even
        // before the conversation opened or the prompt was acknowledged.
        if stopping.is_some() && terminal.interrupted() {
            return TurnOutcome::Interrupted;
        }
        if !matches!(self.start, Start::Opened(_)) {
            return TurnOutcome::failed(
                FailureCode::ProviderFailed,
                format!("Antigravity stopped before opening a conversation: {error}"),
            );
        }
        if !accepted {
            return TurnOutcome::Uncertain {
                message: format!("Antigravity ended without acknowledging the prompt: {error}"),
            };
        }
        if terminal.status == "SUCCESS" {
            return TurnOutcome::Completed;
        }
        if terminal.interrupted() {
            return TurnOutcome::failed(
                FailureCode::ProviderFailed,
                format!("Antigravity was interrupted: {error}"),
            );
        }
        if terminal.status == "WAITING" {
            return TurnOutcome::failed(
                FailureCode::ProviderRefused,
                "Antigravity stopped to wait for input a bot turn cannot give.",
            );
        }
        TurnOutcome::failed(
            FailureCode::ProviderFailed,
            format!("Antigravity ended with {}: {error}", terminal.status),
        )
    }

    /// Only a completed turn is known to have settled; a conversation that
    /// ended any other way is rebuilt from else.bot's history.
    fn resumable(&self, outcome: &TurnOutcome) -> bool {
        *outcome == TurnOutcome::Completed
    }
}
