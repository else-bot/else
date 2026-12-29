//! Owner routes for a bot's questions, owner notices, and standing
//! permissions. Only the owner token reaches them; a task grant never
//! answers a question.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use else_wire::notices::NoticeResponse;
use else_wire::questions::{Permissions, QuestionSettlement};
use serde::Deserialize;
use uuid::Uuid;

use super::error::{ApiError, ApiJson, ApiPath};
use super::turns::active_bot;
use super::{AppState, Routes};
use crate::app::questions::Answer;
use crate::db::owner_questions::{self, AnswerOutcome, SettleError};

pub fn routes() -> Routes {
    Routes {
        open: Router::new().route("/bots/{bot_id}/permissions", get(permissions)),
        gated: Router::new()
            .route(
                "/bots/{bot_id}/questions/{question_id}/answer",
                post(answer),
            )
            .route(
                "/bots/{bot_id}/owner-notices/{notice_id}/dismiss",
                post(dismiss_notice),
            )
            .route(
                "/bots/{bot_id}/permissions/{scope}",
                axum::routing::delete(revoke),
            )
            .route(
                "/bots/{bot_id}/permissions/routines/{routine_id}",
                axum::routing::delete(revoke_routine),
            )
            .route(
                "/bots/{bot_id}/permissions/routines/{routine_id}/{kind}",
                axum::routing::delete(revoke_routine_kind),
            ),
    }
}

async fn dismiss_notice(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, notice_id)): ApiPath<(Uuid, Uuid)>,
) -> Result<Json<NoticeResponse>, ApiError> {
    use crate::db::owner_notices::{self, DismissError};
    active_bot(&state, bot_id).await?;
    match owner_notices::dismiss(&state.db, bot_id, notice_id).await {
        Ok(notice) => Ok(Json(NoticeResponse {
            notice: (&notice).into(),
        })),
        Err(DismissError::NotFound) => Err(ApiError::not_found()),
        Err(DismissError::Settled(status)) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "owner_notice_settled",
            format!("This notice is already {}.", status.as_str()),
        )),
        Err(DismissError::Db(err)) => Err(err.into()),
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum AnswerBody {
    Single { choice: String },
    Multiple { choices: Vec<String> },
}

fn settle_error(err: SettleError) -> ApiError {
    match err {
        SettleError::NotFound => ApiError::not_found(),
        SettleError::Settled(status) => ApiError::new(
            StatusCode::CONFLICT,
            "question_settled",
            format!("This question was already {}.", status.as_str()),
        ),
        SettleError::InvalidChoice => ApiError::bad_request(
            "invalid_choice",
            "Choose valid options for this question's selection mode.",
        ),
        SettleError::RoutineChanged => ApiError::new(
            StatusCode::CONFLICT,
            "routine_changed",
            SettleError::RoutineChanged.to_string(),
        ),
        SettleError::InboxNotConnected => ApiError::new(
            StatusCode::CONFLICT,
            "inbox_not_connected",
            SettleError::InboxNotConnected.to_string(),
        ),
        SettleError::Db(err) => err.into(),
    }
}

/// The owner submits a selection. A retry of the same answer succeeds without
/// changing anything; a stale card answering a settled question gets 409.
async fn answer(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, question_id)): ApiPath<(Uuid, Uuid)>,
    ApiJson(body): ApiJson<AnswerBody>,
) -> Result<Json<QuestionSettlement>, ApiError> {
    let answer = match body {
        AnswerBody::Single { choice } => Answer::Single(choice),
        AnswerBody::Multiple { choices } => Answer::Multiple(choices),
    };
    let settled = match owner_questions::answer(&state.db, bot_id, question_id, &answer)
        .await
        .map_err(settle_error)?
    {
        AnswerOutcome::Settled(settled) => settled,
        AnswerOutcome::RuleRefreshed => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "rule_changed",
                "This rule section changed while the card was open. Review the updated diff before approving.",
            ));
        }
        AnswerOutcome::RuleWithdrawn { requeued } => {
            if requeued {
                state.scheduler.wake();
            }
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "rule_changed",
                "This rule section changed while the card was open. Nothing was saved.",
            ));
        }
    };
    if settled.requeued {
        state.scheduler.wake();
    }
    Ok(Json(QuestionSettlement {
        question: (&settled.question).into(),
        requeued: settled.requeued,
    }))
}

async fn permissions(
    State(state): State<Arc<AppState>>,
    ApiPath(bot_id): ApiPath<Uuid>,
) -> Result<Json<Permissions>, ApiError> {
    active_bot(&state, bot_id).await?;
    let (permissions, routine_grants) = tokio::join!(
        owner_questions::permissions(&state.db, bot_id),
        owner_questions::routine_grants(&state.db, bot_id),
    );
    Ok(Json(Permissions {
        permissions: permissions?.iter().map(Into::into).collect(),
        routine_grants: routine_grants?.iter().map(Into::into).collect(),
    }))
}

async fn revoke_routine(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, routine_id)): ApiPath<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    revoke_routine_grant(&state, bot_id, routine_id, None).await
}

async fn revoke_routine_kind(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, routine_id, kind)): ApiPath<(Uuid, Uuid, String)>,
) -> Result<StatusCode, ApiError> {
    let kind = crate::app::questions::ApprovalKind::parse(&kind).ok_or_else(ApiError::not_found)?;
    revoke_routine_grant(&state, bot_id, routine_id, Some(kind.into())).await
}

async fn revoke_routine_grant(
    state: &AppState,
    bot_id: Uuid,
    routine_id: Uuid,
    kind: Option<crate::app::questions::Kind>,
) -> Result<StatusCode, ApiError> {
    active_bot(state, bot_id).await?;
    if owner_questions::revoke_routine_grant(&state.db, bot_id, routine_id, kind).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

async fn revoke(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, scope)): ApiPath<(Uuid, String)>,
) -> Result<StatusCode, ApiError> {
    active_bot(&state, bot_id).await?;
    if owner_questions::revoke_permission(&state.db, bot_id, &scope).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}
