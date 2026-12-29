//! A bot's rules file: the `rules_update` tool the bot uses while answering
//! the owner, and the owner's routes to read the file and its history and
//! to restore an earlier version.

use crate::http::tool_result::{self, Done, Refusal, ToolResult};
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use else_wire::rules::{RuleChange, RulesFile, RulesVersion};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::error::{ApiError, ApiJson, ApiPath};
use super::{AppState, Routes};
use crate::app::rules::{
    Edit, MAX_BODY_CHARS, MAX_OWNER_WORDS_CHARS, MAX_TITLE_CHARS, Rules, parse_owner_words,
};
use crate::db::routines;
use crate::db::rules::{self, Caller, RulesError, UpdateOutcome};
use crate::grants::Grant;

pub fn routes() -> Routes {
    Routes {
        open: Router::new().route("/bots/{bot_id}/rules", get(show)),
        gated: Router::new().route("/bots/{bot_id}/rules/restore", post(restore)),
    }
}

impl From<RulesError> for ApiError {
    fn from(err: RulesError) -> Self {
        match err {
            RulesError::NotFound => ApiError::not_found(),
            RulesError::BotDeleted => super::turns::bot_deleted(),
            RulesError::NoSuchVersion => ApiError::bad_request("invalid_input", err.to_string()),
            RulesError::Invalid(err) => ApiError::bad_request("invalid_input", err.to_string()),
            RulesError::Db(err) => err.into(),
            other => ApiError::new(StatusCode::CONFLICT, "conflict", other.to_string()),
        }
    }
}

pub(super) fn schema() -> Value {
    json!({
        "description": "Set one section of your rules file, sent to you on every turn. Pass the \
            whole new section text; other sections stay. Put exact text to send or type in \
            backticks or a ``` fence with {PLACEHOLDERS}. Empty content removes the section. In a \
            delegated task without a verified owner answer, this opens an approval card and parks.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "section": { "type": "string", "minLength": 1, "maxLength": MAX_TITLE_CHARS,
                             "description": "Short rule title, such as \"New Linear issue\". \
                                 Reuse an existing title to change or extend that rule." },
                "content": { "type": "string", "maxLength": MAX_BODY_CHARS,
                             "description": "The whole rule, aim under 400 characters outside ``` \
                                 fences: \"When: ...\\nDo: ...\". Don't restate approvals, \
                                 limits, or permissions else.bot enforces. No '## '." },
                "owner_words": { "type": "string", "minLength": 1,
                                 "maxLength": MAX_OWNER_WORDS_CHARS,
                                 "description": "The owner's own words this change follows, or in \
                                     a delegated task the words passed on by the asking bot." },
            },
            "required": ["section", "content", "owner_words"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
                         "idempotentHint": true, "openWorldHint": false },
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    section: String,
    content: String,
    owner_words: String,
}

pub(super) async fn update(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let parsed: UpdateArgs = tool_result::args(args, || {
        Refusal::coded(
            "INVALID_ARGUMENTS",
            "pass section, content, and owner_words strings.",
        )
    })?;
    let edit = match Edit::parse(&parsed.section, &parsed.content) {
        Ok(edit) => edit,
        Err(err) => return Err(Refusal::coded("INVALID_RULE", err.to_string())),
    };
    let owner_words = match parse_owner_words(&parsed.owner_words) {
        Ok(words) => words,
        Err(err) => return Err(Refusal::coded("INVALID_RULE", err.to_string())),
    };
    let caller = Caller {
        bot_id: grant.bot_id,
        conversation_id: grant.conversation_id,
        turn_id: grant.turn_id,
    };
    match rules::update_for_turn(&state.db, caller, &edit, &owner_words).await {
        Ok(UpdateOutcome::Unchanged { version }) => {
            Ok(Done::json(json!({ "version": version, "changed": false }))
                .logged(format!("rules unchanged at version {version}")))
        }
        Ok(UpdateOutcome::Saved { update, standing }) => {
            let mut result = json!({
                "version": update.version,
                "changed": true,
                "section": update.section,
                "change": update.change,
            });
            if standing {
                result["standing_permission"] = json!(true);
            }
            if update.change != RuleChange::Removed
                && let Some(next) = routines_next(state, grant.bot_id).await
            {
                result["next"] = json!(next);
            }
            let suffix = if standing {
                " [standing rule permission]"
            } else {
                ""
            };
            Ok(Done::json(result).logged(format!(
                "rules version {}: {} {}{suffix}",
                update.version,
                update.change.as_str(),
                update.section
            )))
        }
        Ok(UpdateOutcome::PendingApproval { question_id }) => {
            state.grants.park(grant.turn_id).await;
            Err(Refusal::parked(json!({
                "status": "pending",
                "parked": true,
                "question_id": question_id,
                "kind": "external",
                "next": "Nothing was saved yet. The owner sees an approval card with the exact \
                         diff in your chat with them. End this attempt now; do not wait, poll, \
                         call notify_owner, or call more tools. If they approve, else.bot saves \
                         the rule and continues your task.",
            }))
            .logged(format!("awaiting rule approval {question_id}")))
        }
        Ok(UpdateOutcome::Denied { question_id }) => Err(Refusal::declined(json!({
            "status": "denied",
            "question_id": question_id,
            "next": "The owner declined this rule change. Nothing was saved. Do not call \
                     rules_update again for it; report the decline in your result.",
        }))
        .logged(format!("denied rule change {question_id} by the owner"))),
        Err(RulesError::Invalid(err)) => Err(Refusal::coded("INVALID_RULE", err.to_string())),
        Err(err @ RulesError::NotAllowed) => Err(Refusal::coded("NOT_ALLOWED", err.to_string())),
        Err(err @ RulesError::NotRunning) => Err(Refusal::coded("NOT_RUNNING", err.to_string())),
        Err(err @ RulesError::AttemptParked) => {
            Err(Refusal::coded("ATTEMPT_PARKED", err.to_string()))
        }
        Err(err @ RulesError::BudgetExhausted) => {
            Err(Refusal::coded("BUDGET_EXHAUSTED", err.to_string()))
        }
        Err(err @ RulesError::Conflict) => Err(Refusal::coded("CONFLICT", err.to_string())),
        Err(err) => {
            tracing::warn!(error = %err, "saving a bot's rules failed");
            Err(Refusal::coded(
                "UNAVAILABLE",
                "rules cannot be saved right now; try again shortly.",
            ))
        }
    }
}

/// A routine's saved wording keeps pulling against a newer rule on every run,
/// and the server can't tell which routine a rule touches, so the bot checks.
async fn routines_next(state: &AppState, bot_id: Uuid) -> Option<String> {
    let listed = async {
        let mut conn = state.db.acquire().await?;
        routines::list(&mut conn, bot_id).await
    };
    let routines = listed
        .await
        .inspect_err(|err| tracing::warn!(error = %err, "listing routines for a rule failed"))
        .ok()?;
    let enabled: Vec<String> = routines
        .iter()
        .filter(|routine| routine.enabled)
        .map(|routine| format!("\"{}\" ({})", routine.name, routine.id))
        .collect();
    (!enabled.is_empty()).then(|| {
        format!(
            "Your enabled routines: {}. Now rewrite the prompt of each one whose task \
             contradicts this rule with routine_update. The owner's correction covers that \
             edit, so don't ask first.",
            enabled.join(", ")
        )
    })
}

async fn show(
    State(state): State<Arc<AppState>>,
    ApiPath(bot_id): ApiPath<Uuid>,
) -> Result<Json<RulesFile>, ApiError> {
    super::turns::active_bot(&state, bot_id).await?;
    let mut conn = state.db.acquire().await?;
    let versions = rules::history(&mut conn, bot_id).await?;
    let (version, markdown) = versions
        .first()
        .map_or((0, ""), |v| (v.version, v.markdown.as_str()));
    Ok(Json(RulesFile {
        version,
        markdown: markdown.to_owned(),
        sections: Rules::parse(markdown).sections,
        history: versions.iter().map(RulesVersion::from).collect(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreBody {
    version: i64,
    /// The current version the owner saw; omit to restore unconditionally.
    expected_version: Option<i64>,
}

async fn restore(
    State(state): State<Arc<AppState>>,
    ApiPath(bot_id): ApiPath<Uuid>,
    ApiJson(body): ApiJson<RestoreBody>,
) -> Result<Json<Value>, ApiError> {
    if body.version < 0 {
        return Err(ApiError::bad_request(
            "invalid_input",
            "version must not be negative",
        ));
    }
    let version = rules::restore(&state.db, bot_id, body.version, body.expected_version).await?;
    Ok(Json(json!({ "version": version })))
}
