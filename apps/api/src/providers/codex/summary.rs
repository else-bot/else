use super::super::codex_rpc::AppServer;
use super::policy::{Completed, Messages, Reported, Thread};
use super::turn::Running;
use super::{Codex, ID, LaunchSpec, Profile, RPC_TIMEOUT, codex_home, prompt};
use crate::app::providers::Availability;
use crate::memory_worker::SummaryError;
use crate::providers::cli::attempt::{self, Violation};
use async_trait::async_trait;
use serde_json::json;
use std::ffi::OsString;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const SUMMARY_DEADLINE: Duration = Duration::from_secs(180);

impl Codex {
    /// Run one summary attempt with no tools at all: no MCP server, no
    /// code-mode host, no shell, file edits, or agents (the catalog without
    /// native tools, as for connector events), in an ephemeral thread under a
    /// separate per-bot home, with the saved profile. Any tool, command,
    /// file, or agent activity, or any server request, rejects the output.
    pub async fn summarize_once(
        &self,
        bot_id: uuid::Uuid,
        profile: &Profile,
        prompt: &str,
        cancel: &CancellationToken,
    ) -> Result<String, SummaryError> {
        self.no_tools_once(
            bot_id,
            profile,
            prompt::MEMORY_SUMMARY_SYSTEM,
            prompt,
            SUMMARY_DEADLINE,
            cancel,
        )
        .await
    }

    /// An error starting Codex, except in the bot's own directories, means
    /// Codex cannot run any attempt now, so it is
    /// [`SummaryError::Unavailable`].
    pub(super) async fn no_tools_once(
        &self,
        bot_id: uuid::Uuid,
        profile: &Profile,
        system: &str,
        prompt: &str,
        deadline: Duration,
        cancel: &CancellationToken,
    ) -> Result<String, SummaryError> {
        let unavailable = SummaryError::Unavailable;
        let ready = self.ready().map_err(unavailable)?;
        let host = &ready.host;
        self.models.validate(profile).map_err(unavailable)?;
        let dirs = host
            .bot_dirs(bot_id, "codex-summary")
            .map_err(|e| SummaryError::Failed(e.to_string()))?;
        codex_home::prepare(&dirs, &ready.login, None, false)
            .map_err(|e| SummaryError::Failed(e.to_string()))?;
        let mut spec = LaunchSpec {
            turn_id: uuid::Uuid::new_v4(),
            program: ready.program.current().await.map_err(unavailable)?,
            args: Vec::new(),
            env: vec![(
                "CODEX_HOME".into(),
                dirs.provider_home.to_string_lossy().into_owned(),
            )],
            dirs,
        };
        spec.args = tokio::select! {
            _ = cancel.cancelled() => return Err(SummaryError::Failed("cancelled".to_owned())),
            args = codex_home::no_native_tools(host, &spec, &profile.model) => args.map_err(|e| {
                // Exporting the catalog runs the CLI; writing it is this bot's.
                if e.starts_with(codex_home::EXPORT_FAILED) {
                    SummaryError::Unavailable(e)
                } else {
                    SummaryError::Failed(e)
                }
            })?,
        };
        spec.args.push(OsString::from("app-server"));
        let mut server = AppServer::start(host, &spec)
            .await
            .map_err(|e| unavailable(e.to_string()))?;
        let result = tokio::select! {
            _ = cancel.cancelled() => Err(SummaryError::Failed("cancelled".to_owned())),
            outcome = tokio::time::timeout(
                deadline,
                self.summary_exchange(&mut server, profile, system, prompt),
            ) => outcome.unwrap_or(Err(SummaryError::Deadline)),
        };
        let closed = server.close().await;
        let text = result?;
        closed.map(|()| text).map_err(SummaryError::Failed)
    }

    async fn summary_exchange(
        &self,
        server: &mut AppServer,
        profile: &Profile,
        system: &str,
        prompt: &str,
    ) -> Result<String, SummaryError> {
        self.exchange(server, profile, system, prompt)
            .await
            .map_err(SummaryError::Failed)?
    }

    async fn exchange(
        &self,
        server: &mut AppServer,
        profile: &Profile,
        system: &str,
        prompt: &str,
    ) -> Result<Result<String, SummaryError>, String> {
        let status = server
            .request("mcpServerStatus/list", json!({}), RPC_TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        self.check_servers(&status["data"], false)?;
        Self::check_catalog(server, &profile.model)
            .await
            .map_err(|reason| Violation::policy(reason).to_string())?;
        let mut config = super::skills::config(server).await?;
        config["model_reasoning_effort"] = json!(profile.reasoning_effort);
        let started = server
            .request(
                "thread/start",
                json!({
                    "model": profile.model,
                    "serviceTier": profile.service_tier,
                    "cwd": server.cwd,
                    "approvalPolicy": "never",
                    "sandbox": "read-only",
                    "ephemeral": true,
                    "developerInstructions": system,
                    "config": config,
                }),
                RPC_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())?;
        if let Some(mismatch) = Reported::from_response(&started).mismatch(profile) {
            return Err(mismatch);
        }
        let thread_id = started["thread"]["id"]
            .as_str()
            .ok_or("thread/start returned no thread ID")?
            .to_owned();
        let turn = server
            .request(
                "turn/start",
                json!({
                    "threadId": thread_id,
                    "model": profile.model,
                    "effort": profile.reasoning_effort,
                    "serviceTier": profile.service_tier,
                    "input": [{ "type": "text", "text": prompt }],
                }),
                RPC_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())?;
        let native_turn = turn["turn"]["id"].as_str().unwrap_or_default().to_owned();
        let mut events = Messages {
            thread: Thread {
                id: &thread_id,
                native_turn: &native_turn,
                profile,
            },
        };
        let mut running = Running {
            server,
            thread_id: &thread_id,
            native_turn: &native_turn,
        };
        let (text, completed) = attempt::collect(&mut running, &mut events, "Codex").await?;
        Ok(ended(text, completed))
    }
}

/// The attempt's text, or why its turn did not end with one, naming
/// Codex's error code and message. A code that stops every attempt, such as
/// a usage limit or a lapsed login, makes Codex unavailable.
fn ended(text: String, completed: Completed) -> Result<String, SummaryError> {
    match completed.status.as_deref() {
        Some("completed") if !text.trim().is_empty() => return Ok(text.trim().to_owned()),
        Some("completed") => {
            return Err(SummaryError::Failed(
                "Codex returned an empty summary".into(),
            ));
        }
        _ => {}
    }
    let status = completed.status.as_deref().unwrap_or("?");
    let code = completed.code.as_deref();
    let reason = format!(
        "the summary turn ended {status} ({}): {}",
        code.unwrap_or("no error code"),
        completed
            .error
            .as_deref()
            .unwrap_or("Codex gave no message")
    );
    match code {
        Some(
            "usageLimitExceeded"
            | "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded"
            | "organizationSpendLimitExceeded"
            | "unauthorized"
            | "modelNotFound",
        ) => Err(SummaryError::Unavailable(reason)),
        _ => Err(SummaryError::Failed(reason)),
    }
}

#[async_trait]
impl crate::memory_worker::Summarizer for Codex {
    fn id(&self) -> &'static str {
        ID
    }

    fn available(&self) -> bool {
        self.ready().is_ok()
    }

    async fn recheck(&self) -> Result<(), String> {
        match crate::app::providers::Provider::reprobe(self).await {
            Availability::Available => Ok(()),
            Availability::Unavailable(reason) => Err(reason),
        }
    }

    fn quicker(&self, profile: &Profile) -> Profile {
        let lowest = self
            .models
            .current()
            .model(&profile.model)
            .and_then(|model| model.efforts.first().cloned());
        Profile {
            reasoning_effort: lowest.unwrap_or_else(|| profile.reasoning_effort.clone()),
            ..profile.clone()
        }
    }

    async fn summarize(
        &self,
        bot_id: uuid::Uuid,
        profile: &Profile,
        prompt: &str,
        patient: bool,
        cancel: &CancellationToken,
    ) -> Result<String, SummaryError> {
        let deadline = if patient {
            SUMMARY_DEADLINE * 2
        } else {
            SUMMARY_DEADLINE
        };
        self.no_tools_once(
            bot_id,
            profile,
            prompt::MEMORY_SUMMARY_SYSTEM,
            prompt,
            deadline,
            cancel,
        )
        .await
    }
}
