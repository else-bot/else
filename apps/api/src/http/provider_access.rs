//! Settings → Providers: how each provider CLI reaches its model API.
//! Owner-only like every `/v1` route; task grants never reach it, and no
//! bot tool reads or changes it. Credentials are Vault references: no
//! response carries a key, and the key reaches a CLI only in its launch
//! environment.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use else_wire::provider_access::{
    Credential, List, Mode, Outcome, ProviderAccess, Proxy, Save, SetSwitch, Switch, Test, Tested,
};

use super::error::{ApiError, ApiJson, ApiPath};
use super::{AppState, Routes};
use crate::app::providers::{Availability, Provider};
use crate::db::provider_access::{self, Access, Gateway, SaveError, Stored, SwitchError, Switched};
use crate::db::task_secrets;
use crate::providers::access::{self, BaseUrl, ModelList, Source, Unserved};
use crate::providers::definitions::{self, Definition};

/// The most models one list may add or remove.
const MAX_MODELS: usize = 200;
const MAX_MODEL_CHARS: usize = 200;

pub fn routes() -> Routes {
    Routes {
        open: Router::new().route("/settings/provider-access", get(list)),
        gated: Router::new()
            .route("/settings/provider-access/{provider_id}", put(save))
            .route(
                "/settings/provider-access/{provider_id}/switch",
                put(switch),
            )
            .route("/settings/provider-access/{provider_id}/test", post(test)),
    }
}

fn source(state: &AppState) -> Source {
    Source::new(state.db.clone(), state.secret_key.clone())
}

async fn list(State(state): State<Arc<AppState>>) -> Result<Json<List>, ApiError> {
    let mut stored = provider_access::all(&state.db).await?;
    let mut providers = Vec::new();
    for definition in definitions::DEFINITIONS {
        let Some(provider) = state.registry.get(definition.id) else {
            continue;
        };
        let at = stored.iter().position(|(id, _)| id == definition.id);
        let saved = at.map_or(Stored::UNSAVED, |at| stored.swap_remove(at).1);
        providers.push(view(definition, provider.as_ref(), &saved));
    }
    Ok(Json(List { providers }))
}

/// A provider's settings as the form shows them. `shown_models` is what
/// the gateway's model list keeps of the current listing, also while the
/// provider is direct, so the form previews it before a switch.
fn view(definition: &Definition, provider: &dyn Provider, saved: &Stored) -> ProviderAccess {
    let gateway = saved.access.gateway();
    let (listed_models, shown_models) = match (provider.models(), &definition.proxy) {
        (Some(models), Some(support)) => {
            let list = gateway.map_or(
                ModelList {
                    family: support.family,
                    added: Vec::new(),
                    removed: Vec::new(),
                },
                |gateway| access::model_list(support, gateway),
            );
            (models.listed_ids(), models.preview(&list))
        }
        (Some(models), None) => (
            models.listed_ids(),
            provider
                .catalog()
                .ids()
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ),
        (None, _) => (Vec::new(), Vec::new()),
    };
    let availability = provider.availability();
    ProviderAccess {
        provider: definition.id.to_owned(),
        label: definition.label.to_owned(),
        proxy_supported: definition.proxy.is_some(),
        mode: match saved.access {
            Access::Direct { .. } => Mode::Direct,
            Access::Proxy(_) => Mode::Proxy,
        },
        switch: Some(match saved.switch {
            provider_access::Switch::On => Switch::On,
            provider_access::Switch::Off => Switch::Off,
        }),
        proxy: gateway.map(|gateway| Proxy {
            base_url: gateway.base_url.clone(),
            credential: Credential {
                entry: gateway.entry.clone(),
                variable: gateway.variable.clone(),
            },
            added_models: gateway.added.clone(),
            removed_models: gateway.removed.clone(),
        }),
        revision: saved.revision,
        available: availability == Availability::Available,
        unavailable_reason: match availability {
            Availability::Available => None,
            Availability::Unavailable(why) => Some(why),
        },
        listed_models,
        shown_models,
        url_hint: definition
            .proxy
            .as_ref()
            .map_or("", |support| support.url_hint)
            .to_owned(),
        family_hint: definition
            .proxy
            .as_ref()
            .map_or("", |support| support.family_hint)
            .to_owned(),
    }
}

fn found(
    state: &AppState,
    provider_id: &str,
) -> Result<(&'static Definition, Arc<dyn Provider>), ApiError> {
    let definition = definitions::find(provider_id).ok_or_else(ApiError::not_found)?;
    let provider = state
        .registry
        .get(provider_id)
        .ok_or_else(ApiError::not_found)?
        .clone();
    Ok((definition, provider))
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::bad_request("invalid_provider_access", message)
}

/// The Vault entry and variable exist. Their value is read only at launch.
async fn check_credential(state: &AppState, credential: &Credential) -> Result<(), ApiError> {
    let entries = task_secrets::list(&state.db).await?;
    let entry = entries
        .iter()
        .find(|entry| entry.name == credential.entry)
        .ok_or_else(|| invalid(format!("The Vault has no entry {}.", credential.entry)))?;
    if !entry.env.contains(&credential.variable) {
        return Err(invalid(format!(
            "The Vault entry {} has no variable {}.",
            credential.entry, credential.variable
        )));
    }
    Ok(())
}

fn model_ids(ids: &[String], what: &str) -> Result<Vec<String>, ApiError> {
    if ids.len() > MAX_MODELS {
        return Err(invalid(format!(
            "At most {MAX_MODELS} models can be {what}."
        )));
    }
    let mut kept: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() || id.len() > MAX_MODEL_CHARS || id.contains(char::is_whitespace) {
            return Err(invalid(format!("{id:?} is not a model ID.")));
        }
        if !kept.iter().any(|k| k == id) {
            kept.push(id.to_owned());
        }
    }
    Ok(kept)
}

/// The gateway `proxy` describes. Its credential must be in the Vault only
/// when it will be used: a provider moving back to its login keeps a
/// gateway whose entry is gone.
async fn gateway(state: &AppState, proxy: &Proxy, used: bool) -> Result<Gateway, ApiError> {
    let base = BaseUrl::parse(&proxy.base_url).map_err(invalid)?;
    if used {
        check_credential(state, &proxy.credential).await?;
    }
    Ok(Gateway {
        base_url: base.root().to_owned(),
        entry: proxy.credential.entry.clone(),
        variable: proxy.credential.variable.clone(),
        added: model_ids(&proxy.added_models, "added")?,
        removed: model_ids(&proxy.removed_models, "removed")?,
    })
}

fn conflict() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "revision_conflict",
        "These provider settings changed elsewhere. Reload them and try again.",
    )
}

async fn save(
    State(state): State<Arc<AppState>>,
    ApiPath(provider_id): ApiPath<String>,
    ApiJson(body): ApiJson<Save>,
) -> Result<Json<ProviderAccess>, ApiError> {
    let (definition, provider) = found(&state, &provider_id)?;
    let gateway = match &body.proxy {
        Some(proxy) if definition.proxy.is_some() => {
            Some(gateway(&state, proxy, body.mode == Mode::Proxy).await?)
        }
        Some(_) | None => None,
    };
    let access = match (body.mode, gateway) {
        (Mode::Direct, kept) => Access::Direct { kept },
        (Mode::Proxy, _) if definition.proxy.is_none() => {
            return Err(invalid(format!(
                "{} cannot use a CLIProxyAPI gateway.",
                definition.label
            )));
        }
        (Mode::Proxy, Some(gateway)) => Access::Proxy(gateway),
        (Mode::Proxy, None) => {
            return Err(invalid("CLIProxyAPI needs a base URL and a credential."));
        }
    };
    let expected = body.expected_revision;
    if !(0..i64::MAX).contains(&expected) {
        return Err(invalid("The expected revision is out of range."));
    }
    // A stale save is refused before it can stop a newer route's turns; a
    // repeat of the save that already landed answers with its result.
    let current = provider_access::get(&state.db, &provider_id).await?;
    if current.revision == expected + 1 && current.access == access {
        return Ok(Json(view(definition, provider.as_ref(), &current)));
    }
    if current.revision != expected {
        return Err(conflict());
    }
    // A save that keeps the route (a model list edit) changes no turn.
    let moves = access::route_tag(&current.access) != access::route_tag(&access);
    // One task fences turns, writes, and probes the new route, so a request
    // that goes away midway never leaves a stored route unprobed.
    let (written, result) = tokio::sync::oneshot::channel();
    let change = {
        let (state, provider, provider_id) = (state.clone(), provider.clone(), provider_id.clone());
        tokio::spawn(async move {
            if moves {
                provider.fence();
            }
            let saved = provider_access::save(&state.db, &provider_id, expected, &access).await;
            if let Ok(saved) = &saved {
                access::narrow(&state.registry, &provider_id, saved);
            }
            let _ = written.send(saved);
            if !moves {
                return;
            }
            // Whether or not this write won, its reroute restores readiness
            // and so lists the models of the route now stored. The card shows
            // them when they list in time; otherwise the next load does.
            provider.reroute().await;
            if let Some(listing) = super::refresh_if_available(&state, &provider) {
                let _ = listing.await;
            }
        })
    };
    let saved = result
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|e| match e {
            SaveError::Db(e) => ApiError::from(e),
            SaveError::Conflict { .. } => conflict(),
        })?;
    let _ = tokio::time::timeout(crate::providers::RECHECK_WAIT, change).await;
    tracing::info!(provider = %provider_id, revision = saved.revision, "provider access saved");
    Ok(Json(view(definition, provider.as_ref(), &saved)))
}

/// Turn a provider on or off. Turns already running end on their own;
/// queued ones on a provider turned off fail with that reason.
async fn switch(
    State(state): State<Arc<AppState>>,
    ApiPath(provider_id): ApiPath<String>,
    ApiJson(body): ApiJson<SetSwitch>,
) -> Result<Json<ProviderAccess>, ApiError> {
    let (definition, provider) = found(&state, &provider_id)?;
    let to = match body.switch {
        Switch::On => provider_access::Switch::On,
        Switch::Off => provider_access::Switch::Off,
    };
    // One task writes and probes, so a request that goes away midway never
    // leaves a stored switch the provider does not follow.
    let (written, result) = tokio::sync::oneshot::channel();
    let change = {
        let (state, provider, provider_id) = (state.clone(), provider.clone(), provider_id.clone());
        tokio::spawn(async move {
            let switched = provider_access::switch(
                &state.db,
                &state.registry,
                &provider_id,
                body.expected_revision,
                to,
            )
            .await;
            let changed = matches!(switched, Ok(Switched::Changed(_)));
            let _ = written.send(switched);
            if changed {
                provider.reroute().await;
                if let Some(listing) = super::refresh_if_available(&state, &provider) {
                    let _ = listing.await;
                }
            }
        })
    };
    let (Switched::Changed(saved) | Switched::Already(saved)) = result
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|e| match e {
            SwitchError::Db(e) => ApiError::from(e),
            SwitchError::Conflict { .. } => conflict(),
            SwitchError::NoReplacement => ApiError::new(
                StatusCode::CONFLICT,
                "no_replacement",
                format!(
                    "{} is the server's default, and no other provider is available to \
                     replace it. Set one up first.",
                    definition.label
                ),
            ),
        })?;
    let _ = tokio::time::timeout(crate::providers::RECHECK_WAIT, change).await;
    tracing::info!(provider = %provider_id, switch = ?saved.switch, "provider switched");
    Ok(Json(view(definition, provider.as_ref(), &saved)))
}

async fn test(
    State(state): State<Arc<AppState>>,
    ApiPath(provider_id): ApiPath<String>,
    ApiJson(body): ApiJson<Test>,
) -> Result<Json<Tested>, ApiError> {
    let (definition, provider) = found(&state, &provider_id)?;
    let support = definition.proxy.as_ref().ok_or_else(|| {
        invalid(format!(
            "{} cannot use a CLIProxyAPI gateway.",
            definition.label
        ))
    })?;
    let base = BaseUrl::parse(&body.base_url).map_err(invalid)?;
    check_credential(&state, &body.credential).await?;
    let key = source(&state)
        .key(&body.credential.entry, &body.credential.variable)
        .await
        .map_err(invalid)?;
    let gateway = access::Gateway {
        base: base.clone(),
        key: key.clone(),
    };
    let tested = match gateway.models().await {
        Err(unserved) => Tested {
            outcome: match unserved {
                Unserved::Unreachable(_) => Outcome::Unreachable,
                Unserved::Rejected(_) => Outcome::Rejected,
                Unserved::Unsupported(_) => Outcome::Unsupported,
            },
            message: unserved.message().to_owned(),
        },
        Ok(ids) => {
            let saved = provider_access::get(&state.db, &provider_id).await?;
            let added = saved
                .access
                .gateway()
                .map(|g| g.added.clone())
                .unwrap_or_default();
            let family: Vec<&String> = ids.iter().filter(|id| (support.family)(id)).collect();
            // The operator's model first, which may be another family's;
            // else the provider's own, newest bundled one first.
            let model = match &body.model {
                Some(model) => Some(model.trim().to_owned()).filter(|m| !m.is_empty()),
                None => definition
                    .fallback
                    .iter()
                    .find(|preferred| family.iter().any(|id| id == *preferred))
                    .map(|id| (*id).to_owned())
                    .or_else(|| family.first().map(|id| (*id).clone()))
                    .or_else(|| added.into_iter().next()),
            };
            match model {
                None => Tested {
                    outcome: Outcome::Unsupported,
                    message: format!(
                        "The gateway answered but lists none of {}'s own models. {}",
                        definition.label, support.family_hint
                    ),
                },
                Some(model) => tried(
                    definition,
                    &base,
                    &model,
                    &key,
                    provider.try_gateway(gateway, &model).await,
                ),
            }
        }
    };
    Ok(Json(tested))
}

/// How the CLI's request through the gateway ended. Its error text is the
/// CLI's own, with the key removed.
fn tried(
    definition: &Definition,
    base: &BaseUrl,
    model: &str,
    key: &str,
    result: Result<(), String>,
) -> Tested {
    let label = definition.label;
    match result {
        Ok(()) => Tested {
            outcome: Outcome::Connected,
            message: format!("{label} ran a request through {} on {model}.", base.root()),
        },
        Err(why) => {
            let why = if key.is_empty() {
                why
            } else {
                why.replace(key, "[redacted]")
            };
            let refused = [
                "401",
                "403",
                "unauthorized",
                "invalid api key",
                "refused the credential",
            ]
            .iter()
            .any(|sign| why.to_lowercase().contains(sign));
            if refused {
                Tested {
                    outcome: Outcome::Rejected,
                    message: format!(
                        "The gateway refused the credential when {label} used it: {why}"
                    ),
                }
            } else {
                Tested {
                    outcome: Outcome::Unsupported,
                    message: format!(
                        "The gateway answered, but {label} could not run {model} through it: {why}"
                    ),
                }
            }
        }
    }
}

/// A Vault entry changed: providers whose gateway key comes from it read
/// it again, so a rotated key takes effect without a restart.
pub(super) fn vault_changed(state: &Arc<AppState>, entry: &str) {
    let (state, entry) = (state.clone(), entry.to_owned());
    tokio::spawn(async move {
        let Ok(stored) = provider_access::all(&state.db).await else {
            return;
        };
        for (provider_id, stored) in stored {
            let uses = matches!(&stored.access, Access::Proxy(g) if g.entry == entry);
            if let (true, Some(provider)) = (uses, state.registry.get(&provider_id)) {
                super::recheck_provider(&state, &provider.clone()).await;
            }
        }
    });
}
