//! The host OpenCode adapter, over `opencode run --format json`.
//!
//! One CLI process runs per turn with its own private server
//! (`--standalone`), as the `elsebot` agent in the bot's own `HOME`
//! ([`opencode_home`]) and a private workspace, with the packet on stdin.
//! The agent's permission rules are the whole tool policy: the host's
//! shell and file tools when the owner started the work, none otherwise,
//! and else.bot's MCP tools. A host shell command passes else.bot's gate
//! first. else.bot names each session, so a turn resumes it with
//! `--session`. Interruption is SIGINT, which OpenCode answers by exiting.

mod protocol;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use async_trait::async_trait;

use super::cli::attempt::{self, Channel, Ended};
use super::cli::session::PreparedTurn;
use super::cli::stream::{Prompt, StreamAttempt};
use super::cli::turn::{self, Adapter, Cli, Delivery, Launch, Ready, Start, Stream, ToolSet};
use super::definitions::Definition;
use super::host::{BotDirs, Context, Host, Run};
use super::models::Listed;
use super::opencode_home::{self, Account, HostTools, Login};
use super::prompt;
use crate::app::providers::{Stop, TurnSink};
use protocol::{Message, Tracker};

pub const ID: &str = "opencode";
const PROMPT_VERSION: &str = "else-opencode-v1";

pub static DEFINITION: Definition = Definition {
    id: ID,
    label: "OpenCode",
    fallback: &["opencode-go/glm-5.4", "opencode/big-pickle"],
    efforts: &[
        "default", "none", "minimal", "low", "medium", "high", "xhigh", "max",
    ],
    tiers: &["default"],
    pinned: opencode_home::pinned,
    model_note: " OpenCode model IDs name their provider, such as opencode-go/glm-5.4.",
    effort_note: " Choose default for the model's own effort; a model takes only the variants \
                  OpenCode lists for it.",
    tier_note: "",
    proxy: None,
    build,
};

fn build<'w>(wiring: &'w super::Wiring<'_>) -> futures_util::future::BoxFuture<'w, super::Built> {
    let (host, bin) = (wiring.host.clone(), wiring.config.opencode_bin.clone());
    let probe: turn::Probe<Login> = Box::new(move |_| {
        let (host, bin) = (host.clone(), bin.clone());
        Box::pin(async move {
            let program =
                super::executable_as(&host, bin.as_deref(), "opencode", "ELSE_OPENCODE_BIN").await;
            ready(Some(host), program, Login::host()).await
        })
    });
    Box::pin(async move {
        let opencode = OpenCode::probed(OpenCodeCli, probe)
            .await
            .with_tools(wiring.tool_url.clone());
        super::Built {
            provider: std::sync::Arc::new(opencode),
            summarizer: None,
        }
    })
}

pub struct OpenCodeCli;

pub type OpenCode = Cli<OpenCodeCli>;

impl OpenCode {
    pub async fn detect(host: Option<Host>, program: Option<PathBuf>, login: Login) -> Self {
        Self::probed(
            OpenCodeCli,
            Box::new(move |_| {
                let (host, program, login) = (host.clone(), program.clone(), login.clone());
                Box::pin(ready(host, Ok(program.map(Into::into)), login))
            }),
        )
        .await
    }
}

/// A CLI that runs, is new enough, and lists the models it can run.
async fn ready(
    host: Option<Host>,
    program: Result<Option<super::Program>, String>,
    login: Login,
) -> Result<Ready<Login>, String> {
    let host = host.ok_or("OpenCode is not configured on this host.")?;
    let program = program?.ok_or(
        "OpenCode (`opencode`) was not found on PATH. Install it from opencode.ai, or set \
         ELSE_OPENCODE_BIN.",
    )?;
    let version = turn::version(&host, &program, &[], OpenCodeCli::PRODUCT).await?;
    if !opencode_home::supported(&version) {
        return Err(format!(
            "OpenCode {} is older than {}. Run `opencode upgrade` on this server.",
            opencode_home::release(&version),
            opencode_home::MIN_VERSION
        ));
    }
    let ready = Ready {
        host,
        program,
        version,
        login,
    };
    let account = account(&ready).await;
    listing(&ready, &account).await?;
    Ok(ready)
}

/// The OpenCode account a launch runs with: else-api's key, or the host's
/// current sign-in, which `opencode auth export` reads from the owner's
/// own OpenCode store without changing it.
async fn account(ready: &Ready<Login>) -> Account {
    match &ready.login {
        Login::ApiKey(key) => Account::Key(key.clone()),
        Login::Host => {
            let program = match ready.program.current().await {
                Ok(program) => program,
                Err(_) => return Account::None,
            };
            let run = Run {
                timeout: super::models::ASK_TIMEOUT,
                limit: 1 << 20,
                ..Run::new(&program, &["auth", "export", "opencode", "--standalone"])
            };
            match ready.host.run(&run).await {
                Ok(printed) => {
                    let printed = zeroize::Zeroizing::new(printed);
                    opencode_home::exported_account(&printed, chrono::Utc::now())
                }
                Err(err) => {
                    tracing::warn!(%err, "could not read the host's OpenCode sign-in");
                    Account::None
                }
            }
        }
    }
}

/// The models `account` runs, or why the CLI cannot list them.
async fn listing(ready: &Ready<Login>, account: &Account) -> Result<Vec<Listed>, String> {
    let home = ready.host.gateway_run(ID).map_err(|e| e.to_string())?;
    opencode_home::prepare_scratch(home.path()).map_err(|e| e.to_string())?;
    let run = Run {
        timeout: super::models::ASK_TIMEOUT,
        env: opencode_home::env(home.path(), account),
        context: Context::Isolated(home.path().join("workspace")),
        ..Run::new(&ready.program.current().await?, &["models", "--standalone"])
    };
    let printed = ready
        .host
        .run(&run)
        .await
        .map_err(|why| format!("`opencode models` failed: {why}"))?;
    let listed = opencode_home::listed_models(&String::from_utf8_lossy(&printed));
    if listed.is_empty() {
        return Err("`opencode models` listed no model.".into());
    }
    Ok(listed)
}

#[async_trait]
impl Adapter for OpenCodeCli {
    type Login = Login;

    const DEFINITION: &'static Definition = &DEFINITION;
    const PRODUCT: &'static str = "OpenCode";
    const PROMPT_VERSION: &'static str = PROMPT_VERSION;

    fn tool_tag(&self, tools: ToolSet) -> &'static str {
        match tools {
            ToolSet::HostAndElsebot => "tools:host+elsebot-v1",
            ToolSet::Host => "tools:host",
            ToolSet::Elsebot => "tools:elsebot-v1",
            ToolSet::None => "tools:none",
        }
    }

    /// A host sign-in too close to its end lists only the free models, so
    /// it fails the listing instead: the last full catalog stays, and the
    /// bot's turn names the sign-in step.
    async fn list_models(&self, ready: &Ready<Login>) -> Result<Vec<Listed>, String> {
        let account = account(ready).await;
        if let (Account::Expired(_), Some(missing)) = (&account, account.missing()) {
            return Err(missing);
        }
        listing(ready, &account).await
    }
}

/// A turn's tracker, and where the session it opens is recorded.
pub struct Session {
    tracker: Tracker,
    home: PathBuf,
    native_id: String,
    recorded: Recorded,
}

/// Whether the session OpenCode opened is recorded for the next turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recorded {
    Pending,
    Saved,
    /// The record could not be written, so the session cannot resume.
    Failed,
}

impl attempt::Protocol for Session {
    type Message = Message;
    type Terminal = protocol::Terminal;

    fn on(
        &mut self,
        message: &Message,
    ) -> Result<Vec<attempt::Event<protocol::Terminal>>, attempt::Violation> {
        let events = self.tracker.on(message)?;
        if self.recorded == Recorded::Pending && self.tracker.opened() {
            self.recorded = match opencode_home::remember(&self.home, &self.native_id) {
                Ok(()) => Recorded::Saved,
                Err(err) => {
                    tracing::warn!(%err, "could not record the OpenCode session");
                    Recorded::Failed
                }
            };
        }
        Ok(events)
    }

    fn outcome(
        &self,
        terminal: protocol::Terminal,
        stopping: Option<attempt::StopCause>,
        accepted: bool,
    ) -> crate::app::providers::TurnOutcome {
        self.tracker.outcome(terminal, stopping, accepted)
    }

    fn resumable(&self, outcome: &crate::app::providers::TurnOutcome) -> bool {
        self.recorded == Recorded::Saved && self.tracker.resumable(outcome)
    }
}

/// The attempt, ending with how the CLI exited: OpenCode writes no result.
struct Running<'a> {
    attempt: &'a mut StreamAttempt,
    exited: bool,
}

#[async_trait]
impl Channel for Running<'_> {
    type Message = Message;

    async fn next(&mut self) -> Result<Option<Message>, String> {
        use std::os::unix::process::ExitStatusExt;
        if self.exited {
            return Ok(None);
        }
        if let Some(event) = self.attempt.next().await? {
            return Ok(Some(Message::Event(event)));
        }
        // Marked only once the exit is read: the runner may drop this
        // future for a timer and read again.
        let (status, stderr) = self.attempt.exited().await;
        self.exited = true;
        Ok(Some(Message::Exit {
            code: status.and_then(|s| s.code()),
            signal: status.and_then(|s| s.signal()),
            stderr,
        }))
    }

    async fn interrupt(&mut self) {
        self.attempt.interrupt().await;
    }
}

#[async_trait]
impl Stream for OpenCodeCli {
    type Protocol = Session;

    fn policy(&self, ready: &Ready<Login>) -> Vec<String> {
        vec!["agent:elsebot-v1".into(), ready.login.account()]
    }

    fn workspace(&self, dirs: &BotDirs, _: ToolSet) -> std::io::Result<PathBuf> {
        opencode_home::private_workspace(&dirs.provider_home)
    }

    fn session_exists(&self, _: &Ready<Login>, dirs: &BotDirs, _: &Path, id: &str) -> bool {
        opencode_home::session_exists(&dirs.provider_home, id)
    }

    async fn launch(
        &self,
        ready: &Ready<Login>,
        start: Start<'_>,
    ) -> Result<Launch<Session>, String> {
        let Start {
            input,
            profile,
            dirs,
            workspace,
            tools,
            tool_url,
            turn,
        } = start;
        // Messages name attachments relative to where the tools start; the
        // copy in the project is the guest's to change.
        super::attachments::stage(workspace, &input.files)
            .await
            .map_err(|err| format!("The attached files could not be prepared: {err}"))?;
        let home = &dirs.provider_home;
        let session = opencode_home::session_id(turn.native_id())
            .ok_or("the native session ID is not a UUID")?;
        let project = dirs.project.to_string_lossy();
        let instructions = format!(
            "{}\n\nelse.bot's tools are the ones named {}*. End this attempt when one of them \
             returns parked or pending; the app continues it after the outcome. Your shell and \
             file tools start in a private scratch directory, where a message's attachments \
             are; reach your project by its absolute path, {project}.",
            prompt::instructions(input, &project),
            opencode_home::mcp_prefix(),
        );
        let gate = tool_url.and_then(|url| super::cli::files::hook_url(url, ID, &dirs.project));
        let host = match (tools.host(), &gate) {
            (false, _) => HostTools::None,
            (true, Some(gate)) => HostTools::Gated(gate),
            (true, None) => HostTools::Ungated,
        };
        opencode_home::prepare(
            home,
            &opencode_home::Launch {
                instructions: &instructions,
                tools: tool_url,
                host,
            },
        )
        .map_err(|e| e.to_string())?;
        let account = account(ready).await;
        let args = [
            "run",
            "--standalone",
            "--format",
            "json",
            "--agent",
            opencode_home::AGENT,
            "-m",
            &opencode_home::model_ref(&profile.model, &profile.reasoning_effort),
            "--session",
            &session,
            "--title",
            "else.bot",
            "--archived",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        Ok(Launch {
            args,
            env: opencode_home::env(home, &account),
            delivery: Delivery::Stdin(turn.packet.clone()),
            protocol: Session {
                tracker: Tracker::new(&profile.model, &session, tools, account),
                home: home.clone(),
                native_id: turn.native_id().to_owned(),
                recorded: Recorded::Pending,
            },
        })
    }

    async fn drive(
        &self,
        attempt: &mut StreamAttempt,
        _: Prompt,
        protocol: &mut Session,
        turn: &mut PreparedTurn<'_>,
        sink: &dyn TurnSink,
        stop: &Stop,
    ) -> Ended {
        let mut running = Running {
            attempt,
            exited: false,
        };
        attempt::drive(&mut running, protocol, turn, sink, stop, DEFINITION.label).await
    }
}

#[cfg(test)]
pub(super) mod tests;
