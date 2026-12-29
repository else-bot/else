//! How each provider CLI reaches its model API: its own login on the host,
//! or a CLIProxyAPI gateway the operator configures in Settings → Providers.

use serde::{Deserialize, Serialize};

/// Which way a provider's turns, readiness, and model listing go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The CLI's own login on the host.
    #[default]
    Direct,
    /// A CLIProxyAPI gateway, keyed with a Vault credential.
    Proxy,
}

/// Whether the owner lets bots use a provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    #[default]
    On,
    /// It starts no turn and is not offered; its settings are kept.
    Off,
}

/// One variable of one Vault entry. Only its name travels; the server
/// reads the value when it launches the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub entry: String,
    pub variable: String,
}

/// A provider's gateway settings. They are kept while the provider is
/// back on its direct login, so switching again restores them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    /// The gateway's root, such as `http://127.0.0.1:8317`. The server
    /// adds the path each CLI needs.
    pub base_url: String,
    pub credential: Credential,
    /// Models outside the provider's own family that it also offers.
    #[serde(default)]
    pub added_models: Vec<String>,
    /// Models of the provider's own family that it does not offer.
    #[serde(default)]
    pub removed_models: Vec<String>,
}

/// One provider's access settings and what it shows now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderAccess {
    pub provider: String,
    pub label: String,
    /// Whether this provider can use a gateway at all (Cursor cannot).
    pub proxy_supported: bool,
    pub mode: Mode,
    /// `None` from a server too old to turn providers off.
    #[serde(default)]
    pub switch: Option<Switch>,
    #[serde(default)]
    pub proxy: Option<Proxy>,
    /// Sent back as `expected_revision` when saving.
    pub revision: i64,
    pub available: bool,
    #[serde(default)]
    pub unavailable_reason: Option<String>,
    /// Every model the provider's CLI listed, before the model list.
    #[serde(default)]
    pub listed_models: Vec<String>,
    /// The models offered in pickers now, after the model list.
    #[serde(default)]
    pub shown_models: Vec<String>,
    /// The base URL format and the path the server adds, for the form.
    pub url_hint: String,
    /// Which models count as the provider's own family.
    pub family_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct List {
    pub providers: Vec<ProviderAccess>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    pub expected_revision: i64,
    pub mode: Mode,
    /// Required for [`Mode::Proxy`]; kept, when given, for [`Mode::Direct`].
    #[serde(default)]
    pub proxy: Option<Proxy>,
}

/// Turn a provider on or off. Turning off the server's default provider
/// makes another available one the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSwitch {
    pub expected_revision: i64,
    pub switch: Switch,
}

/// Unsaved gateway settings to try.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Test {
    pub base_url: String,
    pub credential: Credential,
    /// The model to try; the provider's own newest one when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// How a connection test ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The CLI ran a request through the gateway.
    Connected,
    /// Nothing answered at the base URL.
    Unreachable,
    /// The gateway refused the credential.
    Rejected,
    /// The gateway answered, but not in a format or with a model this
    /// provider's CLI can use.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tested {
    pub outcome: Outcome,
    pub message: String,
}
