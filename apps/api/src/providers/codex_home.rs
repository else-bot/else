//! Per-bot Codex home and its configuration.
//!
//! Each bot gets its own `CODEX_HOME` (sessions, caches, and settings stay
//! separate). The owner's supported ChatGPT login is shared by a symlink to
//! the host `auth.json`: it is never copied, and token refreshes write
//! through to the one file. The configuration is rewritten on every launch so
//! nothing a session does can change it. A turn gets Codex's shell and file
//! tools with full host access (`danger-full-access`, never asking for
//! approval), else.bot's MCP tools, and nothing else: no web search,
//! browser, apps, plugins, hooks, other MCP servers, image generation, or
//! native sub-agents. A turn started by an incoming connector event, and a
//! memory summary, get no host tools: shell off, a read-only sandbox, and a
//! model catalog without native tools. The event keeps else.bot's MCP
//! tools; the summary gets none.
//!
//! Codex registers `apply_patch` from the model's catalog entry whatever the
//! feature flags say, so the shell flag alone does not remove file edits.
//! Those launches export the installed CLI's own catalog (`codex debug
//! models`, under the launch's environment), keep only the selected model
//! with its native tools removed, and start Codex on that file through the
//! supported `model_catalog_json` override. A static catalog is never
//! refreshed over.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::access::{Gateway, KEY_ENV};
use super::cli::files::{GRANT_ENV, link_login, replace_private};
use super::host::{BotDirs, Host, LaunchSpec, Run};

/// Feature flags forced off for every bot session. Native sub-agents
/// (`multi_agent*`) are disabled by policy, not only by prompt. `shell_tool`
/// is set separately: on for turns, off for summaries. Codex 0.166 keeps
/// `unified_exec` (the execution backend) on regardless of configuration;
/// with `shell_tool` off and a read-only, never-approve sandbox it exposes
/// no command tool, which the summary adapter verifies from live events.
pub const DISABLED_FEATURES: &[&str] = &[
    "multi_agent",
    "multi_agent_v2",
    "shell_snapshot",
    "apps",
    "plugins",
    "remote_plugin",
    "plugin_sharing",
    "hooks",
    "browser_use",
    "browser_use_external",
    "in_app_browser",
    "in_app_local_automation",
    "computer_use",
    "image_generation",
    "goals",
    "memories",
    "sleep_tool",
    "view_image",
    "tool_suggest",
    "skill_search",
    "skill_mcp_dependency_install",
    "workspace_dependencies",
];

/// Input tokens at which Codex compacts a thread. Its default sits near the
/// 475k window, so long bot threads reread 200k to 450k tokens on every
/// model request; replaying production rollouts at this limit cut input by
/// about a fifth with one compaction per 14 threads. else.bot resends its
/// memory, skills, and context blocks after a compaction.
pub const AUTO_COMPACT_TOKENS: u32 = 200_000;

/// The sandbox mode for a session: full host access with host tools,
/// otherwise read-only.
pub fn sandbox_mode(host_tools: bool) -> &'static str {
    if host_tools {
        "danger-full-access"
    } else {
        "read-only"
    }
}

/// What a launch's Codex signs in with: the host's ChatGPT login, or a
/// CLIProxyAPI gateway, which has no login file to fall back to.
#[derive(Debug, Clone)]
pub enum Login {
    Host(PathBuf),
    Proxy(Arc<Gateway>),
}

impl Login {
    pub fn gateway(&self) -> Option<&Gateway> {
        match self {
            Self::Host(_) => None,
            Self::Proxy(gateway) => Some(gateway),
        }
    }
}

/// The gateway's model provider ID in the configuration.
const PROXY_PROVIDER: &str = "else-proxy";

/// The fixed helper that hands Codex the gateway key from the launch's
/// environment. Codex refreshes a gateway's model catalog only for a
/// provider with an `auth` command, not for one with `env_key`; this one
/// keeps the key out of argument lists and files.
pub const KEY_HELPER: &str = "/usr/bin/printenv";

/// The configuration for one launch. `host_tools` gives a turn Codex's own
/// shell and file tools on the host; a summary runs without. A `gateway`
/// sends every model request to it over the Responses API.
pub fn config_toml(tool_url: Option<&str>, host_tools: bool, gateway: Option<&Gateway>) -> String {
    let mut features: serde_json::Map<String, Value> = DISABLED_FEATURES
        .iter()
        .map(|feature| ((*feature).to_owned(), false.into()))
        .collect();
    features.insert("shell_tool".into(), host_tools.into());
    // Codex reaches its shell, file edits, and MCP tools only through its
    // code-mode host; a summary has none of them to call.
    features.insert(
        "code_mode_host".into(),
        (host_tools || tool_url.is_some()).into(),
    );
    let mut config = json!({
        "approval_policy": "never",
        "sandbox_mode": sandbox_mode(host_tools),
        "web_search": "disabled",
        "project_doc_max_bytes": 0,
        "check_for_update_on_startup": false,
        "model_auto_compact_token_limit": AUTO_COMPACT_TOKENS,
        "agents": { "enabled": false },
        "features": features,
        "mcp_servers": {},
    });
    if let Some(gateway) = gateway {
        config["model_provider"] = json!(PROXY_PROVIDER);
        config["model_providers"] = json!({ PROXY_PROVIDER: {
            "name": "CLIProxyAPI",
            "base_url": gateway.base.v1(),
            "wire_api": "responses",
            "requires_openai_auth": false,
            "supports_websockets": false,
            "auth": { "command": KEY_HELPER, "args": [KEY_ENV] },
        }});
    }
    if !host_tools {
        config["tools"] = json!({
            "update_plan": { "enabled": false },
            "experimental_request_user_input": { "enabled": false },
        });
    }
    if let Some(url) = tool_url {
        config["mcp_servers"][crate::app::tools::SERVER_NAME] = json!({
            "url": url,
            "bearer_token_env_var": GRANT_ENV,
            "enabled_tools": crate::app::tools::TOOL_NAMES,
            "required": true,
            "default_tools_approval_mode": "approve",
            "startup_timeout_sec": 15,
            "tool_timeout_sec": 360,
        });
    }
    format!(
        "# Written by else.bot before every launch; edits are overwritten.\n{}",
        toml::to_string(&config).expect("the launch configuration is valid TOML")
    )
}

/// Where the host's Codex login lives: `$CODEX_HOME/auth.json`, else
/// `~/.codex/auth.json`.
pub fn host_auth_file(codex_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    let dir = match (codex_home, home) {
        (Some(dir), _) if !dir.is_empty() => PathBuf::from(dir),
        (_, Some(home)) if !home.is_empty() => Path::new(home).join(".codex"),
        _ => return None,
    };
    Some(dir.join("auth.json"))
}

const CATALOG_FILE: &str = "no-native-tools-catalog.json";
const EXPORT_TIMEOUT: Duration = Duration::from_secs(30);
const EXPORT_LIMIT: usize = 8 << 20;

/// Reduce the installed catalog to one model without native host tools.
/// Missing models or required capability fields fail closed.
pub fn no_native_catalog(exported: &[u8], model: &str) -> Result<Vec<u8>, String> {
    let catalog: Value = serde_json::from_slice(exported)
        .map_err(|e| format!("the Codex model catalog is not JSON: {e}"))?;
    let models = catalog["models"]
        .as_array()
        .ok_or("the Codex model catalog lists no models")?;
    let [entry] = models
        .iter()
        .filter(|m| m["slug"] == model)
        .collect::<Vec<_>>()[..]
    else {
        return Err(format!(
            "the Codex model catalog does not list {model} once"
        ));
    };
    let mut entry = entry.clone();
    let fields = entry
        .as_object_mut()
        .ok_or("the Codex model catalog entry is not an object")?;
    for (field, without) in [
        ("apply_patch_tool_type", Value::Null),
        ("shell_type", json!("disabled")),
        ("experimental_supported_tools", json!([])),
    ] {
        let Some(value) = fields.get_mut(field) else {
            return Err(format!(
                "the Codex catalog entry for {model} has no {field}"
            ));
        };
        *value = without;
    }
    // Restricted launches cannot search deferred MCP schemas, so declare them up front.
    fields.insert("supports_search_tool".into(), json!(false));
    Ok(serde_json::to_vec(&json!({ "models": [entry] })).expect("JSON values serialize"))
}

/// The models `codex debug models` lists for the picker, in Codex's own
/// priority order. Hidden models stay out; every model runs on the
/// `default` tier and on each service tier it names.
pub fn listed_models(exported: &[u8]) -> Result<Vec<super::models::Listed>, String> {
    let catalog: Value = serde_json::from_slice(exported)
        .map_err(|e| format!("the Codex model catalog is not JSON: {e}"))?;
    let models = catalog["models"]
        .as_array()
        .ok_or("the Codex model catalog lists no models")?;
    let mut shown: Vec<&Value> = models
        .iter()
        .filter(|model| model["visibility"] == "list")
        .collect();
    shown.sort_by_key(|model| model["priority"].as_i64().unwrap_or(i64::MAX));
    let ids = |values: &Value, key: &str| -> Vec<String> {
        values
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value[key].as_str())
            .map(str::to_owned)
            .collect()
    };
    Ok(shown
        .into_iter()
        .filter_map(|model| {
            let mut tiers = vec!["default".to_owned()];
            tiers.extend(ids(&model["service_tiers"], "id"));
            Some(super::models::Listed {
                id: model["slug"].as_str()?.to_owned(),
                efforts: Some(ids(&model["supported_reasoning_levels"], "effort")),
                tiers: Some(tiers),
            })
        })
        .collect())
}

/// Export the installed CLI's catalog under `launch`'s environment, write
/// `model`'s entry without native tools into the provider home, and return
/// the arguments that start Codex on it. The home's `config.toml` must
/// already be prepared and must not name a catalog itself.
pub async fn no_native_tools(
    host: &Host,
    launch: &LaunchSpec,
    model: &str,
) -> Result<Vec<OsString>, String> {
    let export = LaunchSpec {
        args: vec!["debug".into(), "models".into()],
        ..launch.clone()
    };
    let exported = host
        .run(&export_run(&export))
        .await
        .map_err(|e| format!("{EXPORT_FAILED}: {e}"))?;
    let catalog = no_native_catalog(&exported, model)?;
    let home = &launch.dirs.provider_home;
    replace_private(home, CATALOG_FILE, &catalog).map_err(|e| e.to_string())?;
    let path = home.join(CATALOG_FILE);
    let path = path.to_str().ok_or("the provider home path is not UTF-8")?;
    let path = serde_json::to_string(path).expect("strings serialize");
    let arguments = vec!["-c".into(), format!("model_catalog_json={path}").into()];
    let mut verify = launch.clone();
    verify.args = arguments.clone();
    verify.args.extend(["debug".into(), "models".into()]);
    let loaded = host
        .run(&export_run(&verify))
        .await
        .map_err(|e| e.to_string())?;
    let loaded: Value = serde_json::from_slice(&loaded)
        .map_err(|_| "Codex did not return the loaded model catalog")?;
    let expected: Value = serde_json::from_slice(&catalog).expect("generated catalog is JSON");
    if loaded != expected {
        return Err("Codex did not load the catalog without native tools".into());
    }
    Ok(arguments)
}

/// How [`no_native_tools`]'s error begins when the CLI could not export its
/// catalog.
pub const EXPORT_FAILED: &str = "`codex debug models` failed";

fn export_run(launch: &LaunchSpec) -> Run {
    Run {
        limit: EXPORT_LIMIT,
        timeout: EXPORT_TIMEOUT,
        ..Run::launch(launch)
    }
}

/// Prepare the bot's Codex home and return the launch's environment:
/// rewrite the config, and point `auth.json` at the host login (anything
/// else at that path is replaced), or remove it behind a gateway.
pub fn prepare(
    dirs: &BotDirs,
    login: &Login,
    tool_url: Option<&str>,
    host_tools: bool,
) -> std::io::Result<Vec<(String, String)>> {
    let home = &dirs.provider_home;
    replace_private(
        home,
        "config.toml",
        config_toml(tool_url, host_tools, login.gateway()).as_bytes(),
    )?;
    let path = home.join("auth.json");
    if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
        fs::remove_dir_all(&path)?;
    }
    match login {
        Login::Host(host_auth) => link_login(home, "auth.json", host_auth)?,
        Login::Proxy(_) => match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        },
    }
    Ok(env(home, login))
}

/// The environment of a launch on `home`.
pub fn env(home: &Path, login: &Login) -> Vec<(String, String)> {
    let mut env = vec![("CODEX_HOME".into(), home.to_string_lossy().into_owned())];
    env.extend(login.gateway().map(Gateway::env));
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "http://127.0.0.1:7878/tools/v1/mcp";

    fn config(tool_url: Option<&str>, host_tools: bool) -> Value {
        let table: toml::Table = toml::from_str(&config_toml(tool_url, host_tools, None)).unwrap();
        serde_json::to_value(table).unwrap()
    }

    #[test]
    fn config_disables_native_agents_and_tools() {
        let config = config(None, false);
        assert_eq!(config["agents"], json!({ "enabled": false }));
        for flag in ["multi_agent", "multi_agent_v2", "shell_tool"] {
            assert_eq!(config["features"][flag], false, "{flag}");
        }
        assert_eq!(config["sandbox_mode"], "read-only");
        assert_eq!(config["web_search"], "disabled");
    }

    #[test]
    fn host_tools_add_the_shell_with_full_access_and_nothing_else() {
        let config = config(None, true);
        assert_eq!(config["features"]["shell_tool"], true);
        assert_eq!(config["sandbox_mode"], "danger-full-access");
        assert_eq!(config["approval_policy"], "never");
        for flag in ["multi_agent", "multi_agent_v2"] {
            assert_eq!(config["features"][flag], false, "{flag}");
        }
        assert_eq!(config["web_search"], "disabled");
        assert_eq!(
            config["model_auto_compact_token_limit"], 200_000,
            "long threads compact well before the context window"
        );
    }

    #[test]
    fn code_mode_runs_whenever_the_launch_has_a_tool_to_call() {
        for (tool_url, host_tools, code_mode) in [
            (None, true, true),
            (Some(URL), true, true),
            (Some(URL), false, true),
            (None, false, false),
        ] {
            let config = config(tool_url, host_tools);
            assert_eq!(
                config["features"]["code_mode_host"], code_mode,
                "{tool_url:?} {host_tools}"
            );
            assert_eq!(config["agents"]["enabled"], false);
            assert_eq!(config["features"]["multi_agent"], false);
            assert_eq!(config["features"]["multi_agent_v2"], false);
        }
    }

    #[test]
    fn elsebot_tools_without_host_tools_keep_code_mode_and_drop_the_shell() {
        let config = config(Some(URL), false);
        assert_eq!(config["features"]["shell_tool"], false);
        assert_eq!(config["sandbox_mode"], "read-only");
        assert_eq!(config["approval_policy"], "never");
        assert_eq!(config["features"]["code_mode_host"], true);
        assert!(config["mcp_servers"]["elsebot"].is_object());
        assert_eq!(config["web_search"], "disabled");
        for feature in DISABLED_FEATURES {
            assert_eq!(config["features"][feature], false, "{feature}");
        }
    }

    #[test]
    fn config_offers_only_elsebot_tools_with_the_grant_from_the_environment() {
        assert_eq!(config(None, true)["mcp_servers"], json!({}));
        let server = &config(Some(URL), true)["mcp_servers"]["elsebot"];
        assert_eq!(server["url"], URL);
        assert_eq!(server["bearer_token_env_var"], "ELSE_TASK_GRANT");
        assert_eq!(
            server["enabled_tools"],
            json!(crate::app::tools::TOOL_NAMES)
        );
        let tools = server["enabled_tools"].to_string();
        assert!(tools.contains("\"memory_search\""));
        assert!(!tools.contains("tg_"));
    }

    #[test]
    fn a_tool_url_with_quotes_stays_one_toml_string() {
        let url = "http://127.0.0.1:7878/\"x\" = 1\n[evil]";
        assert_eq!(
            config(Some(url), true)["mcp_servers"]["elsebot"]["url"],
            url
        );
    }

    #[test]
    fn prepare_never_writes_through_planted_symlinks_and_links_the_login() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("codex-home");
        fs::create_dir(&home).unwrap();
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "HOST FILE").unwrap();
        std::os::unix::fs::symlink(&outside, home.join("config.toml")).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("auth.json")).unwrap();
        let dirs = BotDirs {
            root: dir.path().to_owned(),
            project: dir.path().join("project"),
            provider_home: home.clone(),
        };
        let login = dir.path().join("host-auth.json");
        fs::write(&login, "LOGIN").unwrap();
        prepare(&dirs, &Login::Host(login.clone()), None, true).unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "HOST FILE");
        assert!(
            fs::symlink_metadata(home.join("config.toml"))
                .unwrap()
                .is_file()
        );
        assert_eq!(
            fs::read_to_string(home.join("config.toml")).unwrap(),
            config_toml(None, true, None)
        );
        assert_eq!(fs::read_link(home.join("auth.json")).unwrap(), login);
        fs::write(home.join("auth.json"), "REFRESHED").unwrap();
        assert_eq!(fs::read_to_string(&login).unwrap(), "REFRESHED");
    }

    #[test]
    fn the_no_native_catalog_keeps_only_the_model_without_its_native_tools() {
        let entry = |slug: &str| {
            json!({
                "slug": slug,
                "context_window": 272000,
                "apply_patch_tool_type": "freeform",
                "shell_type": "unified_exec",
                "experimental_supported_tools": ["clock"],
            })
        };
        let exported = json!({ "models": [entry("a"), entry("b")] }).to_string();
        let catalog: Value =
            serde_json::from_slice(&no_native_catalog(exported.as_bytes(), "b").unwrap()).unwrap();
        assert_eq!(
            catalog,
            json!({ "models": [{
                "slug": "b",
                "context_window": 272000,
                "apply_patch_tool_type": null,
                "shell_type": "disabled",
                "experimental_supported_tools": [],
                "supports_search_tool":false,
            }] })
        );
        let mut missing = entry("b");
        missing
            .as_object_mut()
            .unwrap()
            .remove("apply_patch_tool_type");
        for bad in [
            "not json".to_owned(),
            json!({ "data": [entry("b")] }).to_string(),
            json!({ "models": [entry("a")] }).to_string(),
            json!({ "models": [entry("b"), entry("b")] }).to_string(),
            json!({ "models": ["b"] }).to_string(),
            json!({ "models": [missing] }).to_string(),
        ] {
            assert!(no_native_catalog(bad.as_bytes(), "b").is_err(), "{bad}");
        }
    }

    #[test]
    fn a_gateway_launch_sends_every_request_to_it_with_the_fixed_key_helper() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("codex-home");
        fs::create_dir(&home).unwrap();
        let host_login = dir.path().join("host-auth.json");
        fs::write(&host_login, "LOGIN").unwrap();
        std::os::unix::fs::symlink(&host_login, home.join("auth.json")).unwrap();
        let dirs = BotDirs {
            root: dir.path().to_owned(),
            project: dir.path().join("project"),
            provider_home: home.clone(),
        };
        let login = Login::Proxy(Arc::new(Gateway {
            base: super::super::access::BaseUrl::parse("https://proxy.example/v1").unwrap(),
            key: "proxy-key-never-on-disk".to_owned().into(),
        }));
        let env = prepare(&dirs, &login, Some(URL), true).unwrap();
        let text = fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(!text.contains("proxy-key-never-on-disk"));
        let table: toml::Table = toml::from_str(&text).unwrap();
        let config = serde_json::to_value(table).unwrap();
        assert_eq!(config["model_provider"], "else-proxy");
        assert_eq!(
            config["model_providers"]["else-proxy"],
            json!({
                "name": "CLIProxyAPI",
                "base_url": "https://proxy.example/v1",
                "wire_api": "responses",
                "requires_openai_auth": false,
                "supports_websockets": false,
                "auth": { "command": "/usr/bin/printenv", "args": ["ELSE_PROXY_KEY"] },
            })
        );
        assert_eq!(config["features"]["hooks"], false);
        assert_eq!(config["agents"]["enabled"], false);
        assert_eq!(config["mcp_servers"]["elsebot"]["url"], URL);
        assert!(
            fs::symlink_metadata(home.join("auth.json")).is_err(),
            "no ChatGPT login to fall back to"
        );
        assert_eq!(fs::read_to_string(&host_login).unwrap(), "LOGIN");
        assert_eq!(
            env,
            [
                ("CODEX_HOME".to_owned(), home.display().to_string()),
                (
                    "ELSE_PROXY_KEY".to_owned(),
                    "proxy-key-never-on-disk".to_owned()
                ),
            ]
        );
        prepare(&dirs, &Login::Host(host_login.clone()), Some(URL), true).unwrap();
        assert_eq!(fs::read_link(home.join("auth.json")).unwrap(), host_login);
        assert!(!config_toml(Some(URL), true, None).contains("model_provider"));
    }

    #[test]
    fn auth_file_location() {
        assert_eq!(
            host_auth_file(None, Some("/home/x")).unwrap(),
            PathBuf::from("/home/x/.codex/auth.json")
        );
        assert_eq!(
            host_auth_file(Some("/srv/codex"), Some("/home/x")).unwrap(),
            PathBuf::from("/srv/codex/auth.json")
        );
    }
}
