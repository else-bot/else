//! One attempt of a CLI that streams JSON events on stdout for one turn
//! and exits (Claude Code's and Grok's print modes).

use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::{ChildStdin, ChildStdout};

use super::attempt::{self, Channel, Ended, Protocol, SendError};
use super::lines::JsonLines;
use super::process::{Finish, Scope, Secrets, Stderr};
use super::session::PreparedTurn;
use crate::app::providers::{Stop, TurnOutcome, TurnSink};
use crate::providers::host::{Host, LaunchSpec};

const PIPE_TIMEOUT: Duration = Duration::from_secs(30);

/// How the CLI is asked to stop its turn.
pub enum Interrupt {
    /// A control message on its input.
    Line(String),
    /// SIGINT to its process group.
    Signal,
}

/// How writing a prompt that the CLI reads to the end of its input ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    /// All of it went into the pipe.
    Written,
    /// The CLI closed its input first, for example because it exited
    /// signed out. Only its exit says what happened.
    Refused,
}

/// How a CLI exited: its exit code, or the signal that ended it, and the
/// tail of its stderr. Neither is known when it did not exit in time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stderr: String,
}

pub struct StreamAttempt {
    scope: Scope,
    stdin: Option<ChildStdin>,
    events: JsonLines<ChildStdout>,
    stderr: Stderr,
    interrupt: Interrupt,
    label: &'static str,
    project: std::path::PathBuf,
}

impl StreamAttempt {
    /// Start the CLI. With [`Interrupt::Line`] its stdin stays open for
    /// the turn's input and control messages.
    pub fn spawn(
        host: &Host,
        spec: &LaunchSpec,
        interrupt: Interrupt,
        label: &'static str,
    ) -> std::io::Result<Self> {
        let stdin = match interrupt {
            Interrupt::Line(_) => Stdio::piped(),
            Interrupt::Signal => Stdio::null(),
        };
        Self::start(host, spec, stdin, interrupt, label)
    }

    /// Start a CLI that reads its prompt from stdin to the end, which
    /// [`Self::end_input`] marks, and is stopped by SIGINT.
    pub fn spawn_for_prompt(
        host: &Host,
        spec: &LaunchSpec,
        label: &'static str,
    ) -> std::io::Result<Self> {
        Self::start(host, spec, Stdio::piped(), Interrupt::Signal, label)
    }

    /// Close the CLI's input.
    pub fn end_input(&mut self) {
        self.stdin = None;
    }

    fn start(
        host: &Host,
        spec: &LaunchSpec,
        stdin: Stdio,
        interrupt: Interrupt,
        label: &'static str,
    ) -> std::io::Result<Self> {
        let mut scope = Scope::spawn(host, spec, stdin, Stdio::piped())?;
        let child = scope.child();
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| std::io::Error::other("no stderr"))?;
        Ok(Self {
            scope,
            stdin,
            events: JsonLines::new(stdout, label).hiding(Secrets::of(&spec.env)),
            stderr: Stderr::collect(stderr, &spec.env),
            interrupt,
            label,
            project: spec.dirs.project.clone(),
        })
    }

    /// Write one line to the CLI's input.
    pub async fn write(&mut self, line: &str) -> std::io::Result<()> {
        let pipe = self
            .stdin
            .as_mut()
            .ok_or_else(|| std::io::Error::other("no stdin"))?;
        tokio::time::timeout(PIPE_TIMEOUT, async {
            pipe.write_all(line.as_bytes()).await?;
            pipe.flush().await
        })
        .await
        .unwrap_or_else(|_| Err(std::io::Error::other("the CLI stopped reading its input")))
    }

    /// Run the turn to its end with `protocol`.
    pub async fn drive<P: Protocol<Message = Value>>(
        &mut self,
        protocol: &mut P,
        turn: &mut PreparedTurn<'_>,
        sink: &dyn TurnSink,
        stop: &Stop,
    ) -> Ended {
        let label = self.label;
        attempt::drive(self, protocol, turn, sink, stop, label).await
    }

    /// How the CLI exited after its output ended, for a CLI that reports
    /// errors and interruptions only by exiting.
    pub async fn exited(&mut self) -> Exit {
        use std::os::unix::process::ExitStatusExt;
        let status = tokio::time::timeout(PIPE_TIMEOUT, self.scope.child().wait())
            .await
            .ok()
            .and_then(Result::ok);
        Exit {
            code: status.and_then(|s| s.code()),
            signal: status.and_then(|s| s.signal()),
            stderr: self.stderr.tail().await,
        }
    }

    pub async fn conclude(self, ended: Ended, sink: &dyn TurnSink) -> TurnOutcome {
        // A CLI that ended its turn exits at the end of its input. Any other
        // is killed with its input still open, so it never reads a cut-off
        // write as the whole of it.
        let stdin = match ended {
            Ended::Terminal { .. } => None,
            _ => self.stdin,
        };
        let outcome =
            attempt::conclude(ended, self.scope, Some(self.stderr), sink, self.label).await;
        drop(stdin);
        outcome
    }

    /// End an attempt that reported nothing to a sink: kill and sweep it.
    pub async fn close(self) -> Result<(), String> {
        drop(self.stdin);
        self.scope.finish(Finish::Kill).await
    }
}

#[async_trait]
impl Channel for StreamAttempt {
    type Message = Value;

    async fn next(&mut self) -> Result<Option<Value>, String> {
        self.events.next().await.map_err(|e| e.to_string())
    }

    async fn interrupt(&mut self) {
        match &self.interrupt {
            Interrupt::Line(line) => {
                let line = line.clone();
                let _ = self.write(&line).await;
            }
            Interrupt::Signal => self.scope.interrupt(),
        }
    }

    /// A pipe write that fails may have been read in part: never a refusal.
    async fn send(&mut self, input: &Value) -> Result<(), SendError> {
        let mut line = input.to_string();
        line.push('\n');
        self.write(&line)
            .await
            .map_err(|err| SendError::Unknown(err.to_string()))
    }

    fn project(&self) -> Option<&std::path::Path> {
        Some(&self.project)
    }
}
