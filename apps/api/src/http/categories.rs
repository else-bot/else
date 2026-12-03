//! Owner routes for sidebar categories. Everything under `/v1`
//! needs the owner token, so a task grant can never change them.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::error::{ApiError, ApiJson, ApiPath};
use super::turns::bot_deleted;
use super::{AppState, Routes};
use crate::db::categories::{self, CategoryError, Created};
use else_wire::bots::{BotEnvelope, CategoryEnvelope, CategoryList};

pub fn routes() -> Routes {
    Routes {
        open: Router::new().route("/categories", get(list)),
        gated: Router::new()
            .route("/categories", post(create))
            .route("/categories/order", put(reorder))
            .route("/categories/{category_id}", patch(rename).delete(remove))
            .route("/bots/{bot_id}/category", patch(assign)),
    }
}

impl From<CategoryError> for ApiError {
    fn from(err: CategoryError) -> Self {
        match err {
            CategoryError::InvalidName => ApiError::bad_request("invalid_name", err.to_string()),
            CategoryError::Duplicate => {
                ApiError::new(StatusCode::CONFLICT, "duplicate_category", err.to_string())
            }
            CategoryError::RequestConflict => ApiError::new(
                StatusCode::CONFLICT,
                "request_conflict",
                "This request ID was already used with different input.",
            ),
            CategoryError::OrderChanged => {
                ApiError::new(StatusCode::CONFLICT, "order_changed", err.to_string())
            }
            CategoryError::Gone => {
                ApiError::new(StatusCode::GONE, "category_deleted", err.to_string())
            }
            CategoryError::NotFound => ApiError::new(
                StatusCode::NOT_FOUND,
                "category_not_found",
                "No such category.",
            ),
            CategoryError::BotNotFound => ApiError::not_found(),
            CategoryError::BotDeleted => bot_deleted(),
            CategoryError::Db(err) => err.into(),
        }
    }
}

async fn list(State(state): State<Arc<AppState>>) -> Result<Json<CategoryList>, ApiError> {
    Ok(Json(categories::list_body(
        categories::list(&state.db).await?,
    )))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    request_id: Uuid,
    name: String,
}

async fn create(
    State(state): State<Arc<AppState>>,
    ApiJson(body): ApiJson<CreateBody>,
) -> Result<Response, ApiError> {
    match categories::create(&state.db, body.request_id, &body.name).await {
        Ok(Created::New(category)) => {
            let location = format!("/v1/categories/{}", category.id);
            Ok((
                StatusCode::CREATED,
                [(header::LOCATION, location)],
                Json(CategoryEnvelope::from(category)),
            )
                .into_response())
        }
        Ok(Created::Existing(category)) => {
            Ok(Json(CategoryEnvelope::from(category)).into_response())
        }
        Err(err) => Err(ApiError::from(err).with_request_id(body.request_id)),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderBody {
    category_ids: Vec<Uuid>,
    #[serde(default)]
    request_id: Option<Uuid>,
    /// The order the client saw when it made this one.
    #[serde(default)]
    seen_ids: Option<Vec<Uuid>>,
}

async fn reorder(
    State(state): State<Arc<AppState>>,
    ApiJson(body): ApiJson<OrderBody>,
) -> Result<Json<CategoryList>, ApiError> {
    let mut seen = std::collections::HashSet::new();
    if !body.category_ids.iter().all(|id| seen.insert(*id)) {
        return Err(ApiError::bad_request(
            "invalid_input",
            "List each category at most once.",
        ));
    }
    let request = categories::Reorder {
        ids: &body.category_ids,
        request_id: body.request_id,
        seen: body.seen_ids.as_deref(),
    };
    let categories = categories::reorder(&state.db, request)
        .await
        .map_err(|err| match body.request_id {
            Some(id) => ApiError::from(err).with_request_id(id),
            None => err.into(),
        })?;
    Ok(Json(categories::list_body(categories)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameBody {
    name: String,
}

async fn rename(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(body): ApiJson<RenameBody>,
) -> Result<Json<CategoryEnvelope>, ApiError> {
    let category = categories::rename(&state.db, id, &body.name).await?;
    Ok(Json(CategoryEnvelope::from(category)))
}

async fn remove(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let unassigned = categories::delete(&state.db, id).await?;
    Ok(Json(
        json!({ "deleted": id, "unassigned_bots": unassigned }),
    ))
}

async fn assign(
    State(state): State<Arc<AppState>>,
    ApiPath(bot_id): ApiPath<Uuid>,
    ApiJson(body): ApiJson<Value>,
) -> Result<Json<BotEnvelope>, ApiError> {
    let invalid = || {
        ApiError::bad_request(
            "invalid_input",
            "Send {\"category_id\": \"<uuid>\"} or {\"category_id\": null}.",
        )
    };
    let object = body.as_object().ok_or_else(invalid)?;
    if object.len() != 1 {
        return Err(invalid());
    }
    let category = match object.get("category_id") {
        Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.parse::<Uuid>().map_err(|_| invalid())?),
        _ => return Err(invalid()),
    };
    categories::assign(&state.db, bot_id, category).await?;
    let bot = crate::db::bots::find(&state.db, bot_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(BotEnvelope::from(&bot)))
}
