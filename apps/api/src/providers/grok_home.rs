use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::access::{Gateway, KEY_ENV};
use super::cli::files::{GRANT_ENV, link_login, replace_private};
use super::host::BotDirs;
use crate::app::tools::SERVER_NAME;

/// Grok's built-in host tools: the name given to `--tools`, and the name its
/// inventory and tool calls report.
pub const HOST_TOOLS: &[(&str, &str)] = &[
    ("run_terminal_cmd", "run_terminal_command"),
    ("read_file", "read_file"),
    ("write", "write"),
    ("search_replace", "search_replace"),
    ("list_dir", "list_dir"),
    ("grep", "grep"),
    ("get_task_output", "get_command_or_subagent_output"),
    ("kill_task", "kill_command_or_subagent"),
];
/// The turn's packet, given as Grok's prompt file.
pub const PROMPT_FILE: &str = "prompt.txt";
pub const MCP_TOOLS: &[&str] = &["search_tool", "use_tool"];
/// The first Grok CLI that reads `supports_tool_schema_root_union`, which
/// [`prepare`] sets so use_tool names its target in every call. Older ones
/// ignore it and offer use_tool's `{"file": path}` form.
pub const MIN_VERSION: &str = "1.0.88";

/// The release `grok --version` reports: `1.0.88` for
/// `grok 1.0.88 (2fe3608f7398) [stable]`.
pub fn release(version: &str) -> &str {
    let mut words = version.split_whitespace();
    match (words.next(), words.next()) {
        (Some("grok"), Some(release)) => release,
        _ => version.trim(),
    }
}

/// Whether `release` is at least [`MIN_VERSION`], ignoring a pre-release
/// or build suffix such as `-alpha.2`.
pub fn supported(release: &str) -> bool {
    let numbers = |release: &str| {
        let core = release.split(['-', '+']).next().unwrap_or_default();
        let parts: Result<Vec<u32>, _> = core.split('.').map(str::parse).collect();
        parts.ok().filter(|parts| parts.len() == 3)
    };
    numbers(release).is_some_and(|parts| Some(parts) >= numbers(MIN_VERSION))
}

/// What a launch's Grok signs in with: the host's Grok home, which holds
/// its login, or a CLIProxyAPI gateway, which leaves no session token or
/// `XAI_API_KEY` to fall back to.
#[derive(Debug, Clone)]
pub enum Login {
    Host(PathBuf),
    Proxy(std::sync::Arc<Gateway>),
}

impl Login {
    pub fn gateway(&self) -> Option<&Gateway> {
        match self {
            Self::Host(_) => None,
            Self::Proxy(gateway) => Some(gateway),
        }
    }

    /// Whether the host login is missing; a gateway never needs it.
    pub fn signed_out(&self) -> bool {
        match self {
            Self::Host(home) => signed_out(home),
            Self::Proxy(_) => false,
        }
    }

    /// A stable, non-secret identity for session fingerprints.
    pub fn account(&self) -> String {
        match self {
            Self::Host(home) => host_account(home),
            Self::Proxy(gateway) => gateway.account(),
        }
    }

    /// The environment of a launch on `home`.
    pub fn env(&self, home: &Path) -> Vec<(String, String)> {
        let mut env = env(home);
        env.extend(self.gateway().map(Gateway::env));
        env
    }
}

/// The configuration `grok models` lists a gateway's catalog with. Grok
/// fetches it with `XAI_API_KEY` only, which [`listing_env`] sets.
pub fn listing_config(gateway: &Gateway) -> std::io::Result<String> {
    let endpoints = json!({ "endpoints": { "models_base_url": gateway.base.v1() } });
    Ok(format!("{CONFIG}\n{}", toml(&endpoints)?))
}

/// The configuration a connection test runs `model` with: the model on
/// the gateway with its own key, as a turn runs it.
pub fn trial_config(gateway: &Gateway, model: &str) -> std::io::Result<String> {
    let trial = json!({ "model": { model: {
        "base_url": gateway.base.v1(),
        "env_key": KEY_ENV,
        "api_backend": "chat_completions",
    } } });
    Ok(format!("{CONFIG}\n{}", toml(&trial)?))
}

pub fn listing_env(home: &Path, gateway: &Gateway) -> Vec<(String, String)> {
    let mut env = env(home);
    env.push(("XAI_API_KEY".into(), gateway.key.as_str().to_owned()));
    env
}

pub fn host_home() -> Option<PathBuf> {
    std::env::var_os("GROK_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".grok")))
}

/// Whether the host has no Grok login: no `auth.json`, or the `{}` Grok
/// leaves in it when its login stops working (through a bot's linked copy
/// too) until `grok login` fills it again. Text that does not parse, such as
/// a write read halfway, is left for the run to judge.
pub fn signed_out(login: &Path) -> bool {
    match fs::read_to_string(login.join("auth.json")) {
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        Ok(text) => matches!(
            serde_json::from_str(&text),
            Ok(serde_json::Value::Object(entries)) if entries.is_empty()
        ),
    }
}

/// A stable, non-secret identity of the host login (its users and teams),
/// used only inside session fingerprints.
pub fn host_account(login: &Path) -> String {
    let Ok(text) = fs::read_to_string(login.join("auth.json")) else {
        return String::new();
    };
    let Ok(serde_json::Value::Object(entries)) = serde_json::from_str(&text) else {
        return String::new();
    };
    let mut accounts: Vec<String> = entries
        .values()
        .map(|entry| {
            format!(
                "{}:{}",
                entry["user_id"].as_str().unwrap_or_default(),
                entry["team_id"].as_str().unwrap_or_default()
            )
        })
        .collect();
    accounts.sort();
    accounts.join(",")
}

pub fn env(home: &Path) -> Vec<(String, String)> {
    let mut env = vec![("GROK_HOME".into(), home.to_string_lossy().into_owned())];
    for (key, value) in [
        ("GROK_DISABLE_AUTOUPDATER", "1"),
        ("GROK_SUBAGENTS", "0"),
        ("GROK_WORKFLOWS", "0"),
        ("GROK_MEMORY", "0"),
        ("GROK_BACKEND_SEARCH", "0"),
        ("GROK_CAMPAIGNS", "0"),
        ("GROK_DISABLE_EXPERIMENTS", "1"),
    ] {
        env.push((key.into(), value.into()));
    }
    env
}

const CONFIG: &str = r#"
[cli]
auto_update = false
use_leader = false
[features]
managed_config = false
campaigns = false
[compat.claude]
agents = false
hooks = false
mcps = false
rules = false
skills = false
[compat.cursor]
agents = false
hooks = false
mcps = false
rules = false
skills = false
[compat.codex]
hooks = false
skills = false
[subagents]
enabled = false
[workflows]
enabled = false
[managed_mcps]
enabled = false
gateway_tools_enabled = false
[memory]
enabled = false
[memory_v2]
enabled = false
[session]
load_envrc = false
[relay]
enabled = false
[marketplace]
official_marketplace_auto_installed = true
default_skills_installs_purged = true
"#;

pub fn prepare(
    dirs: &BotDirs,
    login: &Login,
    model: &str,
    tool_url: Option<&str>,
    prompt: &str,
    host_tools: bool,
) -> std::io::Result<()> {
    let auth = dirs.provider_home.join("auth.json");
    match login {
        Login::Host(home) => link_login(&dirs.provider_home, "auth.json", &home.join("auth.json"))?,
        Login::Proxy(_) => match fs::remove_file(&auth) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        },
    }
    // Grok checks permission on use_tool's requested name before resolving
    // it, so a headless turn cancels on a name Grok would refuse, such as
    // search_tool or mcp__elsebot__<tool>, unless the name is allowed through
    // to Grok's own refusal. The allow rule covers every loaded MCP server:
    // managed_config.toml below and the [compat.*] mcps = false settings keep
    // any server but else.bot from loading, and protocol::Tracker ends a turn
    // whose inventory lists another one.
    let mut launch = json!({ "permission": { "allow": ["MCPTool(*)"] } });
    // Grok's use_tool also accepts {"file": path}, which names the tool only
    // inside the file, so protocol::Tracker could not check the call. Grok
    // drops that form for a model that declares no root-union schemas.
    launch["model"] = json!({ model: { "supports_tool_schema_root_union": false } });
    // The model's own endpoint and key: Grok then sends it neither the
    // session token nor XAI_API_KEY.
    if let Some(gateway) = login.gateway() {
        let entry = &mut launch["model"][model];
        entry["base_url"] = json!(gateway.base.v1());
        entry["env_key"] = json!(KEY_ENV);
        entry["api_backend"] = json!("chat_completions");
    }
    if !host_tools {
        launch["permission"]["deny"] = json!(["Read(**)"]);
    }
    if let Some(url) = tool_url {
        launch["mcp_servers"] = json!({
            SERVER_NAME: {
                "url": url,
                "startup_timeout_sec": 30,
                "headers": { "Authorization": format!("Bearer ${{{GRANT_ENV}}}") },
            },
        });
    }
    let config = format!("{CONFIG}\n{}", toml(&launch)?);
    replace_private(&dirs.provider_home, "config.toml", config.as_bytes())?;
    replace_private(&dirs.provider_home, PROMPT_FILE, prompt.as_bytes())?;
    let allowed: Vec<_> = tool_url
        .map(|url| json!({ "serverUrl": url }))
        .into_iter()
        .collect();
    let managed = json!({ "allow_managed_hooks_only": true, "allowedMcpServers": allowed });
    replace_private(
        &dirs.provider_home,
        "managed_config.toml",
        toml(&managed)?.as_bytes(),
    )
}

fn toml(value: &serde_json::Value) -> std::io::Result<String> {
    toml::to_string(value).map_err(std::io::Error::other)
}

pub fn session_exists(home: &Path, project: &Path, id: &str) -> bool {
    if uuid::Uuid::parse_str(id).is_err() {
        return false;
    }
    let Ok(project) = project.canonicalize() else {
        return false;
    };
    const ESCAPE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    let encoded =
        percent_encoding::utf8_percent_encode(&project.to_string_lossy(), ESCAPE).to_string();
    let sessions = home.join("sessions");
    if sessions
        .join(encoded)
        .join(id)
        .join("chat_history.jsonl")
        .is_file()
    {
        return true;
    }
    fs::read_dir(sessions).is_ok_and(|groups| {
        groups.filter_map(Result::ok).any(|group| {
            fs::read_to_string(group.path().join(".cwd"))
                .is_ok_and(|cwd| Path::new(cwd.trim_end()) == project)
                && group.path().join(id).join("chat_history.jsonl").is_file()
        })
    })
}
