//! How a provider CLI reaches its model API: its own login on the host, or
//! a CLIProxyAPI gateway (Settings → Providers). A proxied CLI gets only
//! the gateway's URL and key, never the host login, so a broken gateway
//! fails as itself instead of falling back to native OAuth. The key travels
//! in the launch's environment, never in its arguments or files.

use std::sync::Arc;

use reqwest::Url;
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use super::definitions::{Definition, ProxySupport};
use super::models::{Listed, Shown};
use crate::credentials::SecretKey;
use crate::db::provider_access::{self, Access, Gateway as Stored, Switch};
use crate::db::task_secrets;

/// The environment variable that carries the gateway key to a CLI.
pub const KEY_ENV: &str = "ELSE_PROXY_KEY";

/// The request a connection test sends through the CLI.
pub const TRY_PROMPT: &str = "Reply with OK.";
/// How long that request may take, below the desktop's two minutes.
pub const TRY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

/// A gateway's root, such as `http://127.0.0.1:8317`: http or https, a
/// host, and no credentials, query, or fragment. A trailing `/v1` is the
/// operator naming the OpenAI path, which is added per CLI anyway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseUrl(String);

impl BaseUrl {
    pub fn parse(text: &str) -> Result<Self, String> {
        // Never echo the text: a pasted URL can carry a key.
        let invalid = |why: &str| format!("The base URL {why}.");
        let url = Url::parse(text.trim()).map_err(|_| invalid("is not a URL"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(invalid("must start with http:// or https://"));
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err(invalid("has no host"));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(invalid(
                "must not carry credentials; choose them from the Vault",
            ));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(invalid("must not have a query or fragment"));
        }
        // Every trailing `/v1` of the path goes, so the stored root parses
        // back to itself; the host is never touched.
        let mut path = url.path().trim_end_matches('/');
        while let Some(stripped) = path.strip_suffix("/v1") {
            path = stripped.trim_end_matches('/');
        }
        let path = path.to_owned();
        let mut url = url;
        url.set_path(&path);
        Ok(Self(url.as_str().trim_end_matches('/').to_owned()))
    }

    /// The root, for Claude Code (`ANTHROPIC_BASE_URL`), which adds `/v1`.
    pub fn root(&self) -> &str {
        &self.0
    }

    /// The OpenAI-style base, for Codex, Grok, and model listing.
    pub fn v1(&self) -> String {
        format!("{}/v1", self.0)
    }
}

/// Which listed models a proxied provider offers: its own family, minus
/// the ones the operator removed, plus the ones the operator added.
#[derive(Debug, Clone)]
pub struct ModelList {
    pub family: fn(&str) -> bool,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl ModelList {
    pub fn shows(&self, id: &str) -> bool {
        self.added.iter().any(|m| m == id)
            || ((self.family)(id) && !self.removed.iter().any(|m| m == id))
    }

    /// The shown part of `listed`, in its order, then each added model the
    /// CLI did not list (Claude Code lists only Claude models).
    pub fn apply(&self, listed: &[Listed]) -> Vec<Listed> {
        let mut shown: Vec<Listed> = listed
            .iter()
            .filter(|model| self.shows(&model.id))
            .cloned()
            .collect();
        for id in &self.added {
            if !shown.iter().any(|model| model.id == *id) {
                shown.push(Listed::id(id.clone()));
            }
        }
        shown
    }
}

/// The family rules. A gateway serves every family at one endpoint, so a
/// proxied provider sees all of them listed. The model ID is the only
/// signal every CLI's listing carries (Codex's catalog has no owner field;
/// CLIProxyAPI's `owned_by` is used only by the connection test).
pub fn openai(id: &str) -> bool {
    ["gpt-", "chatgpt-", "codex-"]
        .iter()
        .any(|prefix| id.starts_with(prefix))
        || id
            .strip_prefix('o')
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_ascii_digit())
}

pub fn anthropic(id: &str) -> bool {
    id.starts_with("claude-")
}

pub fn xai(id: &str) -> bool {
    id.starts_with("grok-")
}

pub fn google(id: &str) -> bool {
    id.starts_with("gemini-")
}

/// A gateway a launch uses, with its key read from the Vault.
pub struct Gateway {
    pub base: BaseUrl,
    pub key: Zeroizing<String>,
}

impl Gateway {
    /// A non-secret identity for session fingerprints: a session started
    /// through one gateway is not resumed through another or natively.
    pub fn account(&self) -> String {
        format!("proxy:{}", self.base.root())
    }

    pub fn env(&self) -> (String, String) {
        (KEY_ENV.to_owned(), self.key.as_str().to_owned())
    }

    /// The gateway's model IDs, or why it cannot serve: nothing answered,
    /// it refused the key, or it does not speak the OpenAI model list.
    pub async fn models(&self) -> Result<Vec<String>, Unserved> {
        let root = self.base.root();
        let no_list = || {
            Unserved::Unsupported(format!(
                "{root} did not answer /v1/models with a model list."
            ))
        };
        let client = reqwest::Client::builder()
            .timeout(LIST_TIMEOUT)
            .build()
            .map_err(|e| Unserved::Unsupported(e.to_string()))?;
        let response = client
            .get(format!("{}/models", self.base.v1()))
            .bearer_auth(self.key.as_str())
            .send()
            .await
            .map_err(|e| {
                Unserved::Unreachable(format!("Nothing answered at {root}: {}", e.without_url()))
            })?;
        let status = response.status().as_u16();
        if matches!(status, 401 | 403) {
            return Err(Unserved::Rejected(format!(
                "The gateway at {root} refused the credential (HTTP {status})."
            )));
        }
        if !response.status().is_success() {
            return Err(Unserved::Unsupported(format!(
                "{root} answered HTTP {status} for /v1/models; it does not look like a \
                 CLIProxyAPI gateway."
            )));
        }
        let body: serde_json::Value = response.json().await.map_err(|_| no_list())?;
        body["data"]
            .as_array()
            .map(|models| {
                models
                    .iter()
                    .filter_map(|m| m["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .ok_or_else(no_list)
    }
}

/// How long a gateway may take to list its models.
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Why a gateway cannot serve a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unserved {
    Unreachable(String),
    Rejected(String),
    Unsupported(String),
}

impl Unserved {
    pub fn message(&self) -> &str {
        match self {
            Self::Unreachable(m) | Self::Rejected(m) | Self::Unsupported(m) => m,
        }
    }
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

/// Where a provider's readiness probe sends the CLI.
#[derive(Debug, Clone)]
pub enum Route {
    Direct,
    Proxy(Arc<Gateway>),
}

impl Route {
    pub fn gateway(&self) -> Option<&Arc<Gateway>> {
        match self {
            Self::Direct => None,
            Self::Proxy(gateway) => Some(gateway),
        }
    }
}

/// Reads a provider's stored access and its Vault key. Without one (tests,
/// offline tools) every provider is direct.
#[derive(Clone)]
pub struct Source {
    pool: SqlitePool,
    key: Arc<SecretKey>,
}

impl Source {
    pub fn new(pool: SqlitePool, key: Arc<SecretKey>) -> Self {
        Self { pool, key }
    }

    /// Where `provider`'s launches go; an error when the owner turned it off,
    /// which makes it unavailable to every turn.
    pub async fn route(&self, provider: &str) -> Result<Route, String> {
        let stored = provider_access::get(&self.pool, provider)
            .await
            .map_err(|e| format!("The provider access settings could not be read: {e}"))?;
        if stored.switch == Switch::Off {
            let label = super::definitions::find(provider).map_or(provider, |d| d.label);
            return Err(format!("{label} is turned off in Settings → Providers."));
        }
        match stored.access {
            Access::Direct { .. } => Ok(Route::Direct),
            Access::Proxy(gateway) => Ok(Route::Proxy(Arc::new(self.gateway(&gateway).await?))),
        }
    }

    /// The gateway `stored` names, with its key read now.
    pub async fn gateway(&self, stored: &Stored) -> Result<Gateway, String> {
        let base = BaseUrl::parse(&stored.base_url)?;
        let key = self.key(&stored.entry, &stored.variable).await?;
        Ok(Gateway { base, key })
    }

    pub async fn key(&self, entry: &str, variable: &str) -> Result<Zeroizing<String>, String> {
        let missing = || {
            format!(
                "The CLIProxyAPI credential {entry} · {variable} is not in the Vault. \
                 Choose another in Settings → Providers."
            )
        };
        let mut values = task_secrets::reveal(&self.pool, Some(&self.key), entry)
            .await
            .map_err(|e| match e {
                task_secrets::SecretError::Unknown(_) => missing(),
                other => format!("The CLIProxyAPI credential could not be read: {other}"),
            })?;
        let value = values.remove(variable).ok_or_else(missing)?;
        if value.trim().is_empty() {
            return Err(missing());
        }
        Ok(value)
    }
}

/// What a provider offers under `access`: a direct login keeps the whole
/// listing, a proxied one its model list.
pub fn shown(definition: &Definition, access: &Access) -> Shown {
    match (&definition.proxy, access) {
        (Some(support), Access::Proxy(gateway)) => Shown::Only(model_list(support, gateway)),
        _ => Shown::All,
    }
}

/// The model list `gateway` names for a provider with `support`.
pub fn model_list(support: &ProxySupport, gateway: &Stored) -> ModelList {
    ModelList {
        family: support.family,
        added: gateway.added.clone(),
        removed: gateway.removed.clone(),
    }
}

/// `provider`'s route, direct without a source.
pub async fn route(source: Option<&Source>, provider: &str) -> Result<Route, String> {
    match source {
        Some(source) => source.route(provider).await,
        None => Ok(Route::Direct),
    }
}

impl Source {
    /// Narrow each provider's catalog to its stored access.
    pub async fn narrow_all(&self, registry: &super::Registry) {
        let stored = match provider_access::all(&self.pool).await {
            Ok(stored) => stored,
            Err(error) => {
                tracing::error!(%error, "could not read the provider access settings");
                return;
            }
        };
        for (provider, stored) in stored {
            narrow(registry, &provider, &stored);
        }
    }
}

/// What a catalog listed through `access` is filed under: the gateway and
/// the Vault variable its key comes from, since keys can see different
/// models. Never the key itself.
pub fn route_tag(access: &Access) -> String {
    match access {
        Access::Direct { .. } => super::models::DIRECT.to_owned(),
        Access::Proxy(gateway) => format!(
            "proxy:{} · {} · {}",
            gateway.base_url, gateway.entry, gateway.variable
        ),
    }
}

/// Narrow `provider`'s catalog to `stored`, unless a later revision is
/// already shown.
pub fn narrow(registry: &super::Registry, provider: &str, stored: &provider_access::Stored) {
    let (Some(definition), Some(models)) = (
        super::definitions::find(provider),
        registry.get(provider).and_then(|p| p.models()),
    ) else {
        return;
    };
    models.reroute(
        stored.revision,
        &route_tag(&stored.access),
        shown(definition, &stored.access),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_base_url_is_its_root_with_the_v1_path_added_per_cli() {
        for (text, root) in [
            ("http://127.0.0.1:8317", "http://127.0.0.1:8317"),
            ("http://127.0.0.1:8317/", "http://127.0.0.1:8317"),
            ("https://proxy.example/v1", "https://proxy.example"),
            ("https://proxy.example/v1/", "https://proxy.example"),
            (
                "https://proxy.example/gateway",
                "https://proxy.example/gateway",
            ),
            (
                "https://proxy.example/tenant/v1/v1",
                "https://proxy.example/tenant",
            ),
            ("http://v1/v1", "http://v1"),
            ("http://v1:8317/v1/", "http://v1:8317"),
        ] {
            let base = BaseUrl::parse(text).unwrap();
            assert_eq!(base.root(), root, "{text}");
            assert_eq!(
                BaseUrl::parse(root).unwrap().root(),
                root,
                "stored as {root}"
            );
            assert_eq!(base.v1(), format!("{root}/v1"), "{text}");
        }
        for bad in [
            "proxy.example",
            "ftp://proxy.example",
            "https://user:pass@proxy.example",
            "https://proxy.example/?key=1",
            "https://proxy.example/#x",
            "",
        ] {
            assert!(BaseUrl::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn families_match_the_ids_a_gateway_lists() {
        for id in [
            "gpt-6.2-sol",
            "gpt-5.5",
            "codex-auto-review",
            "o3",
            "o4-mini",
        ] {
            assert!(openai(id), "{id}");
        }
        for id in ["claude-opus-5-5", "grok-4.7", "omni", "opus"] {
            assert!(!openai(id), "{id}");
        }
        assert!(anthropic("claude-fable-5-2") && !anthropic("gpt-6-sol"));
        assert!(xai("grok-4.7-build-fast") && !xai("claude-haiku-5-5"));
    }

    #[test]
    fn a_model_list_shows_the_family_minus_removals_plus_additions() {
        let list = ModelList {
            family: openai,
            added: vec!["claude-opus-5-5".into(), "claude-unlisted-9".into()],
            removed: vec!["gpt-6-luna".into()],
        };
        let listed: Vec<Listed> = ["gpt-6.2-sol", "claude-opus-5-5", "gpt-6-luna", "grok-4.7"]
            .into_iter()
            .map(Listed::id)
            .collect();
        let shown: Vec<String> = list.apply(&listed).into_iter().map(|m| m.id).collect();
        assert_eq!(
            shown,
            ["gpt-6.2-sol", "claude-opus-5-5", "claude-unlisted-9"]
        );
        assert!(!list.shows("grok-4.7"));
        assert!(!list.shows("gpt-6-luna"));
    }
}
