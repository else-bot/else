//! Claude Code's `PreToolUse` hook for the host shell: `POST
//! /hooks/v1/pre-tool-use`, with the turn's task grant as the bearer token.
//!
//! A command that formats, partitions or wipes a disk, or deletes a tree
//! outside the project, runs once per approval of exactly that command in
//! the running attempt: a card the attempt received, or an `ask_permission`
//! approval. The owner's quoted words never approve a disk change. Other
//! commands always run, so ordinary work never depends on the grant. The
//! CLI blocks the call when the hook fails, so an unreachable API refuses
//! rather than letting a command through.
//!
//! Managed Claude Code settings that disable non-managed hooks also disable
//! this one; such a host is prompt-only, like Codex, Cursor and Grok.
//! Antigravity's command hook posts to its own route in its own format.

use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use serde_json::{Value, json};

use super::AppState;
use super::auth::bearer;
use crate::app::host_command::{self, Danger};
use crate::db::owner_questions;

pub async fn pre_tool_use(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(event): Json<Value>,
) -> Json<Value> {
    let command = event["tool_input"]["command"].as_str();
    match refusal(&state, &headers, command, event["cwd"].as_str(), None).await {
        None => Json(json!({})),
        Some(reason) => Json(json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": reason,
            }
        })),
    }
}

/// The same gate for Antigravity's `run_command`, in its hook format:
/// `POST /hooks/v1/antigravity/pre-tool-use?project=<dir>`. Antigravity
/// runs command hooks, so the bot's hook script posts the event here and
/// denies on its own when the API does not answer. A command runs in the
/// tool's `Cwd`, or else in else.bot's private directory for the bot.
pub async fn antigravity_pre_tool_use(
    State(state): State<Arc<AppState>>,
    Query(at): Query<Project>,
    headers: HeaderMap,
    Json(event): Json<Value>,
) -> Json<Value> {
    let args = &event["toolCall"]["args"];
    let command = args["CommandLine"].as_str();
    let project = at.project.as_deref().or(event["cwd"].as_str());
    match refusal(&state, &headers, command, project, args["Cwd"].as_str()).await {
        None => Json(json!({ "decision": "allow" })),
        Some(reason) => Json(json!({ "decision": "deny", "reason": reason })),
    }
}

/// The bot's project, which the hook names because Antigravity runs in a
/// private directory: a command the tool runs elsewhere is checked as
/// outside it.
#[derive(serde::Deserialize)]
pub struct Project {
    project: Option<String>,
}

/// Why `command` may not run now, or `None` when it may.
async fn refusal(
    state: &AppState,
    headers: &HeaderMap,
    command: Option<&str>,
    project: Option<&str>,
    cwd: Option<&str>,
) -> Option<String> {
    let Some(command) = command else {
        return Some("else.bot could not read this command, so it did not run.".into());
    };
    let flagged = host_command::classify_in(command, project.map(Path::new), cwd.map(Path::new))?;
    let grant = match bearer(headers) {
        Some(token) => state.grants.resolve(token).await,
        None => None,
    };
    if let Some(grant) = grant
        && approved(state, grant.turn_id, command, flagged.danger).await
        && state.grants.holds(&grant).await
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
