//! The host Antigravity adapter, over `agy`'s headless stream-json mode.
//!
//! One CLI process runs per turn, as the `elsebot` custom agent in the
//! bot's own `HOME` ([`antigravity_home`]) and a private workspace, with
//! the packet as one stream-json message on stdin. The agent's tool list is the only
//! built-in tool set: the host's shell and file tools when the owner
//! started the work, none otherwise, and else.bot's MCP tools. A host shell
//! command passes else.bot's `PreToolUse` gate first. The CLI picks its own
//! conversation IDs, so each native session records the conversation it
//! opened and the next turn resumes it with `--conversation`.
//! Interruption is SIGINT, which Antigravity answers with an `interrupted`
//! result.

mod protocol;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::json;

use super::access::Route;
use super::antigravity_home::{self, Login, SIGNED_OUT};
use super::cli::attempt::{Ended, Protocol, StopCause, Violation};
use super::cli::session::PreparedTurn;
use super::cli::stream::{Prompt, StreamAttempt};
use super::cli::turn::{self, Adapter, Cli, Delivery, Launch, Ready, Start, Stream, ToolSet};
use super::definitions::Definition;
use super::host::{BotDirs, Context, Host, Run};
use super::models::Listed;
use super::prompt;
use crate::app::providers::{FailureCode, Stop, TurnInput, TurnOutcome, TurnSink};
use protocol::{Terminal, Tracker};

pub const ID: &str = "antigravity";
const PROMPT_VERSION: &str = "else-antigravity-v1";

pub static DEFINITION: Definition = Definition {
    id: ID,
    label: "Antigravity",
    fallback: &["gemini-4-neon", "gemini-4-carbon", "gemini-4-hydrogen"],
    efforts: &["default", "low", "medium", "high", "xhigh", "max"],
    tiers: &["default"],
    pinned: super::definitions::any_id,
    model_note: "",
    effort_note: " Choose default for the model's own effort.",
    tier_note: "",
    proxy: Some(super::definitions::ProxySupport {
        family: super::access::google,
        family_hint: "Google models: IDs starting with gemini-.",
        url_hint: "The gateway's root, such as http://127.0.0.1:8317. Antigravity uses its OpenAI-compatible API.",
    }),
    build,
};

fn build<'w>(wiring: &'w super::Wiring<'_>) -> futures_util::future::BoxFuture<'w, super::Built> {
    let (host, bin) = (wiring.host.clone(), wiring.config.antigravity_bin.clone());
    let probe: turn::Probe<Login> = Box::new(move |route| {
        let (host, bin) = (host.clone(), bin.clone());
        Box::pin(async move {
            let program =
                super::executable_as(&host, bin.as_deref(), "agy", "ELSE_ANTIGRAVITY_BIN").await;
            let login = match route {
                Route::Direct => Login::host(),
                Route::Proxy(gateway) => Login::Proxy(gateway),
            };
            ready(Some(host), program, login).await
        })
    });
    Box::pin(async move {
        let agy = Antigravity::routed(AntigravityCli, probe, wiring.access.clone())
            .await
            .with_tools(wiring.tool_url.clone());
        super::Built {
            provider: std::sync::Arc::new(agy),
            summarizer: None,
        }
    })
}

pub struct AntigravityCli;

pub type Antigravity = Cli<AntigravityCli>;

impl Antigravity {
    pub async fn detect(host: Option<Host>, program: Option<PathBuf>, login: Login) -> Self {
        Self::probed(
            AntigravityCli,
            Box::new(move |_| {
                let (host, program, login) = (host.clone(), program.clone(), login.clone());
                Box::pin(ready(host, Ok(program.map(Into::into)), login))
            }),
        )
        .await
    }
}

/// A CLI that runs, is new enough, and is signed in.
async fn ready(
    host: Option<Host>,
    program: Result<Option<super::Program>, String>,
    login: Login,
) -> Result<Ready<Login>, String> {
    let host = host.ok_or("Antigravity CLI is not configured on this host.")?;
    let program = program?.ok_or(
        "Antigravity CLI (`agy`) was not found on PATH. Install it from antigravity.google, \
         or set ELSE_ANTIGRAVITY_BIN.",
    )?;
    let version = turn::version(&host, &program, &[], AntigravityCli::PRODUCT).await?;
    if !antigravity_home::supported(&version) {
        return Err(format!(
            "Antigravity CLI {} is older than {}. Run `agy update` on this server.",
            version.trim(),
            antigravity_home::MIN_VERSION
        ));
    }
    let ready = Ready {
        host,
        program,
        version,
        login,
    };
    // Only a run shows whether the keyring holds a sign-in a bot's HOME can
    // use, or whether the API key works; a gateway is checked on its own.
    if ready.login.gateway().is_none() {
        listing(&ready).await?;
    }
    Ok(ready)
}

/// The models a direct login lists, or why it cannot run: no sign-in, a
/// key the API refused, or a CLI that printed no model.
async fn listing(ready: &Ready<Login>) -> Result<Vec<Listed>, String> {
    let refused = |why: &str| match &ready.login {
        // The CLI's own words could quote the key.
        Login::ApiKey(_) => "Antigravity could not list models with GEMINI_API_KEY. Check the \
                             key, or switch this bot to another model."
            .into(),
        _ if antigravity_home::signed_out(why) => SIGNED_OUT.into(),
        _ => format!("Antigravity could not list its models: {why}"),
    };
    let printed = models(ready).await.map_err(|why| refused(&why))?;
    let listed = antigravity_home::listed_models(&printed);
    if listed.is_empty() {
        if antigravity_home::signed_out(&printed) && matches!(ready.login, Login::Google) {
            return Err(SIGNED_OUT.into());
        }
        return Err(refused("`agy models` listed no model."));
    }
    Ok(listed)
}

/// `agy models` in a scratch home with `ready`'s login.
async fn models(ready: &Ready<Login>) -> Result<String, String> {
    let home = scratch(ready)?;
    let run = Run {
        timeout: super::models::ASK_TIMEOUT,
        env: ready.login.env(home.path(), None),
        context: Context::Isolated(home.path().join("workspace")),
        ..Run::new(&ready.program.current().await?, &["models"])
    };
    let printed = ready
        .host
        .run(&run)
        .await
        .map_err(|why| format!("`agy models` failed: {why}"))?;
    String::from_utf8(printed).map_err(|_| "`agy models` printed non-UTF-8".into())
}

/// A home for a run outside any bot, with the login's settings; dropping it
/// removes it.
fn scratch(ready: &Ready<Login>) -> Result<tempfile::TempDir, String> {
    let home = ready.host.gateway_run(ID).map_err(|e| e.to_string())?;
    antigravity_home::prepare_scratch(home.path(), &ready.login).map_err(|e| e.to_string())?;
    Ok(home)
}

#[async_trait]
impl Adapter for AntigravityCli {
    type Login = Login;

    const DEFINITION: &'static Definition = &DEFINITION;
    const PRODUCT: &'static str = "Antigravity CLI";
    const PROMPT_VERSION: &'static str = PROMPT_VERSION;

    fn tool_tag(&self, tools: ToolSet) -> &'static str {
        match tools {
            ToolSet::HostAndElsebot => "tools:host+elsebot-v1",
            ToolSet::Host => "tools:host",
            ToolSet::Elsebot => "tools:elsebot-v1",
            ToolSet::None => "tools:none",
        }
    }

    async fn try_gateway(&self, ready: &Ready<Login>, model: &str) -> Result<(), String> {
        ready
            .login
            .gateway()
            .ok_or("Antigravity CLI was not probed for a gateway")?;
        let home = scratch(ready)?;
        let run = Run {
            env: ready.login.env(home.path(), Some(model)),
            context: Context::Isolated(home.path().join("workspace")),
            timeout: super::access::TRY_TIMEOUT,
            ..Run::new(
                &ready.program.current().await?,
                &[
                    "--print",
                    super::access::TRY_PROMPT,
                    "--agent",
                    antigravity_home::AGENT,
                    "--model",
                    model,
                    "--output-format",
                    "json",
                    "--disable-slash-commands",
                ],
            )
        };
        let printed = ready.host.run(&run).await.map_err(|e| e.to_string())?;
        let result: serde_json::Value =
            serde_json::from_slice(&printed).map_err(|_| "Antigravity printed no JSON result")?;
        match result["status"].as_str() {
            Some("SUCCESS") => Ok(()),
            status => Err(format!(
                "Antigravity ended with {}: {}",
                status.unwrap_or("no status"),
                result["error"].as_str().unwrap_or_default()
            )),
        }
    }

    /// A gateway's catalog comes from the gateway itself: the CLI lists
    /// only its first 32 models.
    async fn list_models(&self, ready: &Ready<Login>) -> Result<Vec<Listed>, String> {
        if let Some(gateway) = ready.login.gateway() {
            let models = gateway.models().await.map_err(|e| e.message().to_owned())?;
            return Ok(models.into_iter().map(Listed::id).collect());
        }
        listing(ready).await
    }
}

/// A turn's tracker, and where the conversation it opens is recorded.
pub struct Session {
    tracker: Tracker,
    home: PathBuf,
    native_id: String,
    recorded: Recorded,
}

/// Whether the conversation the CLI opened is recorded for the next turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recorded {
    Pending,
    Saved,
    /// The record could not be written, so the session cannot resume.
    Failed,
}

/// The turn's grant leaves the bot's MCP config however the turn ends,
/// including a launch that never started or a turn that was dropped.
impl Drop for Session {
    fn drop(&mut self) {
        if let Err(err) = antigravity_home::forget_grant(&self.home) {
            tracing::warn!(%err, "could not remove the turn's grant from Antigravity's MCP config");
        }
    }
}

impl Protocol for Session {
    type Message = serde_json::Value;
    type Terminal = Terminal;

    fn on(
        &mut self,
        event: &serde_json::Value,
    ) -> Result<Vec<super::cli::attempt::Event<Terminal>>, Violation> {
        let events = self.tracker.on(event)?;
        if self.recorded == Recorded::Pending
            && let Some(conversation) = self.tracker.conversation()
        {
            self.recorded =
                match antigravity_home::remember(&self.home, &self.native_id, conversation) {
                    Ok(()) => Recorded::Saved,
                    Err(err) => {
                        tracing::warn!(%err, "could not record the Antigravity conversation");
                        Recorded::Failed
                    }
                };
        }
        Ok(events)
    }

    fn outcome(
        &self,
        terminal: Terminal,
        stopping: Option<StopCause>,
        accepted: bool,
    ) -> TurnOutcome {
        self.tracker.outcome(terminal, stopping, accepted)
    }

    fn resumable(&self, outcome: &TurnOutcome) -> bool {
        self.recorded == Recorded::Saved && self.tracker.resumable(outcome)
    }
}

#[async_trait]
impl Stream for AntigravityCli {
    type Protocol = Session;

    fn policy(&self, ready: &Ready<Login>) -> Vec<String> {
        vec!["agent:elsebot-v1".into(), ready.login.account()]
    }

    fn workspace(&self, dirs: &BotDirs, _: ToolSet) -> std::io::Result<PathBuf> {
        antigravity_home::private_workspace(&dirs.provider_home)
    }

    fn session_exists(&self, _: &Ready<Login>, dirs: &BotDirs, _: &Path, id: &str) -> bool {
        antigravity_home::session_exists(&dirs.provider_home, id)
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
        let resume = if turn.resumed() {
            let conversation = antigravity_home::conversation(home, turn.native_id())
                .ok_or("the resumed session has no Antigravity conversation")?;
            Some(conversation)
        } else {
            None
        };
        let project = dirs.project.to_string_lossy();
        let instructions = format!(
            "{}\n\nelse.bot's tools are on the MCP server named {}. End this attempt when one of \
             them returns parked or pending; the app continues it after the outcome. Your shell \
             and file tools start in a private scratch directory, where a message's attachments \
             are; reach your project by its absolute path, {project}.",
            prompt::instructions(input, &project),
            crate::app::tools::SERVER_NAME,
        );
        // Built before the grant is written, so dropping it on any later
        // failure removes the grant again.
        let session = Session {
            tracker: Tracker::new(&profile.model, resume.as_deref(), tools),
            home: home.clone(),
            native_id: turn.native_id().to_owned(),
            recorded: Recorded::Pending,
        };
        let grant = input.tool_grant.as_deref();
        antigravity_home::prepare(
            dirs,
            &antigravity_home::Launch {
                login: &ready.login,
                instructions: &instructions,
                tools: tool_url.zip(grant),
                host_tools: tools.host(),
                project: &dirs.project,
            },
        )
        .map_err(|e| e.to_string())?;
        let mut args: Vec<OsString> = [
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--agent",
            antigravity_home::AGENT,
            "--model",
            &profile.model,
            "--mode",
            "accept-edits",
            "--disable-slash-commands",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        if profile.reasoning_effort != "default" {
            args.extend(["--effort".into(), (&profile.reasoning_effort).into()]);
        }
        if let Some(conversation) = &resume {
            args.extend(["--conversation".into(), conversation.into()]);
        }
        let message = json!({ "event": "user", "message": { "content": turn.packet } });
        Ok(Launch {
            args,
            env: ready.login.env(home, Some(&profile.model)),
            delivery: Delivery::Stdin(format!("{message}\n")),
            protocol: session,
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
        attempt.drive(protocol, turn, sink, stop).await
    }

    /// Antigravity refuses a run without a sign-in before it opens a
    /// conversation, so nothing of the turn ran.
    fn concluded(
        &self,
        ready: &Ready<Login>,
        input: &TurnInput,
        accepted: bool,
        outcome: TurnOutcome,
    ) -> TurnOutcome {
        let signed_out = match &outcome {
            TurnOutcome::Failed {
                code: FailureCode::ProviderFailed,
                message,
            } => antigravity_home::signed_out(message),
            _ => false,
        };
        if !accepted && signed_out && ready.login.gateway().is_none() {
            tracing::info!(turn = %input.turn_id, "Antigravity failed for want of a sign-in");
            return TurnOutcome::failed(FailureCode::ProviderUnavailable, SIGNED_OUT);
        }
        outcome
    }
}

#[cfg(test)]
pub(super) mod tests;
