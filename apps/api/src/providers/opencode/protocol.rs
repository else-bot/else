//! `opencode run --format json`'s events, validated against the turn's
//! policy. Every event names its session; text and tool calls arrive
//! whole, once each settles; each model step ends with `step_finish` and
//! its tokens. The run writes no result: it ends with an `error` event and
//! exit 1, or with exit 0, and a signal stops it without another event, so
//! the attempt's [`Message::Exit`] is the terminal. Unknown events are
//! progress notes and are ignored.

use serde_json::{Value, json};

use super::opencode_home::{self, Account, HOST_TOOLS};
use crate::app::providers::{FailureCode, TurnOutcome, Usage};
use crate::app::tools::TOOL_NAMES;
use crate::providers::cli::attempt::{Event, Protocol, StopCause, Violation};
use crate::providers::cli::json::Fields;
use crate::providers::cli::turn::ToolSet;

const FIELDS: Fields = Fields("OpenCode");

/// What the attempt reads: one event, or how the CLI exited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Event(Value),
    /// The CLI's exit code, or the signal that ended it, and the tail of
    /// its stderr. Neither is known when it did not exit in time.
    Exit {
        code: Option<i32>,
        signal: Option<i32>,
        stderr: String,
    },
}

/// How the CLI exited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stderr: String,
}

impl Terminal {
    /// Whether it ended on the SIGINT the attempt sends.
    fn stopped(&self) -> bool {
        self.signal == Some(2) || self.code == Some(130)
    }
}

/// The error event a run ends with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Failure {
    kind: String,
    message: String,
}

pub struct Tracker {
    model: String,
    session: String,
    tools: ToolSet,
    account: Account,
    opened: bool,
    /// Whether the current step has streamed text.
    texted: bool,
    failure: Option<Failure>,
}

impl Tracker {
    pub fn new(model: &str, session: &str, tools: ToolSet, account: Account) -> Self {
        Self {
            model: model.into(),
            session: session.into(),
            tools,
            account,
            opened: false,
            texted: false,
            failure: None,
        }
    }

    /// Whether OpenCode ran the turn in its session.
    pub fn opened(&self) -> bool {
        self.opened
    }

    /// The else.bot tool a call names, `None` for an allowed built-in, or
    /// the violation of calling anything else.
    fn tool(&self, name: &str) -> Result<Option<String>, Violation> {
        if let Some(tool) = name.strip_prefix(&opencode_home::mcp_prefix()) {
            return if self.tools.elsebot() && TOOL_NAMES.contains(&tool) {
                Ok(Some(tool.to_owned()))
            } else {
                Err(Violation::policy(format!(
                    "OpenCode called an unknown else.bot tool: {tool}"
                )))
            };
        }
        if self.tools.host() && HOST_TOOLS.contains(&name) {
            return Ok(None);
        }
        Err(Violation::policy(format!(
            "OpenCode called a tool else.bot does not allow: {name}"
        )))
    }

    fn on_tool(&self, part: &Value) -> Result<Option<Event<Terminal>>, Violation> {
        let name = FIELDS.required(&part["tool"], "tool call")?;
        let state = &part["state"];
        // A call to a tool the turn was not offered never ran; OpenCode
        // tells the model so, and it may recover.
        if FIELDS
            .text(&state["error"], "tool error")?
            .is_some_and(|error| error.starts_with("No tool named "))
            && state["status"] == "error"
        {
            return Ok(None);
        }
        let tool = self.tool(name)?;
        let parked = match (FIELDS.required(&state["status"], "tool call")?, tool) {
            ("completed", Some(tool)) => {
                let output = FIELDS.text(&state["output"], "tool output")?;
                crate::app::tools::parks(&tool, &json!({ "content": output }))
            }
            _ => false,
        };
        Ok(parked.then_some(Event::Parked))
    }

    fn on_event(&mut self, event: &Value) -> Result<Vec<Event<Terminal>>, Violation> {
        let kind = FIELDS.required(&event["type"], "event")?;
        let session = FIELDS.text(&event["sessionID"], "session ID")?;
        if kind == "error" {
            // A run refused before it opened a session names none.
            if session.is_some_and(|s| !s.is_empty() && s != self.session) {
                return Err(Violation::policy("OpenCode failed another session"));
            }
            let error = &event["error"];
            self.failure = Some(Failure {
                kind: FIELDS
                    .text(&error["type"], "error")?
                    .unwrap_or("unknown")
                    .to_owned(),
                message: FIELDS
                    .text(&error["message"], "error")?
                    .unwrap_or_default()
                    .to_owned(),
            });
            return Ok(Vec::new());
        }
        if session != Some(self.session.as_str()) {
            return Err(Violation::policy(
                "OpenCode reported a session other than the bot's",
            ));
        }
        let mut events = Vec::new();
        if !self.opened {
            self.opened = true;
            events.push(Event::Accepted {
                model: self.model.clone(),
                native_turn: self.session.clone(),
            });
        }
        let part = &event["part"];
        match kind {
            "text" => {
                if let Some(text) = FIELDS.text(&part["text"], "text")?
                    && !text.is_empty()
                {
                    self.texted = true;
                    events.push(Event::Text(text.to_owned()));
                }
            }
            "tool_use" => events.extend(self.on_tool(part)?),
            "step_finish" => {
                events.extend(usage(&part["tokens"]).map(Event::Usage));
                if std::mem::take(&mut self.texted) {
                    events.push(Event::EndMessage);
                }
            }
            _ => {}
        }
        Ok(events)
    }

    fn failed(&self, failure: &Failure) -> TurnOutcome {
        let Failure { kind, message } = failure;
        let unrouted =
            kind == "provider.no-route" || message.starts_with("Invalid model reference");
        if unrouted && message.starts_with("Variant unavailable") {
            return TurnOutcome::failed(
                FailureCode::InvalidProfile,
                format!(
                    "OpenCode has no such reasoning effort for {}: {message}",
                    self.model
                ),
            );
        }
        if (unrouted || kind == "provider.auth")
            && let Some(missing) = self.account.missing()
        {
            return TurnOutcome::failed(FailureCode::ProviderUnavailable, missing);
        }
        if unrouted {
            return TurnOutcome::failed(
                FailureCode::InvalidProfile,
                format!(
                    "OpenCode cannot run {}: {message} Pick a model from `opencode models`.",
                    self.model
                ),
            );
        }
        let code = match kind.as_str() {
            "provider.free-limit"
            | "provider.go-limit"
            | "provider.rate-limit"
            | "provider.quota"
            | "provider.budget-limit"
            | "provider.content-filter" => FailureCode::ProviderRefused,
            "provider.auth" => FailureCode::ProviderUnavailable,
            _ => FailureCode::ProviderFailed,
        };
        TurnOutcome::failed(code, format!("OpenCode failed ({kind}): {message}"))
    }
}

/// A step's tokens. OpenCode's `input` leaves out cache reads and writes,
/// and its `output` leaves out reasoning.
fn usage(tokens: &Value) -> Option<Usage> {
    tokens.as_object()?;
    let count = |value: &Value| value.as_i64().unwrap_or(0).max(0);
    let cached_input = count(&tokens["cache"]["read"]);
    let cache_write = count(&tokens["cache"]["write"]);
    Some(Usage {
        input: count(&tokens["input"]) + cached_input + cache_write,
        cached_input,
        cache_write,
        output: count(&tokens["output"]) + count(&tokens["reasoning"]),
    })
}

impl Protocol for Tracker {
    type Message = Message;
    type Terminal = Terminal;

    fn on(&mut self, message: &Message) -> Result<Vec<Event<Terminal>>, Violation> {
        match message {
            Message::Event(event) => self.on_event(event),
            Message::Exit {
                code,
                signal,
                stderr,
            } => Ok(vec![Event::Finished(Terminal {
                code: *code,
                signal: *signal,
                stderr: stderr.clone(),
            })]),
        }
    }

    fn outcome(
        &self,
        terminal: Terminal,
        stopping: Option<StopCause>,
        accepted: bool,
    ) -> TurnOutcome {
        // A stop the CLI confirmed by exiting on its signal ends the turn
        // wherever it was.
        if stopping.is_some() && terminal.stopped() {
            return TurnOutcome::Interrupted;
        }
        if let Some(failure) = &self.failure {
            return self.failed(failure);
        }
        // The last line says why; the rest is the CLI's log.
        let why = terminal.stderr.trim().lines().last().unwrap_or_default();
        match (terminal.code, terminal.signal) {
            (Some(0), _) if accepted => TurnOutcome::Completed,
            (Some(0), _) => TurnOutcome::failed(
                FailureCode::ProviderFailed,
                format!("OpenCode exited without running the turn. {why}"),
            ),
            _ if !accepted => TurnOutcome::failed(
                FailureCode::ProviderFailed,
                format!("OpenCode stopped before running the turn. {why}"),
            ),
            (None, None) => TurnOutcome::Uncertain {
                message: "OpenCode closed its output mid-turn but did not exit.".into(),
            },
            (Some(code), _) => TurnOutcome::failed(
                FailureCode::ProviderFailed,
                format!("OpenCode exited with code {code} mid-turn. {why}"),
            ),
            (None, Some(signal)) => TurnOutcome::failed(
                FailureCode::ProviderFailed,
                format!("OpenCode was killed by signal {signal} mid-turn. {why}"),
            ),
        }
    }

    /// OpenCode stores an interrupted turn whole, with the cut tool call
    /// as an error, so it resumes like a completed one.
    fn resumable(&self, outcome: &TurnOutcome) -> bool {
        matches!(outcome, TurnOutcome::Completed | TurnOutcome::Interrupted)
    }
}
