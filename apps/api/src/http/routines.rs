//! Routines over MCP (the bot manages its own, for an owner request) and
//! the owner's routes (list, switch one on or off, choose its model, and
//! delete one). A model the bot names is resolved best effort: one it
//! cannot resolve never blocks saving, the routine inherits the bot's model
//! and keeps the request for the owner to see.

use crate::db::bots::{self, BotStatus};
use crate::http::tool_result::{self, Done, Refusal, ToolResult};
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::Utc;
use else_wire::routines::{Routine as WireRoutine, RoutineEnvelope, RoutineRuns, Routines};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::error::{ApiError, ApiJson, ApiPath};
use super::{AppState, Routes};
use crate::app::providers::{Availability, Profile, default_profiles};
use crate::app::routines::{
    ActiveHours, DEFAULT_TIMEZONE, InvalidRoutine, MAX_CHECK_BYTES, MAX_NAME_CHARS, MAX_PER_BOT,
    MAX_PROMPT_BYTES, MAX_REMINDER_DAYS, ModelSetting, RoutineCheck, RoutineModel, RoutineName,
    RoutinePrompt, Schedule, When, match_model,
};
use crate::db::routines::{
    self, By, Caller, CheckPatch, Dismiss, NewRoutine, Patch, Routine, RoutineError,
};
use crate::grants::Grant;

pub fn routes() -> Routes {
    Routes {
        open: Router::new()
            .route("/bots/{bot_id}/routines", get(owner_list))
            .route("/bots/{bot_id}/routines/{routine_id}/runs", get(owner_runs)),
        gated: Router::new()
            .route(
                "/bots/{bot_id}/routines/{routine_id}",
                patch(owner_update).delete(owner_delete),
            )
            .route(
                "/bots/{bot_id}/routines/{routine_id}/retry",
                post(owner_retry),
            ),
    }
}

impl From<RoutineError> for ApiError {
    fn from(err: RoutineError) -> Self {
        match err {
            RoutineError::NotFound => ApiError::not_found(),
            RoutineError::BotDeleted => super::turns::bot_deleted(),
            RoutineError::Invalid(err) => ApiError::bad_request("invalid_input", err.to_string()),
            RoutineError::Db(err) => err.into(),
            RoutineError::NothingToRetry => conflict("nothing_to_retry", err),
            RoutineError::AlreadyRunning => conflict("already_running", err),
            RoutineError::ProviderUnavailable => conflict("provider_unavailable", err),
            RoutineError::QueueFull => conflict("queue_full", err),
            RoutineError::FailuresChanged => conflict("failures_changed", err),
            other => conflict("conflict", other),
        }
    }
}

fn conflict(code: &'static str, err: RoutineError) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, err.to_string())
}

fn code(err: &RoutineError) -> &'static str {
    match err {
        RoutineError::NotAllowed => "NOT_ALLOWED",
        RoutineError::NotRunning => "NOT_RUNNING",
        RoutineError::NotFound => "NOT_FOUND",
        RoutineError::BotDeleted => "BOT_DELETED",
        RoutineError::NameTaken => "NAME_TAKEN",
        RoutineError::Conflict => "CREATE_CONFLICT",
        RoutineError::Limit => "LIMIT_REACHED",
        RoutineError::AlreadyRunning => "ALREADY_RUNNING",
        RoutineError::QueueFull => "QUEUE_FULL",
        RoutineError::ProviderUnavailable => "PROVIDER_UNAVAILABLE",
        RoutineError::NothingToRetry => "NOTHING_TO_RETRY",
        RoutineError::FailuresChanged => "FAILURES_CHANGED",
        RoutineError::Invalid(_) => "INVALID_ROUTINE",
        RoutineError::Db(_) => "UNAVAILABLE",
    }
}

async fn owner_list(
    State(state): State<Arc<AppState>>,
    ApiPath(bot_id): ApiPath<Uuid>,
) -> Result<Json<Routines>, ApiError> {
    let mut tx = state.db.begin().await?;
    match bots::status(&mut *tx, bot_id).await? {
        None => return Err(ApiError::not_found()),
        Some(BotStatus::Active) => {}
        Some(_) => return Err(super::turns::bot_deleted()),
    }
    let list = routines::list(&mut tx, bot_id).await?;
    tx.commit().await?;
    Ok(Json(Routines {
        routines: list.iter().map(WireRoutine::from).collect(),
    }))
}

/// A routine's latest runs, which the list leaves out so each `bot.updated`
/// stays small.
async fn owner_runs(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, routine_id)): ApiPath<(Uuid, Uuid)>,
) -> Result<Json<RoutineRuns>, ApiError> {
    let mut tx = state.db.begin().await?;
    match bots::status(&mut *tx, bot_id).await? {
        None => return Err(ApiError::not_found()),
        Some(BotStatus::Active) => {}
        Some(_) => return Err(super::turns::bot_deleted()),
    }
    let runs = routines::recent_runs(&mut tx, bot_id, routine_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    tx.commit().await?;
    Ok(Json(RoutineRuns {
        runs: runs.iter().map(Into::into).collect(),
    }))
}

/// `Some(None)` for an explicit `null`; a missing field stays `None`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerPatch {
    enabled: Option<bool>,
    /// A complete choice, or `null` to inherit the bot's model again.
    #[serde(default, deserialize_with = "present")]
    model: Option<Option<super::settings::ProfileRequest>>,
    /// Forget the routine's failed runs.
    #[serde(default)]
    dismiss_failures: bool,
    /// The routine's `failure_revision` when the owner saw the failures;
    /// a failure recorded since refuses the dismissal.
    #[serde(default)]
    failures_seen: Option<i64>,
    quiet: Option<bool>,
}

async fn owner_update(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, routine_id)): ApiPath<(Uuid, Uuid)>,
    ApiJson(body): ApiJson<OwnerPatch>,
) -> Result<Json<RoutineEnvelope>, ApiError> {
    let model = match body.model {
        None => None,
        Some(None) => Some(ModelSetting::Inherit { requested: None }),
        Some(Some(choice)) => {
            let provider_id = super::settings::validate_choice(&state, &choice)?;
            Some(ModelSetting::Own(RoutineModel {
                provider_id: provider_id.to_owned(),
                profile: choice.profile(),
            }))
        }
    };
    let patch = Patch {
        enabled: body.enabled,
        model,
        quiet: body.quiet,
        dismiss_failures: match (body.dismiss_failures, body.failures_seen) {
            (false, _) => Dismiss::Keep,
            (true, None) => Dismiss::Any,
            (true, Some(seen)) => Dismiss::Seen(seen),
        },
        ..Patch::default()
    };
    let (routine, _) = routines::update(
        &state.db,
        By::Owner { bot_id },
        routine_id,
        patch,
        None,
        Utc::now(),
    )
    .await?;
    Ok(Json(RoutineEnvelope {
        routine: WireRoutine::from(&routine),
        queued: None,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetryRequest {
    request_id: Uuid,
}

/// Run a routine whose last run failed, or that else.bot paused, now; a
/// success switches a paused routine back on. Repeating a request returns
/// its run.
async fn owner_retry(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, routine_id)): ApiPath<(Uuid, Uuid)>,
    ApiJson(body): ApiJson<RetryRequest>,
) -> Result<Json<RoutineEnvelope>, ApiError> {
    let by = routines::RunNow::Resume {
        bot_id,
        request_id: body.request_id,
    };
    let (routine, queued) =
        routines::run_now(&state.db, &state.registry, by, routine_id, Utc::now())
            .await
            .map_err(|err| ApiError::from(err).with_request_id(body.request_id))?;
    if queued {
        state.scheduler.wake();
    }
    Ok(Json(RoutineEnvelope {
        routine: WireRoutine::from(&routine),
        queued: Some(queued),
    }))
}

async fn owner_delete(
    State(state): State<Arc<AppState>>,
    ApiPath((bot_id, routine_id)): ApiPath<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    let now_deleted = routines::delete(&state.db, By::Owner { bot_id }, routine_id).await?;
    Ok(Json(json!({ "routine_id": routine_id, "deleted": true,
                    "already_deleted": !now_deleted })))
}

fn caller(grant: &Grant) -> Caller {
    Caller {
        bot_id: grant.bot_id,
        conversation_id: grant.conversation_id,
        turn_id: grant.turn_id,
    }
}

impl From<RoutineError> for Refusal {
    fn from(err: RoutineError) -> Self {
        if let RoutineError::Db(err) = &err {
            tracing::warn!(error = %err, "a routine tool failed");
        }
        let code = code(&err);
        let message = match err {
            RoutineError::Db(_) => {
                "routines are unavailable right now; try again shortly.".to_owned()
            }
            other => other.to_string(),
        };
        Refusal::coded(code, message)
    }
}

/// A routine as its bot reads it. Any-time hours read back as "always", the
/// value the tools accept; bots read null as the working-hours default.
fn tool_routine_json(routine: &Routine) -> Value {
    let mut json = json!(WireRoutine::from(routine));
    if routine.run_at.is_none() && routine.active_hours.is_none() {
        json["active_hours"] = json!("always");
    }
    json
}

/// Guidance to tell the owner about the Vault entries a saved check reads.
fn vault_next(routine: &Routine) -> Option<String> {
    let entries = routine.check.as_ref()?.secrets();
    (!entries.is_empty()).then(|| {
        format!(
            "Tell the owner that its check reads the Vault {} {} each time the routine runs, \
             and how often that is.",
            if entries.len() == 1 {
                "entry"
            } else {
                "entries"
            },
            entries.join(", ")
        )
    })
}

fn invalid(message: &str) -> Refusal {
    Refusal::coded("INVALID_ARGUMENTS", message)
}

fn annotations(read_only: bool, destructive: bool) -> Value {
    json!({ "readOnlyHint": read_only, "destructiveHint": destructive,
            "idempotentHint": true, "openWorldHint": false })
}

fn fields() -> Value {
    json!({
        "name": { "type": "string", "minLength": 1, "maxLength": MAX_NAME_CHARS,
                  "description": "Short display name, unique among your routines." },
        "prompt": { "type": "string", "minLength": 1, "maxLength": MAX_PROMPT_BYTES,
                    "description": "The complete task to run each time, self-contained: you \
                        will read it later without this conversation." },
        "check": { "type": "string", "minLength": 1, "maxLength": MAX_CHECK_BYTES,
                   "description": "Read-only shell command your computer runs before each run; \
                       it may make local else-mcp calls. Exit 0 with no output skips the run; \
                       other output or a non-zero exit runs the task with it." },
        "check_secrets": { "type": "array", "maxItems": 4, "uniqueItems": true,
                   "items": { "type": "string", "pattern": "^[a-z][a-z0-9_-]{0,39}$" },
                   "description": "Vault entry names (see computer_secrets) whose variables the \
                       check gets. Read them from the environment; never print them." },
        "cron": { "type": "string",
                  "description": "Standard five-field cron: minute hour day-of-month month \
                      day-of-week, digits with * , - / only (for example 0 9 * * 1-5 for \
                      weekdays at 09:00). Day-of-week 0 or 7 is Sunday." },
        "timezone": { "type": "string",
                      "description": "IANA time zone the cron and active hours are read in, \
                          such as Europe/Paris. Omit it to use the time zone of the owner's \
                          desktop app (UTC if it never reported one)." },
        "active_hours": {
            "description": "When runs may start; omit it for weekdays 08:00 to 18:00. Pass \"always\" only when \
                the owner asks for nights or weekends; otherwise the days and hours asked. End is \
                excluded, after start.",
            "oneOf": [
                { "type": "string", "enum": ["always"] },
                { "type": "object",
                  "properties": {
                      "days": { "type": "array", "minItems": 1, "uniqueItems": true,
                                "items": { "type": "string",
                                           "enum": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] } },
                      "start": { "type": "string", "description": "HH:MM, 24-hour." },
                      "end": { "type": "string", "description": "HH:MM, 24-hour." },
                  },
                  "required": ["days", "start", "end"],
                  "additionalProperties": false },
            ],
        },
        "quiet": { "type": "boolean",
                   "description": "Only when the owner wants no message when a run has nothing \
                       to report. A quiet run may end with no_news instead of a report." },
        "model": { "type": "string", "maxLength": MAX_MODEL_CHARS,
                   "description": "Only when the owner asks for a specific model: its ID or name, such as gpt-6.1-sol \
                       or Claude Opus 5.5. Omit it to use your model. An unmatched name still saves on your \
                       model, and the result says so." },
        "provider_id": { "type": "string",
                         "description": format!(
                             "With model, only when the owner named the provider ({}).",
                             crate::providers::definitions::id_list()
                         ) },
        "reasoning_effort": { "type": "string",
                              "description": "With model, only when the owner asked for one \
                                  (low, medium, high, xhigh, max). Defaults to your usual \
                                  effort for that provider." },
        "service_tier": { "type": "string",
                          "description": "With model, only when the owner asked: priority is \
                              the Fast tier, default the standard one." },
    })
}

pub(super) const MAX_MODEL_CHARS: usize = 100;

/// A model a bot asked for, as sent: for a routine or a bot it creates.
pub(super) struct ModelRequest<'a> {
    pub(super) model: &'a str,
    pub(super) provider_id: Option<&'a str>,
    pub(super) reasoning_effort: Option<&'a str>,
    pub(super) service_tier: Option<&'a str>,
}

impl ModelRequest<'_> {
    pub(super) fn key(&self) -> String {
        [
            "model",
            self.model,
            self.provider_id.unwrap_or(""),
            self.reasoning_effort.unwrap_or(""),
            self.service_tier.unwrap_or(""),
        ]
        .join("\0")
    }

    pub(super) fn requested(&self) -> String {
        self.model
            .trim()
            .replace('\0', "")
            .chars()
            .take(MAX_MODEL_CHARS)
            .collect()
    }
}

/// The provider and profile `request` names, or why it cannot be used.
/// Reasoning effort and service tier the bot did not name come from
/// `bot_id`'s effective profile for that provider (the installation's for
/// a bot not created yet), else the provider's seeded default, else the
/// provider's own catalog; the adapter validates them.
pub(super) async fn resolve(
    state: &AppState,
    bot_id: Option<Uuid>,
    request: &ModelRequest<'_>,
) -> Result<RoutineModel, String> {
    let registry = &state.registry;
    let providers: Vec<_> = registry
        .all()
        .iter()
        .filter(|p| p.uses_profile())
        .filter(|p| request.provider_id.is_none_or(|id| p.id() == id))
        .collect();
    let catalogs: Vec<_> = providers.iter().map(|p| (p.id(), p.catalog())).collect();
    let listed: Vec<_> = catalogs
        .iter()
        .map(|(id, catalog)| (*id, catalog.ids()))
        .collect();
    let Some((provider_id, model)) = match_model(request.model, &listed) else {
        let known: Vec<&str> = listed.iter().flat_map(|(_, m)| m.iter().copied()).collect();
        return Err(if known.is_empty() {
            "no provider here offers a model choice".to_owned()
        } else {
            format!(
                "it does not name exactly one available model ({})",
                known.join(", ")
            )
        });
    };
    let (Some(provider), Some(entry)) = (
        providers.iter().find(|p| p.id() == provider_id),
        catalogs
            .iter()
            .find(|(id, _)| *id == provider_id)
            .and_then(|(_, catalog)| catalog.model(model)),
    ) else {
        return Err("no provider here offers a model choice".to_owned());
    };
    if let Availability::Unavailable(why) =
        crate::providers::availability_now(provider.as_ref()).await
    {
        return Err(format!("{} is unavailable: {why}", provider.label()));
    }
    let saved = match state.db.acquire().await {
        Ok(mut conn) => match bot_id {
            Some(bot_id) => {
                crate::db::bot_profiles::effective(&mut conn, bot_id, provider_id).await
            }
            None => crate::db::bot_profiles::installation(&mut conn, provider_id).await,
        }
        .ok()
        .flatten()
        .map(|(_, profile)| profile.0),
        Err(_) => None,
    }
    .or_else(|| {
        default_profiles()
            .into_iter()
            .find(|(id, _)| *id == provider_id)
            .map(|(_, profile)| profile)
    });
    let pick = |asked: Option<&str>, saved: Option<&str>, values: &[String], usual: &str| {
        let offered = |v: &str| values.iter().any(|value| value == v);
        asked
            .or(saved.filter(|v| offered(v)))
            .or(offered(usual).then_some(usual))
            .or(values.first().map(String::as_str))
            .map(str::to_owned)
    };
    let (Some(reasoning_effort), Some(service_tier)) = (
        pick(
            request.reasoning_effort,
            saved.as_ref().map(|p| p.reasoning_effort.as_str()),
            &entry.efforts,
            "medium",
        ),
        pick(
            request.service_tier,
            saved.as_ref().map(|p| p.service_tier.as_str()),
            &entry.tiers,
            "default",
        ),
    ) else {
        return Err(format!(
            "{} lists no reasoning efforts or service tiers",
            provider.label()
        ));
    };
    let profile = Profile {
        model: model.to_owned(),
        reasoning_effort,
        service_tier,
    };
    provider.validate_profile(&profile)?;
    Ok(RoutineModel {
        provider_id: provider_id.to_owned(),
        profile,
    })
}

fn describe_model(setting: &ModelSetting) -> String {
    match setting {
        ModelSetting::Own(own) => format!(
            "Each run uses {} on {} ({} reasoning, {} tier); your own model is unchanged.",
            own.profile.model,
            own.provider_id,
            own.profile.reasoning_effort,
            own.profile.service_tier,
        ),
        ModelSetting::Inherit { requested: None } => "Each run uses your current model.".to_owned(),
        ModelSetting::Inherit {
            requested: Some(requested),
        } => format!(
            "The model \"{requested}\" was not applied. The routine runs on your current model. \
             Tell the owner they can choose its model in Bot details > Routines.",
        ),
    }
}

async fn model_setting(
    state: &AppState,
    bot_id: Uuid,
    request: &ModelRequest<'_>,
) -> (ModelSetting, String) {
    match resolve(state, Some(bot_id), request).await {
        Ok(own) => {
            let setting = ModelSetting::Own(own);
            let note = describe_model(&setting);
            (setting, note)
        }
        Err(reason) => {
            let requested = request.requested();
            let note = format!(
                "The model \"{requested}\" was not applied: {reason}. The routine is saved and \
                 runs on your current model. Tell the owner, and that they can choose its model \
                 in Bot details > Routines."
            );
            (
                ModelSetting::Inherit {
                    requested: Some(requested),
                },
                note,
            )
        }
    }
}

const EXTRAS_NEED_MODEL: &str = "provider_id, reasoning_effort, and service_tier apply only together with model; they were \
     ignored.";

pub fn create_schema() -> Value {
    json!({
        "description": "Save one of your own recurring tasks; it runs on a schedule in your \
            conversation with the owner. Each run gives you the prompt as a scheduled routine \
            task; you do it and report the results to the owner. Returns the routine with its \
            next run time. Repeating the same call in this request returns the same routine; \
            other settings for the same name conflict.",
        "inputSchema": {
            "type": "object",
            "properties": fields(),
            "required": ["name", "prompt", "cron"],
            "additionalProperties": false,
        },
        "annotations": annotations(false, false),
    })
}

pub fn list_schema() -> Value {
    json!({
        "description": "List your routines with their schedule, time zone, whether each is \
            enabled, the next run time, and the last run's outcome.",
        "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        "annotations": annotations(true, false),
    })
}

pub fn update_schema() -> Value {
    let mut properties = fields();
    properties["routine_id"] = json!({ "type": "string", "format": "uuid" });
    properties["model"]["type"] = json!(["string", "null"]);
    properties["model"]["description"] = json!(
        "Only when the owner asks to change the model: its ID or name, or null for your own \
         model. Omit it to keep the current one. An unmatched name is not guessed: your model \
         is used, and the result says so."
    );
    properties["active_hours"]["description"] = json!(
        "When runs may start; omit it to keep the current hours. Pass \"always\" only when \
         the owner asks for nights or weekends; otherwise the days and hours asked. End is \
         excluded, after start."
    );
    properties["check"]["type"] = json!(["string", "null"]);
    properties["check"]["description"] = json!(
        "Read-only shell command run before each run; it may make local else-mcp calls. Exit \
         0 with no output skips the run; other output or a non-zero exit runs the task with \
         it. null removes it."
    );
    properties["enabled"] = json!({ "type": "boolean",
        "description": "False pauses future runs; true resumes counting from now." });
    json!({
        "description": "Change one of your routines: pass only the fields to set. Setting the \
            values it already has changes nothing.",
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": ["routine_id"],
            "additionalProperties": false,
        },
        "annotations": annotations(false, false),
    })
}

pub fn delete_schema() -> Value {
    json!({
        "description": "Delete one of your routines. It never runs again; a run already in \
            progress finishes.",
        "inputSchema": {
            "type": "object",
            "properties": { "routine_id": { "type": "string", "format": "uuid" } },
            "required": ["routine_id"],
            "additionalProperties": false,
        },
        "annotations": annotations(false, true),
    })
}

pub fn run_schema() -> Value {
    json!({
        "description": "Run one of your routines now, when the owner asks to run, rerun, or \
            retry it. Its schedule, active hours, and enabled state stay as they are. The run \
            starts after your current reply and reports to the owner like a scheduled run, so \
            tell the owner it is queued and do not do its task yourself. Repeating the call in \
            this request returns the same run.",
        "inputSchema": {
            "type": "object",
            "properties": { "routine_id": { "type": "string", "format": "uuid" } },
            "required": ["routine_id"],
            "additionalProperties": false,
        },
        "annotations": annotations(false, false),
    })
}

pub fn reminder_schema() -> Value {
    json!({
        "description": "Save a one-off task that runs once at a set time in your conversation \
            with the owner, such as \"in 6 hours, check on Scout\" or \"tomorrow at 9\". The \
            run gives you the prompt; do it and report. It leaves the list once it succeeds. \
            routine_list, routine_update, and routine_delete manage it.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": { "type": "string", "minLength": 1, "maxLength": MAX_NAME_CHARS,
                          "description": "Short display name, unique among your routines and \
                              reminders." },
                "prompt": { "type": "string", "minLength": 1, "maxLength": MAX_PROMPT_BYTES,
                            "description": "The complete task to do then, self-contained: you \
                                will read it later without this conversation." },
                "in_minutes": { "type": "integer", "minimum": 1,
                                "maximum": MAX_REMINDER_DAYS * 24 * 60,
                                "description": "Minutes from now, for a delay such as in 6 \
                                    hours (360). Pass this or at." },
                "at": { "type": "string",
                        "description": "Local date and time YYYY-MM-DDTHH:MM in timezone, for a \
                            time such as tomorrow at 09:00. Pass this or in_minutes." },
                "timezone": { "type": "string",
                              "description": "IANA time zone for at, such as Europe/Paris. \
                                  Omit it to use the owner's." },
            },
            "required": ["name", "prompt"],
            "additionalProperties": false,
        },
        "annotations": annotations(false, false),
    })
}

/// `active_hours` as a bot sends it.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum HoursArg {
    Always(String),
    Window(WindowArg),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WindowArg {
    days: Vec<String>,
    start: String,
    end: String,
}

impl HoursArg {
    fn parse(&self) -> Result<Option<ActiveHours>, InvalidRoutine> {
        match self {
            Self::Always(word) if word == "always" => Ok(None),
            Self::Always(_) => Err(InvalidRoutine::ActiveHours),
            Self::Window(WindowArg { days, start, end }) => {
                ActiveHours::parse(days, start, end).map(Some)
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArgs {
    name: String,
    prompt: String,
    check: Option<String>,
    check_secrets: Option<Vec<String>>,
    cron: String,
    timezone: Option<String>,
    active_hours: Option<HoursArg>,
    model: Option<String>,
    provider_id: Option<String>,
    reasoning_effort: Option<String>,
    service_tier: Option<String>,
    #[serde(default)]
    quiet: bool,
}

fn parse_new(
    args: &CreateArgs,
    timezone: Option<&str>,
    now: chrono::DateTime<Utc>,
) -> Result<(RoutineName, RoutinePrompt, Option<RoutineCheck>, Schedule), RoutineError> {
    let hours = match &args.active_hours {
        None => Some(ActiveHours::WORKING),
        Some(arg) => arg.parse()?,
    };
    Ok((
        RoutineName::parse(&args.name)?,
        RoutinePrompt::parse(&args.prompt)?,
        match (&args.check, &args.check_secrets) {
            (Some(check), secrets) => Some(RoutineCheck::parse(
                check,
                secrets.as_deref().unwrap_or_default(),
            )?),
            (None, Some(_)) => return Err(InvalidRoutine::SecretsWithoutCheck.into()),
            (None, None) => None,
        },
        Schedule::parse_due(&args.cron, timezone, hours, now)?,
    ))
}

pub(crate) async fn create(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let args: CreateArgs = tool_result::args(args, || {
        invalid(
            "pass name, prompt, and cron as strings, and optionally check, timezone, \
             active_hours, and model with provider_id, reasoning_effort, and service_tier.",
        )
    })?;
    let now = Utc::now();
    let owner_timezone = match &args.timezone {
        Some(_) => None,
        None => match crate::db::installation::owner_timezone(&state.db).await {
            Ok(zone) => zone,
            Err(err) => return Err(Refusal::from(RoutineError::from(err))),
        },
    };
    let timezone = args.timezone.as_deref().or(owner_timezone.as_deref());
    let (name, prompt, check, schedule) = match parse_new(&args, timezone, now) {
        Ok(parsed) => parsed,
        Err(err) => return Err(Refusal::from(err)),
    };
    let request = args.model.as_deref().map(|model| ModelRequest {
        model,
        provider_id: args.provider_id.as_deref(),
        reasoning_effort: args.reasoning_effort.as_deref(),
        service_tier: args.service_tier.as_deref(),
    });
    let (model, model_note) = match &request {
        Some(request) => {
            let (setting, note) = model_setting(state, grant.bot_id, request).await;
            (setting, Some(note))
        }
        None => {
            let extras = args.provider_id.is_some()
                || args.reasoning_effort.is_some()
                || args.service_tier.is_some();
            (
                ModelSetting::Inherit { requested: None },
                extras.then(|| EXTRAS_NEED_MODEL.to_owned()),
            )
        }
    };
    let model_request = request.as_ref().map(ModelRequest::key);
    let new = NewRoutine {
        name: &name,
        prompt: &prompt,
        check: check.as_ref(),
        schedule: &schedule,
        requested_timezone: args.timezone.as_deref(),
        model: &model,
        model_request: model_request.as_deref(),
        when_request: None,
        quiet: args.quiet,
    };
    match routines::create(&state.db, caller(grant), new, now).await {
        Ok((routine, created)) => {
            let model_note = if routine.model == model {
                model_note
            } else {
                Some(describe_model(&routine.model))
            };
            let next = if routine.deleted {
                "This routine was deleted; do not create it again unless the owner asks."
            } else if timezone.is_none() {
                "Saved. It runs in UTC because no timezone was given; tell the owner the \
                 schedule and next run time, and offer to set their time zone."
            } else if args.active_hours.is_none() {
                "Saved. It starts runs only Monday to Friday, 08:00 to 18:00, the owner's \
                 default working hours. Tell the owner the schedule and the next run time, and \
                 that you can run it at night and on weekends if they ask."
            } else {
                "Saved. Tell the owner the schedule and the next run time."
            };
            let next = match vault_next(&routine).filter(|_| !routine.deleted) {
                Some(vault) => format!("{next} {vault}"),
                None => next.to_owned(),
            };
            let log = format!(
                "{} {} ({}) {} {}",
                if created { "created" } else { "existing" },
                routine.name,
                routine.id,
                routine.cron,
                routine.timezone
            );
            let result = json!({
                "routine": tool_routine_json(&routine),
                "created": created,
                "deleted": routine.deleted,
                "next": next,
                "model_note": model_note,
            });
            Ok(Done::json(result).logged(log))
        }
        Err(err) => Err(Refusal::from(err)),
    }
}

pub(crate) async fn list(state: &AppState, grant: &Grant) -> ToolResult {
    let listed = async {
        let mut conn = state.db.acquire().await?;
        routines::list(&mut conn, grant.bot_id).await
    }
    .await;
    match listed {
        Ok(list) => {
            let log = format!("{} routines", list.len());
            let result = json!({
                "routines": list.iter().map(tool_routine_json).collect::<Vec<_>>(),
                "limit": MAX_PER_BOT,
                "default_timezone": DEFAULT_TIMEZONE,
            });
            Ok(Done::json(result).logged(log))
        }
        Err(err) => Err(Refusal::from(RoutineError::from(err))),
    }
}

/// Serialized, it names a call for retries; `check` and `model` skip when
/// absent so the hash tells keeping them from removing them (`null`).
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    routine_id: Uuid,
    name: Option<String>,
    prompt: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    check: Option<Option<String>>,
    check_secrets: Option<Vec<String>>,
    cron: Option<String>,
    timezone: Option<String>,
    active_hours: Option<HoursArg>,
    enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    model: Option<Option<String>>,
    provider_id: Option<String>,
    reasoning_effort: Option<String>,
    service_tier: Option<String>,
    quiet: Option<bool>,
}

fn parse_patch(args: &UpdateArgs) -> Result<Patch, RoutineError> {
    Ok(Patch {
        name: args.name.as_deref().map(RoutineName::parse).transpose()?,
        prompt: args
            .prompt
            .as_deref()
            .map(RoutinePrompt::parse)
            .transpose()?,
        check: match (&args.check, &args.check_secrets) {
            (Some(None), Some(_)) => return Err(InvalidRoutine::SecretsWithoutCheck.into()),
            (Some(None), None) => Some(CheckPatch::Remove),
            (Some(Some(command)), secrets) => Some(CheckPatch::Set {
                command: Some(command.clone()),
                secrets: secrets.clone(),
            }),
            (None, Some(secrets)) => Some(CheckPatch::Set {
                command: None,
                secrets: Some(secrets.clone()),
            }),
            (None, None) => None,
        },
        cron: args.cron.clone(),
        timezone: args.timezone.clone(),
        active_hours: args
            .active_hours
            .as_ref()
            .map(HoursArg::parse)
            .transpose()?,
        enabled: args.enabled,
        model: None,
        quiet: args.quiet,
        dismiss_failures: Dismiss::Keep,
    })
}

pub(crate) async fn update(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let args: UpdateArgs = tool_result::args(args, || {
        invalid("pass routine_id and only the fields to change, with their types.")
    })?;
    let mut patch = match parse_patch(&args) {
        Ok(patch) => patch,
        Err(err) => return Err(Refusal::from(err)),
    };
    let extras = args.provider_id.is_some()
        || args.reasoning_effort.is_some()
        || args.service_tier.is_some();
    let model_note = match &args.model {
        Some(Some(model)) => {
            let request = ModelRequest {
                model,
                provider_id: args.provider_id.as_deref(),
                reasoning_effort: args.reasoning_effort.as_deref(),
                service_tier: args.service_tier.as_deref(),
            };
            let (setting, note) = model_setting(state, grant.bot_id, &request).await;
            patch.model = Some(setting);
            Some(note)
        }
        Some(None) => {
            patch.model = Some(ModelSetting::Inherit { requested: None });
            Some(if extras {
                EXTRAS_NEED_MODEL.to_owned()
            } else {
                "Each run now uses your current model.".to_owned()
            })
        }
        None => extras.then(|| EXTRAS_NEED_MODEL.to_owned()),
    };
    let request_hash: [u8; 32] =
        Sha256::digest(serde_json::to_vec(&args).expect("arguments serialize")).into();
    match routines::update(
        &state.db,
        By::Turn(caller(grant)),
        args.routine_id,
        patch,
        Some(request_hash),
        Utc::now(),
    )
    .await
    {
        Ok((routine, entries_changed)) => {
            let log = format!(
                "updated {} ({}) {} {} enabled={}",
                routine.name, routine.id, routine.cron, routine.timezone, routine.enabled
            );
            let mut result =
                json!({ "routine": tool_routine_json(&routine), "model_note": model_note });
            if let Some(next) = vault_next(&routine).filter(|_| entries_changed) {
                result["next"] = json!(next);
            }
            Ok(Done::json(result).logged(log))
        }
        Err(err) => Err(Refusal::from(err)),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoutineIdArgs {
    routine_id: Uuid,
}

pub(crate) async fn delete(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let args: RoutineIdArgs = tool_result::args(args, || invalid("pass routine_id."))?;
    match routines::delete(&state.db, By::Turn(caller(grant)), args.routine_id).await {
        Ok(now_deleted) => {
            let log = format!(
                "{} {}",
                if now_deleted {
                    "deleted"
                } else {
                    "already deleted"
                },
                args.routine_id
            );
            let result = json!({ "routine_id": args.routine_id, "deleted": true,
                                 "already_deleted": !now_deleted });
            Ok(Done::json(result).logged(log))
        }
        Err(err) => Err(Refusal::from(err)),
    }
}

pub(crate) async fn run(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let args: RoutineIdArgs = tool_result::args(args, || invalid("pass routine_id."))?;
    match routines::run_now(
        &state.db,
        &state.registry,
        routines::RunNow::Turn(caller(grant)),
        args.routine_id,
        Utc::now(),
    )
    .await
    {
        Ok((routine, queued)) => {
            state.scheduler.wake();
            let log = format!(
                "{} {} ({})",
                if queued { "queued" } else { "already queued" },
                routine.name,
                routine.id
            );
            let result = json!({
                "routine": tool_routine_json(&routine),
                "queued": queued,
                "next": "The run starts after this reply and reports to the owner when it ends. \
                    Tell the owner it is queued; do not run its task yourself.",
            });
            Ok(Done::json(result).logged(log))
        }
        Err(err) => Err(Refusal::from(err)),
    }
}

pub const NO_NEWS: &str = "no_news";

pub fn no_news_schema() -> Value {
    json!({
        "description": "In a run of a quiet routine, record that it has nothing to report, so \
            the owner gets no alert; the run still shows in its history. Only when the run \
            found nothing new and changed nothing. A run that asked the owner or acted outside \
            your computer still reports.",
        "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        "annotations": annotations(false, false),
    })
}

pub(crate) async fn no_news(state: &AppState, grant: &Grant) -> ToolResult {
    match routines::report_no_news(&state.db, grant.turn_id).await {
        Ok(Ok(_)) => Ok(Done::json(json!({
            "report": "no_news",
            "next": "End the run with one short line saying what you checked. If you \
                still ask the owner or act outside your computer in this run, it reports \
                as usual.",
        }))
        .logged("no news")),
        Ok(Err(refusal)) => Err(Refusal::text(
            json!({
                "error": refusal.to_string(),
                "next": "Report to the owner as usual.",
            })
            .to_string(),
        )
        .logged(format!("refused {refusal:?}"))),
        Err(err) => Err(Refusal::from(RoutineError::from(err))),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReminderArgs {
    name: String,
    prompt: String,
    in_minutes: Option<i64>,
    at: Option<String>,
    timezone: Option<String>,
}

impl ReminderArgs {
    fn when(&self) -> Result<(When<'_>, String), InvalidRoutine> {
        match (self.in_minutes, self.at.as_deref()) {
            (Some(minutes), None) => Ok((When::InMinutes(minutes), format!("in {minutes}"))),
            (None, Some(at)) => Ok((When::At(at), format!("at {}", at.trim()))),
            _ => Err(InvalidRoutine::When),
        }
    }
}

pub(crate) async fn create_reminder(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    let args: ReminderArgs = tool_result::args(args, || {
        invalid(
            "pass name and prompt as strings, and in_minutes as a whole number or at as \
             YYYY-MM-DDTHH:MM, and optionally timezone.",
        )
    })?;
    let now = Utc::now();
    let owner_timezone = match &args.timezone {
        Some(_) => None,
        None => match crate::db::installation::owner_timezone(&state.db).await {
            Ok(zone) => zone,
            Err(err) => return Err(Refusal::from(RoutineError::from(err))),
        },
    };
    let timezone = args.timezone.as_deref().or(owner_timezone.as_deref());
    let parsed = (|| {
        let (when, request) = args.when()?;
        Ok::<_, InvalidRoutine>((
            RoutineName::parse(&args.name)?,
            RoutinePrompt::parse(&args.prompt)?,
            Schedule::once(when, timezone, now)?,
            request,
        ))
    })();
    let (name, prompt, schedule, when_request) = match parsed {
        Ok(parsed) => parsed,
        Err(err) => return Err(Refusal::from(RoutineError::from(err))),
    };
    let model = ModelSetting::Inherit { requested: None };
    let new = NewRoutine {
        name: &name,
        prompt: &prompt,
        check: None,
        schedule: &schedule,
        requested_timezone: args.timezone.as_deref(),
        model: &model,
        model_request: None,
        when_request: Some(&when_request),
        quiet: false,
    };
    match routines::create(&state.db, caller(grant), new, now).await {
        Ok((reminder, created)) => {
            let next = if reminder.deleted {
                "This reminder already ran or was deleted; do not create it again unless the \
                 owner asks."
            } else if timezone.is_none() {
                "Saved. Its time is shown in UTC because the owner's time zone is unknown; tell \
                 the owner when it runs."
            } else {
                "Saved. Tell the owner when it runs, in their time zone."
            };
            let log = format!(
                "{} reminder {} ({}) at {}",
                if created { "created" } else { "existing" },
                reminder.name,
                reminder.id,
                reminder
                    .run_at
                    .map(|at| at.to_rfc3339())
                    .unwrap_or_default()
            );
            let result = json!({
                "reminder": WireRoutine::from(&reminder),
                "runs_at_local": reminder.run_at.map(|at| {
                    crate::app::routine_failures::local_time(at, &reminder.timezone)
                }),
                "created": created,
                "next": next,
            });
            Ok(Done::json(result).logged(log))
        }
        Err(err) => Err(Refusal::from(err)),
    }
}
