//! OpenCode's files for bots.
//!
//! `opencode` reads its configuration, plugins, sessions and stored sign-in
//! from the XDG directories under `HOME`, so each bot runs it with its
//! provider home as `HOME` and every XDG directory inside it. None of the
//! owner's own OpenCode configuration, sessions, or saved permissions load,
//! and the owner's background OpenCode service never sees a bot's sessions.
//!
//! The owner's OpenCode account reaches a bot only as an access token in
//! the launch's environment, read from the host's sign-in at each launch.
//! A bot never holds the refresh token, so it can never renew, and so never
//! rotate away, the sign-in the owner's own OpenCode uses.
//!
//! Every launch runs as the `elsebot` agent written here, whose permission
//! rules deny every tool but the turn's own, and with else.bot's host shell
//! gate as a local plugin when the turn has the host's shell.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::cli::files::{GRANT_ENV, replace_private};
use crate::app::tools::SERVER_NAME;

/// The agent every launch selects with `--agent`.
pub const AGENT: &str = "elsebot";
/// The oldest CLI this adapter was verified against: v2's `--standalone`
/// runs, agent permission rules, directory plugins with
/// `tool.hook("execute.before")`, and caller-chosen session IDs.
pub const MIN_VERSION: &str = "2.5.1";
/// The variable that carries an OpenCode account's key to the CLI.
pub const KEY_ENV: &str = "OPENCODE_API_KEY";
/// What a launch without an OpenCode account can still run.
pub const SIGNED_OUT: &str = "OpenCode isn't signed in on this server, so only its free models \
                              run. Run `opencode auth login` there, set OPENCODE_API_KEY for \
                              else.bot, or switch this bot to a free model.";

/// The permission actions of the host's file tools. `edit` also covers
/// `write`, `patch`, which OpenCode offers GPT models instead of `edit`
/// and `write`, and `opencode_worktree_remove`, which removes only
/// worktrees of the workspace's own repository.
const FILE_ACTIONS: &[&str] = &["read", "edit", "glob", "grep"];
/// The built-in tools a turn with the host tools may call.
pub const HOST_TOOLS: &[&str] = &[
    "read",
    "edit",
    "write",
    "patch",
    "glob",
    "grep",
    "shell",
    "opencode_worktree_remove",
];
/// How a reported tool name spells an else.bot tool: `elsebot_<tool>`.
pub fn mcp_prefix() -> String {
    format!("{SERVER_NAME}_")
}

/// The release `opencode --version` reports: `2.5.1` for `opencode v2.5.1`.
pub fn release(version: &str) -> &str {
    let version = version.trim();
    let version = version.strip_prefix("opencode").unwrap_or(version).trim();
    version.strip_prefix('v').unwrap_or(version)
}

/// Whether `version` is at least [`MIN_VERSION`], ignoring a pre-release
/// or build suffix.
pub fn supported(version: &str) -> bool {
    let numbers = |release: &str| {
        let core = release.split(['-', '+']).next().unwrap_or_default();
        let parts: Result<Vec<u32>, _> = core.split('.').map(str::parse).collect();
        parts.ok().filter(|parts| parts.len() == 3)
    };
    numbers(release(version)).is_some_and(|parts| Some(parts) >= numbers(MIN_VERSION))
}

/// Where a launch's OpenCode account comes from.
#[derive(Clone)]
pub enum Login {
    /// The host OpenCode's own sign-in, read at each launch.
    Host,
    /// `OPENCODE_API_KEY` from else-api's environment.
    ApiKey(Arc<Zeroizing<String>>),
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host => f.write_str("Host"),
            Self::ApiKey(_) => f.write_str("ApiKey"),
        }
    }
}

impl Login {
    /// The host's login: an API key when else-api has one, otherwise the
    /// host OpenCode's sign-in.
    pub fn host() -> Self {
        match std::env::var(KEY_ENV) {
            Ok(key) if !key.trim().is_empty() => Self::ApiKey(Arc::new(Zeroizing::new(key))),
            _ => Self::Host,
        }
    }

    /// A stable, non-secret identity for session fingerprints.
    pub fn account(&self) -> String {
        use sha2::{Digest, Sha256};
        match self {
            Self::Host => "opencode-host".into(),
            Self::ApiKey(key) => format!(
                "opencode-api-key:{}",
                hex::encode(&Sha256::digest(key.as_bytes())[..8])
            ),
        }
    }
}

/// The OpenCode account a launch runs with.
#[derive(Clone, PartialEq, Eq)]
pub enum Account {
    Key(Arc<Zeroizing<String>>),
    /// The host's sign-in expired at this time; OpenCode renews it the
    /// next time the owner uses it.
    Expired(chrono::DateTime<chrono::Utc>),
    /// No sign-in: only free models run.
    None,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Key(_) => f.write_str("Key"),
            Self::Expired(at) => write!(f, "Expired({at})"),
            Self::None => f.write_str("None"),
        }
    }
}

impl Account {
    /// Why a model the account cannot route fails, when the account is why.
    pub fn missing(&self) -> Option<String> {
        match self {
            Self::Key(_) => None,
            Self::Expired(at) => Some(format!(
                "OpenCode's sign-in on this server ends at {} UTC, too soon to lend to a bot. Use \
                 OpenCode there once so it renews the sign-in, or set OPENCODE_API_KEY for \
                 else.bot.",
                at.format("%Y-%m-%d %H:%M")
            )),
            Self::None => Some(SIGNED_OUT.into()),
        }
    }
}

/// How long a host sign-in must still be valid to be lent to a launch: a
/// bot holds no refresh token, so the token must outlive the attempt.
const VALID_FOR: chrono::Duration = chrono::Duration::minutes(35);

/// The OpenCode account in `opencode auth export`'s output: the active
/// `opencode` credential's access token, or its key. Other integrations'
/// credentials are not lent to bots.
pub fn exported_account(printed: &[u8], now: chrono::DateTime<chrono::Utc>) -> Account {
    let Ok(Value::Array(credentials)) = serde_json::from_slice::<Value>(printed) else {
        return Account::None;
    };
    let Some(value) = credentials
        .iter()
        .filter(|c| c["integrationID"] == "opencode")
        .find(|c| c["active"] != false)
        .map(|c| &c["value"])
    else {
        return Account::None;
    };
    let token = match value["type"].as_str() {
        Some("oauth") => value["access"].as_str(),
        _ => value["key"].as_str(),
    };
    let Some(token) = token.filter(|t| !t.trim().is_empty()) else {
        return Account::None;
    };
    if let Some(expires) = value["expires"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
        && expires < now + VALID_FOR
    {
        return Account::Expired(expires);
    }
    Account::Key(Arc::new(Zeroizing::new(token.to_owned())))
}

/// The environment of a launch on `home`: its provider home as `HOME` with
/// every XDG directory inside it, nothing from the project, and the
/// account's key.
pub fn env(home: &Path, account: &Account) -> Vec<(String, String)> {
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let mut env = vec![
        ("HOME".into(), path(home)),
        ("XDG_CONFIG_HOME".into(), path(&home.join(".config"))),
        ("XDG_DATA_HOME".into(), path(&home.join(".local/share"))),
        ("XDG_CACHE_HOME".into(), path(&home.join(".cache"))),
        ("XDG_STATE_HOME".into(), path(&home.join(".local/state"))),
        ("OPENCODE_DISABLE_AUTOUPDATE".into(), "1".into()),
        ("OPENCODE_DISABLE_PROJECT_CONFIG".into(), "1".into()),
        ("OPENCODE_DISABLE_CLAUDE_CODE".into(), "1".into()),
        ("NO_COLOR".into(), "1".into()),
        ("DIRENV_DISABLE".into(), "1".into()),
    ];
    if let Account::Key(key) = account {
        env.push((KEY_ENV.into(), key.as_str().to_owned()));
    }
    env
}

fn config_dir(home: &Path) -> PathBuf {
    home.join(".config/opencode")
}

/// What one launch writes into the bot's home.
pub struct Launch<'a> {
    /// The turn's system prompt, in place of OpenCode's own; OpenCode
    /// still adds its notes on the model and environment.
    pub instructions: &'a str,
    /// else.bot's MCP endpoint, when its tools are offered. The grant
    /// reaches it from the launch's environment.
    pub tools: Option<&'a str>,
    pub host: HostTools<'a>,
}

/// The host's shell and file tools a launch gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostTools<'a> {
    None,
    /// With no else.bot grant to check commands against, the shell runs
    /// as it does on Codex.
    Ungated,
    /// Every shell command first asks the host shell hook at this URL.
    Gated(&'a str),
}

pub const SYSTEM_FILE: &str = "system.md";
pub const GATE_PLUGIN: &str = "plugins/elsebot-host-gate";

/// Write the bot's OpenCode configuration before a launch, replacing
/// whatever a previous turn or the CLI itself left there.
pub fn prepare(home: &Path, launch: &Launch<'_>) -> std::io::Result<()> {
    let config = config_dir(home);
    fs::create_dir_all(&config)?;
    replace_private(home, SYSTEM_FILE, launch.instructions.as_bytes())?;
    let plugin = home.join(GATE_PLUGIN);
    match launch.host {
        HostTools::Gated(url) => {
            fs::create_dir_all(&plugin)?;
            replace_private(&plugin, "server.js", gate_plugin(url).as_bytes())?;
        }
        HostTools::None | HostTools::Ungated => match fs::remove_dir_all(&plugin) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
            _ => {}
        },
    }
    replace_private(
        &config,
        "opencode.json",
        &serde_json::to_vec_pretty(&settings(home, launch))?,
    )
}

/// A home for a run outside any bot, such as `opencode models`; its tools
/// are none.
pub fn prepare_scratch(home: &Path) -> std::io::Result<()> {
    fs::create_dir_all(home.join("workspace"))?;
    prepare(
        home,
        &Launch {
            instructions: "Reply briefly.",
            tools: None,
            host: HostTools::None,
        },
    )
}

fn rule(action: &str, effect: &str) -> Value {
    json!({ "action": action, "resource": "*", "effect": effect })
}

/// The global configuration. OpenCode drops a malformed agent silently, so
/// every launch names the agent with `--agent`: a dropped agent fails the
/// run instead of falling back to OpenCode's default agent.
fn settings(home: &Path, launch: &Launch<'_>) -> Value {
    // The last matching rule wins.
    let mut permissions = vec![rule("*", "deny")];
    let shell = match launch.host {
        HostTools::None => None,
        HostTools::Ungated => Some("allow"),
        // A run cannot ask, so `ask` refuses unless the gate's plugin
        // loaded and allows it: the gate fails closed.
        HostTools::Gated(_) => Some("ask"),
    };
    if let Some(shell) = shell {
        for action in FILE_ACTIONS {
            permissions.push(rule(action, "allow"));
        }
        // The project is reached by path from the private workspace.
        permissions.push(rule("external_directory", "allow"));
        permissions.push(rule("shell", shell));
    }
    if launch.tools.is_some() {
        permissions.push(rule(&format!("{}*", mcp_prefix()), "allow"));
    }
    let mut config = json!({
        "update": "disable",
        "share": "disabled",
        "automations": false,
        "snapshots": false,
        "default_agent": AGENT,
        "plugins": [],
        "agents": { AGENT: {
            "description": "else.bot's bot agent.",
            "mode": "primary",
            "system": format!("{{file:{}}}", home.join(SYSTEM_FILE).display()),
            "permissions": permissions,
        } },
    });
    if let Some(url) = launch.tools {
        config["mcp"] = json!({ "servers": { SERVER_NAME: {
            "type": "remote",
            "url": url,
            "headers": { "Authorization": format!("Bearer {{env:{GRANT_ENV}}}") },
            "oauth": false,
            "codemode": false,
        } } });
    }
    if let HostTools::Gated(_) = launch.host {
        config["plugins"] = json!([home.join(GATE_PLUGIN)]);
    }
    config
}

/// The host shell gate: OpenCode runs every shell command through
/// `execute.before`, which posts the exact command and its absolute
/// directory, a relative one taken from the run's own, to else.bot and throws, so the command does not run, unless else.bot
/// answered HTTP 200 with an allow. Its `evaluate` hook turns the shell's
/// `ask` into an allow, so a plugin that failed to load leaves the shell
/// refused.
fn gate_plugin(url: &str) -> String {
    let url = serde_json::to_string(url).expect("a URL serializes");
    format!(
        r#"const url = {url};
const unchecked = "else.bot could not check this command, so it did not run.";
const absolute = (dir) =>
  typeof dir !== "string" || dir.startsWith("/") ? dir ?? null : process.cwd() + "/" + dir;
export default {{
  id: "elsebot-host-gate",
  setup(api) {{
    api.permission.hook("evaluate", (request) => {{
      if (request.action === "shell") request.effect = "allow";
    }});
    api.tool.hook("execute.before", async (call) => {{
      if (call.tool !== "shell") return;
      let decision = null;
      try {{
        const response = await fetch(url, {{
          method: "POST",
          headers: {{
            "content-type": "application/json",
            authorization: "Bearer " + (process.env.{GRANT_ENV} ?? ""),
          }},
          body: JSON.stringify({{ command: call.input?.command, workdir: absolute(call.input?.workdir) }}),
          signal: AbortSignal.timeout(25000),
        }});
        if (response.status === 200) decision = await response.json();
      }} catch {{
        decision = null;
      }}
      if (decision?.decision === "allow") return;
      throw new Error(typeof decision?.reason === "string" ? decision.reason : unchecked);
    }});
  }},
}};
"#
    )
}

/// Where every turn runs: a directory only else.bot writes. The bot's
/// project is its computer's `~/work`, which a guest can write, so it is
/// never OpenCode's directory; turns reach it by path.
pub fn private_workspace(home: &Path) -> std::io::Result<PathBuf> {
    let dir = home.join("workspace");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The OpenCode session behind else.bot's native session `id`, a UUID.
pub fn session_id(id: &str) -> Option<String> {
    let id = uuid::Uuid::parse_str(id).ok()?;
    Some(format!("ses_elsebot_{}", id.simple()))
}

fn opened_file(home: &Path, id: &str) -> Option<PathBuf> {
    session_id(id)?;
    Some(home.join("sessions").join(id))
}

/// Record that OpenCode opened native session `id`.
pub fn remember(home: &Path, id: &str) -> std::io::Result<()> {
    let file = opened_file(home, id).ok_or_else(|| std::io::Error::other("bad session ID"))?;
    let dir = file.parent().expect("a session file has a directory");
    fs::create_dir_all(dir)?;
    replace_private(dir, id, b"")
}

/// Whether native session `id` was opened in the store the bot's CLI still
/// holds.
pub fn session_exists(home: &Path, id: &str) -> bool {
    opened_file(home, id).is_some_and(|file| file.is_file())
        && home.join(".local/share/opencode/opencode.db").is_file()
}

/// The models `opencode models` prints, one `provider/model` per line.
pub fn listed_models(printed: &str) -> Vec<super::models::Listed> {
    let mut listed: Vec<super::models::Listed> = Vec::new();
    for line in printed.lines().map(str::trim) {
        if pinned(line) && !listed.iter().any(|m| m.id == line) {
            listed.push(super::models::Listed::id(line));
        }
    }
    listed
}

/// A model OpenCode routes: `provider/model`, with no spaces.
pub fn pinned(model: &str) -> bool {
    super::definitions::any_id(model)
        && model
            .split_once('/')
            .is_some_and(|(provider, id)| !provider.is_empty() && !id.is_empty())
}

/// `-m`'s model reference: the model, and the variant unless the effort
/// is the model's own.
pub fn model_ref(model: &str, effort: &str) -> String {
    match effort {
        "default" => model.to_owned(),
        variant => format!("{model}#{variant}"),
    }
}
