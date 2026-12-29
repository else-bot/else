//! Claude Code's `PreToolUse` hook for the host shell: `POST
//! /hooks/v1/pre-tool-use`, with the turn's task grant as the bearer token.
//!
//! A command that formats, partitions or wipes a disk, or deletes a tree
//! outside the project, runs once per approval of exactly that command in
//! the running attempt: a card the attempt received, or an `ask_permission`
//! approval. The owner's quoted words never approve a disk change. Pure
//! foreground waits and poll loops are refused before they start so they do
//! not block owner messages; run them through `host_job_start` or `mcp_wait`.
//! Other commands always run, so ordinary work never depends on the grant.
//! The CLI blocks the call when the hook fails, so an unreachable API refuses
//! rather than letting a command through.
//!
//! Managed Claude Code settings that disable non-managed hooks also disable
//! this one; such a host is prompt-only, like Codex, Cursor and Grok.
//! Antigravity's command hook and OpenCode's gate plugin post to their own
//! routes in their own formats.

use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use serde_json::{Value, json};

use super::AppState;
use super::auth::bearer;
use crate::app::host_command::{self, Danger, Flagged};
use crate::db::owner_questions;

pub async fn pre_tool_use(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(event): Json<Value>,
) -> Json<Value> {
    let command = event["tool_input"]["command"].as_str();
    match refusal(&state, &headers, command, event["cwd"].as_str()).await {
        None => Json(json!({})),
        Some(refusal) => Json(json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": refusal.into_reason(),
            }
        })),
    }
}

/// The same gate for Antigravity's `run_command`, in its hook format:
/// `POST /hooks/v1/antigravity/pre-tool-use?project=<dir>`. Antigravity
/// runs command hooks, so the bot's hook script posts the event here and
/// denies on its own when the API does not answer.
pub async fn antigravity_pre_tool_use(
    State(state): State<Arc<AppState>>,
    Query(at): Query<Project>,
    headers: HeaderMap,
    Json(event): Json<Value>,
) -> Json<Value> {
    let args = &event["toolCall"]["args"];
    let project = at.project.as_deref().or(event["cwd"].as_str());
    Json(
        in_directory(
            &state,
            &headers,
            project,
            args["CommandLine"].as_str(),
            args["Cwd"].as_str(),
        )
        .await,
    )
}

/// The same gate for OpenCode's `shell`: `POST
/// /hooks/v1/opencode/pre-tool-use?project=<dir>` with the call's
/// `command` and `workdir`. The bot's gate plugin posts it and refuses the
/// command unless the API allows it.
pub async fn opencode_pre_tool_use(
    State(state): State<Arc<AppState>>,
    Query(at): Query<Project>,
    headers: HeaderMap,
    Json(event): Json<Value>,
) -> Json<Value> {
    Json(
        in_directory(
            &state,
            &headers,
            at.project.as_deref(),
            event["command"].as_str(),
            event["workdir"].as_str(),
        )
        .await,
    )
}

/// The decision on `command` run in `dir`, or else in else.bot's private
/// directory for the bot, as `{"decision": "allow"}` or a deny with its
/// reason. A `dir` is checked, and approved, as part of the command, `cd
/// <dir> && <command>`, so an approval covers the one directory it names.
async fn in_directory(
    state: &AppState,
    headers: &HeaderMap,
    project: Option<&str>,
    command: Option<&str>,
    dir: Option<&str>,
) -> Value {
    let project = project.map(resolved);
    let checked = command.map(|command| match dir.map(resolved) {
        Some(dir) => format!("cd {} && {command}", shell_word(&dir.to_string_lossy())),
        None => command.to_owned(),
    });
    let refused = refusal(
        state,
        headers,
        checked.as_deref(),
        project.as_deref().and_then(Path::to_str),
    )
    .await;
    match refused {
        None => json!({ "decision": "allow" }),
        Some(HookRefusal::Approval(reason)) => {
            match checked.filter(|c| Some(c.as_str()) != command) {
                Some(named) => json!({ "decision": "deny", "reason": format!(
                "{reason} Name its directory: ask with exactly\n```\n{named}\n```"
            ) }),
                None => json!({ "decision": "deny", "reason": reason }),
            }
        }
        Some(other) => json!({ "decision": "deny", "reason": other.into_reason() }),
    }
}

/// `path` with symlinks resolved when it exists, so a link inside the
/// project that leads out of it is outside.
fn resolved(path: &str) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.into())
}

/// `word` as one shell word.
fn shell_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The bot's project, which the hook names because Antigravity and
/// OpenCode run in a private directory: a command the tool runs elsewhere
/// is checked as outside it.
#[derive(serde::Deserialize)]
pub struct Project {
    project: Option<String>,
}

enum HookRefusal {
    Unreadable(String),
    Approval(String),
    Wait(String),
}

impl HookRefusal {
    fn into_reason(self) -> String {
        match self {
            Self::Unreadable(reason) | Self::Approval(reason) | Self::Wait(reason) => reason,
        }
    }
}

/// Why `command` may not run in the foreground host shell now, or `None`
/// when it may.
async fn refusal(
    state: &AppState,
    headers: &HeaderMap,
    command: Option<&str>,
    project: Option<&str>,
) -> Option<HookRefusal> {
    let Some(command) = command else {
        return Some(HookRefusal::Unreadable(
            "else.bot could not read this command, so it did not run.".into(),
        ));
    };
    // Check pure waits before spending a one-shot destructive approval.
    if let Some(wait) = host_command::classify_wait(command) {
        tracing::info!(wait = %wait.what, "host hook blocked a foreground wait command");
        return Some(HookRefusal::Wait(format!(
            "else.bot blocked this foreground shell command because it waits ({}), which holds \
             the owner's messages until it returns. Start it as a host job with host_job_start \
             and park on it with host_job (wait: true), or use mcp_wait for an MCP job.",
            wait.what
        )));
    }
    let flagged = host_command::classify(command, project.map(Path::new))?;
    let grant = match bearer(headers) {
        Some(token) => state.grants.resolve(token).await,
        None => None,
    };
    blocked(state, grant.as_ref(), command, &flagged)
        .await
        .map(HookRefusal::Approval)
}

/// Why `command` may not run on this machine for `grant`'s turn, or `None`
/// when it may. A flagged command spends one approval of exactly it; any
/// other command runs.
pub(crate) async fn gate(
    state: &AppState,
    grant: Option<&crate::grants::Grant>,
    command: &str,
    project: Option<&Path>,
) -> Option<String> {
    let flagged = host_command::classify(command, project)?;
    blocked(state, grant, command, &flagged).await
}

/// Why the `flagged` `command` may not run for `grant`'s turn, or `None`
/// when that turn spends an approval of exactly it.
async fn blocked(
    state: &AppState,
    grant: Option<&crate::grants::Grant>,
    command: &str,
    flagged: &Flagged,
) -> Option<String> {
    if let Some(grant) = grant
        && approved(state, grant.turn_id, command, flagged.danger).await
        && state.grants.holds(grant).await
    {
        return None;
    }
    let what = match flagged.danger {
        Danger::Disk => "changes a disk",
        Danger::Delete => "deletes files outside your project",
    };
    tracing::info!(program = %flagged.program, "host hook blocked an unapproved command");
    Some(format!(
        "else.bot blocked this command: it {what} ({}), and the owner has not approved it in \
         this attempt. Call ask_permission with kind destructive and exactly this command in a \
         fenced code block as action. If it parks, end this attempt; the owner's approval lets \
         the command run once.",
        flagged.program
    ))
}

/// Spends an approval of exactly `command`: one `ask_permission` returned,
/// else a card this attempt received.
async fn approved(state: &AppState, turn_id: uuid::Uuid, command: &str, danger: Danger) -> bool {
    if state
        .grants
        .take_host_approval(turn_id, command, danger)
        .await
    {
        return true;
    }
    match owner_questions::host_cards_approving(&state.db, turn_id, command).await {
        Ok(cards) => state.grants.spend_card(turn_id, cards).await,
        Err(err) => {
            tracing::warn!(turn = %turn_id, error = %err, "checking host approvals failed");
            false
        }
    }
}
