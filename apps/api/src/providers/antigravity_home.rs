//! Antigravity CLI's files for bots.
//!
//! `agy` reads its settings, MCP servers, hooks, custom agents, skills,
//! plugins and conversations from `~/.gemini` with no override, so each bot
//! runs it with its provider home as `HOME` and none of the owner's own
//! configuration loads. The Google sign-in lives in the OS keyring, which a
//! bot's run reaches through the inherited session bus.
//!
//! Every launch runs as the `elsebot` custom agent written here, whose
//! `tools` list is the only built-in tool set the model gets. else.bot's MCP
//! tools are registered eagerly, so no lazy schema has to be read from disk.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use zeroize::Zeroizing;

use super::access::Gateway;
use super::cli::files::{GRANT_ENV, replace_private};
use super::host::BotDirs;
use crate::app::tools::{SERVER_NAME, TOOL_NAMES};

pub const SIGNED_OUT: &str = "Antigravity isn't signed in on this server. Run `agy` there and \
                              sign in, or switch this bot to another model.";
/// The CLI's own words when a run has no usable sign-in.
const SIGNED_OUT_MARKERS: &[&str] = &[
    "Please sign in",
    "authentication required",
    "authentication failed",
];
/// The custom agent every launch selects with `--agent`.
pub const AGENT: &str = "elsebot";
/// The oldest CLI this adapter was verified against: its stream-json
/// input, `--conversation` refusing an unknown ID, agent tool lists, and
/// `PreToolUse` hooks that honor an explicit deny.
pub const MIN_VERSION: &str = "1.5.26";

/// The built-in tools a turn with the host tools gets, as an agent's
/// `tools` list names them. `view_file` also lists directories and
/// `run_command` also searches; Antigravity folds its other file tools
/// into these.
pub const HOST_TOOLS: &[&str] = &[
    "run_command",
    "view_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
];
/// The names the stream reports for [`HOST_TOOLS`] calls.
pub const HOST_STEPS: &[&str] = &["run_command", "read_file", "write_file", "edit_file"];
/// Tools Antigravity adds to every agent: `manage_task` acts only on
/// background tasks a turn started, and the resource tools read only the
/// configured MCP servers, which is else.bot's alone.
pub const ALWAYS_STEPS: &[&str] = &["manage_task", "list_resources", "read_resource"];
/// How a reported tool name spells an eagerly loaded else.bot tool:
/// `mcp_elsebot_<tool>`.
pub fn mcp_prefix() -> String {
    format!("mcp_{SERVER_NAME}_")
}

/// Whether `release` (`agy --version`, such as `1.5.26`) is at least
/// [`MIN_VERSION`], ignoring a pre-release or build suffix.
pub fn supported(release: &str) -> bool {
    let numbers = |release: &str| {
        let core = release
            .trim()
            .split(['-', '+', ' '])
            .next()
            .unwrap_or_default();
        let parts: Result<Vec<u32>, _> = core.split('.').map(str::parse).collect();
        parts.ok().filter(|parts| parts.len() == 3)
    };
    numbers(release).is_some_and(|parts| Some(parts) >= numbers(MIN_VERSION))
}

/// Whether the CLI's output says it has no usable sign-in.
pub fn signed_out(output: &str) -> bool {
    SIGNED_OUT_MARKERS
        .iter()
        .any(|marker| output.contains(marker))
}

/// What a launch's Antigravity signs in with.
#[derive(Clone)]
pub enum Login {
    /// The host's Google sign-in, which the CLI keeps in the OS keyring.
    Google,
    /// `GEMINI_API_KEY` from else-api's environment: requests go straight
    /// to the Gemini API.
    ApiKey(Arc<Zeroizing<String>>),
    /// A CLIProxyAPI gateway, through Antigravity's model gateway mode.
    Proxy(Arc<Gateway>),
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Google => f.write_str("Google"),
            Self::ApiKey(_) => f.write_str("ApiKey"),
            Self::Proxy(gateway) => write!(f, "Proxy({})", gateway.account()),
        }
    }
}

impl Login {
    /// The host's direct login: an API key when else-api has one,
    /// otherwise the Google sign-in.
    pub fn host() -> Self {
        match std::env::var("GEMINI_API_KEY") {
            Ok(key) if !key.trim().is_empty() => Self::ApiKey(Arc::new(Zeroizing::new(key))),
            _ => Self::Google,
        }
    }

    pub fn gateway(&self) -> Option<&Gateway> {
        match self {
            Self::Proxy(gateway) => Some(gateway),
            Self::Google | Self::ApiKey(_) => None,
        }
    }

    /// A stable, non-secret identity for session fingerprints.
    pub fn account(&self) -> String {
        use sha2::{Digest, Sha256};
        match self {
            Self::Google => "google".into(),
            Self::ApiKey(key) => format!(
                "gemini-api-key:{}",
                hex::encode(&Sha256::digest(key.as_bytes())[..8])
            ),
            Self::Proxy(gateway) => gateway.account(),
        }
    }

    /// The environment of a launch on `home` for `model`: its provider home
    /// as `HOME` with every XDG directory inside it, and the credentials.
    pub fn env(&self, home: &Path, model: Option<&str>) -> Vec<(String, String)> {
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let mut env = vec![
            ("HOME".into(), path(home)),
            ("XDG_CONFIG_HOME".into(), path(&home.join(".config"))),
            ("XDG_DATA_HOME".into(), path(&home.join(".local/share"))),
            ("XDG_CACHE_HOME".into(), path(&home.join(".cache"))),
            ("XDG_STATE_HOME".into(), path(&home.join(".local/state"))),
            ("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "1".into()),
            ("NO_COLOR".into(), "1".into()),
            ("DIRENV_DISABLE".into(), "1".into()),
        ];
        match self {
            Self::Google => {}
            Self::ApiKey(key) => env.push(("GEMINI_API_KEY".into(), key.as_str().to_owned())),
            Self::Proxy(gateway) => {
                env.push(("AGY_LLM_GATEWAY_URL".into(), gateway.base.root().to_owned()));
                env.push(("AGY_LLM_GATEWAY_WIRE_PROTOCOL".into(), "openai".into()));
                env.push((
                    "AGY_LLM_GATEWAY_API_KEY".into(),
                    gateway.key.as_str().to_owned(),
                ));
                // The CLI offers only the first 32 gateway models; naming
                // the turn's model keeps it selectable.
                if let Some(model) = model {
                    env.push(("AGY_LLM_GATEWAY_MODELS".into(), model.to_owned()));
                }
            }
        }
        env
    }
}

/// Where the CLI keeps its configuration under a bot's `HOME`.
fn config_dir(home: &Path) -> PathBuf {
    home.join(".gemini/config")
}

/// Where the CLI keeps its settings and conversations under a bot's `HOME`.
fn app_dir(home: &Path) -> PathBuf {
    home.join(".gemini/antigravity-cli")
}

/// What one launch writes into the bot's home.
pub struct Launch<'a> {
    pub login: &'a Login,
    /// The turn's system prompt, the agent's body.
    pub instructions: &'a str,
    /// else.bot's MCP endpoint and the turn's grant, when its tools are
    /// offered.
    pub tools: Option<(&'a str, &'a str)>,
    pub host_tools: bool,
    /// The bot's project, which the shell hook checks commands against.
    pub project: &'a Path,
}

/// Write the bot's Antigravity configuration before a launch: the agent,
/// settings, MCP servers, hooks, and plugins, replacing whatever a previous
/// turn or the CLI itself left there.
pub fn prepare(dirs: &BotDirs, launch: &Launch<'_>) -> std::io::Result<()> {
    let home = &dirs.provider_home;
    let config = config_dir(home);
    let agent = config.join("agents").join(AGENT);
    let app = app_dir(home);
    for dir in [&agent, &app] {
        fs::create_dir_all(dir)?;
    }
    replace_private(
        &agent,
        "agent.md",
        agent_md(launch.instructions, launch.host_tools).as_bytes(),
    )?;
    replace_private(
        &app,
        "settings.json",
        &serde_json::to_vec_pretty(&settings(launch.login, launch.host_tools))?,
    )?;
    let servers = match launch.tools {
        Some((url, grant)) => json!({ SERVER_NAME: mcp_server(url, grant) }),
        None => json!({}),
    };
    replace_private(
        &config,
        "mcp_config.json",
        &serde_json::to_vec_pretty(&json!({ "mcpServers": servers }))?,
    )?;
    let gate = launch
        .tools
        .filter(|_| launch.host_tools)
        .and_then(|(url, _)| hook_url(url, launch.project));
    let hooks = match &gate {
        Some(url) => {
            replace_private(&config, GATE_SCRIPT, gate_script(url).as_bytes())?;
            set_mode(&config.join(GATE_SCRIPT), 0o700)?;
            hooks_json()
        }
        None => json!({}),
    };
    replace_private(&config, "hooks.json", &serde_json::to_vec_pretty(&hooks)?)?;
    replace_private(
        &config,
        "config.json",
        &serde_json::to_vec_pretty(&json!({ "plugins": { "swarm": { "enabled": false } } }))?,
    )
}

/// The settings a run outside any bot needs, such as `agy models`: an API
/// key login is used only when the settings name it. It writes
/// The tool-less agent too, for a connection test, and the private
/// workspace such a run starts in.
pub fn prepare_scratch(home: &Path, login: &Login) -> std::io::Result<()> {
    let app = app_dir(home);
    let agent = config_dir(home).join("agents").join(AGENT);
    for dir in [&app, &agent, &home.join("workspace")] {
        fs::create_dir_all(dir)?;
    }
    replace_private(
        &agent,
        "agent.md",
        agent_md("Reply briefly.", false).as_bytes(),
    )?;
    replace_private(
        &app,
        "settings.json",
        &serde_json::to_vec_pretty(&settings(login, false))?,
    )
}

fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// The custom agent: the only built-in tools are the host's, when offered,
/// and its body is the turn's system prompt. An empty list gives the agent
/// no built-in tool beyond [`ALWAYS_STEPS`].
fn agent_md(instructions: &str, host_tools: bool) -> String {
    let tools = if host_tools { HOST_TOOLS } else { &[] };
    let tools = serde_json::to_string(tools).expect("tool names serialize");
    format!(
        "---\nname: {AGENT}\ndescription: else.bot's bot agent.\ntools: {tools}\nsubagent: false\n\
         mainAgent: true\nskills: []\nplugins: []\n---\n{instructions}\n"
    )
}

/// Settings forced for every session. Headless runs soft-deny anything that
/// would ask, so the allow rules are the whole policy: else.bot's MCP tools
/// always, and the host's commands and files when the turn offers them.
fn settings(login: &Login, host_tools: bool) -> serde_json::Value {
    let mut allow = vec![format!("mcp({SERVER_NAME}/*)")];
    if host_tools {
        allow.extend(["command(*)", "read_file(*)", "write_file(*)"].map(String::from));
    }
    let mut settings = json!({
        "agentMode": "accept-edits",
        "toolPermission": "request-review",
        "artifactReviewPolicy": "always-proceed",
        "enableTerminalSandbox": false,
        "allowNonWorkspaceAccess": host_tools,
        "disableSlashCommands": true,
        "useG1Credits": false,
        "permissions": { "allow": allow, "ask": [], "deny": [] },
    });
    if matches!(login, Login::ApiKey(_)) {
        settings["modelProvider"] = json!("gemini");
    }
    settings
}

/// else.bot's server, every tool registered up front. The CLI does not
/// expand variables in headers, so the turn's grant is written into this
/// private file; it stops working when the turn ends.
fn mcp_server(url: &str, grant: &str) -> serde_json::Value {
    let tools: serde_json::Map<String, serde_json::Value> = TOOL_NAMES
        .iter()
        .map(|tool| ((*tool).to_owned(), json!({ "eager": true })))
        .collect();
    json!({
        "serverUrl": url,
        "headers": { "Authorization": format!("Bearer {grant}") },
        "tools": tools,
    })
}

/// The host shell hook on the same server as the MCP endpoint at `url`,
/// naming the bot's project.
fn hook_url(url: &str, project: &Path) -> Option<String> {
    const PATH: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.');
    let project = project.to_string_lossy();
    let project = percent_encoding::utf8_percent_encode(&project, PATH);
    url.strip_suffix("/tools/v1/mcp")
        .map(|base| format!("{base}/hooks/v1/antigravity/pre-tool-use?project={project}"))
}

pub const GATE_SCRIPT: &str = "else-host-gate.sh";

/// Antigravity runs `PreToolUse` hooks as commands and lets a command
/// through when its hook fails or prints anything but a decision, so the
/// script passes on only a decision the API answered with HTTP 200 whose
/// reason is a well-formed JSON string, and denies otherwise. The
/// grant reaches curl through a config on a file descriptor, never on its
/// command line.
fn gate_script(url: &str) -> String {
    let deny = json!({
        "decision": "deny",
        "reason": "else.bot could not check this command, so it did not run.",
    });
    format!(
        r#"#!/bin/sh
ask() {{
	curl -sS --max-time 25 --config /dev/fd/3 -H 'Content-Type: application/json' \
		--write-out '\n%{{http_code}}' --data-binary @- '{url}' 3<<EOF
header = "Authorization: Bearer ${GRANT_ENV}"
EOF
}}
out=$(ask) || out=
case "$out" in
*'
200') out=${{out%'
200'}} ;;
*) out= ;;
esac
deny() {{
	printf '%s\n' '{deny}'
	exit 0
}}
case "$out" in
'{{"decision":"allow"}}') printf '%s\n' "$out"; exit 0 ;;
'{{"decision":"deny","reason":"'*'"}}') ;;
*) deny ;;
esac
reason=${{out#'{{"decision":"deny","reason":"'}}
reason=${{reason%'"}}'}}
rest=$(printf '%s' "$reason" | sed -e 's#\\[\\"/bfnrt]##g' -e 's#\\u[0-9a-fA-F]\{{4\}}##g')
case "$rest" in
*'"'* | *'\'* | *[![:print:]]*) deny ;;
esac
printf '%s\n' "$out"
"#
    )
}

/// The hook runs from the directory that holds `hooks.json`, so its
/// command needs no path the shell could split.
fn hooks_json() -> serde_json::Value {
    json!({
        "elsebot-host-shell": {
            "PreToolUse": [{
                "matcher": "run_command",
                "hooks": [{
                    "type": "command",
                    "command": format!("./{GATE_SCRIPT}"),
                    "timeout": 30,
                }],
            }],
        },
    })
}

/// Where every turn runs: a directory only else.bot writes. Antigravity
/// runs hooks and loads agents, rules, and MCP servers from its workspace
/// folders, and the bot's project is its computer's `~/work`, which a guest
/// can write, so the project is never one of them; turns reach it by path.
pub fn private_workspace(home: &Path) -> std::io::Result<PathBuf> {
    let dir = home.join("workspace");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Remove the turn's grant once its attempt has ended.
pub fn forget_grant(home: &Path) -> std::io::Result<()> {
    replace_private(
        &config_dir(home),
        "mcp_config.json",
        &serde_json::to_vec_pretty(&json!({ "mcpServers": {} }))?,
    )
}

/// The Antigravity conversation behind else.bot's native session `id`:
/// the CLI chooses its own conversation IDs, so each session's is kept in
/// `sessions/<id>` once the CLI reports it.
fn session_file(home: &Path, id: &str) -> Option<PathBuf> {
    uuid::Uuid::parse_str(id).ok()?;
    Some(home.join("sessions").join(id))
}

pub fn conversation(home: &Path, id: &str) -> Option<String> {
    let text = fs::read_to_string(session_file(home, id)?).ok()?;
    let conversation = text.trim();
    uuid::Uuid::parse_str(conversation).ok()?;
    Some(conversation.to_owned())
}

/// Record that native session `id` is Antigravity's `conversation`.
pub fn remember(home: &Path, id: &str, conversation: &str) -> std::io::Result<()> {
    let file = session_file(home, id).ok_or_else(|| std::io::Error::other("bad session ID"))?;
    uuid::Uuid::parse_str(conversation).map_err(std::io::Error::other)?;
    let dir = file.parent().expect("a session file has a directory");
    fs::create_dir_all(dir)?;
    replace_private(dir, id, conversation.as_bytes())
}

/// Whether native session `id` names a conversation the bot's CLI still
/// holds.
pub fn session_exists(home: &Path, id: &str) -> bool {
    conversation(home, id).is_some_and(|conversation| {
        app_dir(home)
            .join("conversations")
            .join(format!("{conversation}.db"))
            .is_file()
    })
}

/// The models `agy models` prints, one `slug<TAB>label` per line; its
/// progress note and errors are not such rows. A model offered at several efforts is listed once per
/// effort, as `gemini-4-neon-high`; those collapse into one model with
/// those efforts, which `--effort` selects.
pub fn listed_models(printed: &str) -> Vec<super::models::Listed> {
    use super::models::Listed;
    const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
    let slugs: Vec<&str> = printed
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(slug, _)| slug.trim())
        .filter(|slug| super::definitions::any_id(slug))
        .collect();
    let variant = |slug: &str| {
        EFFORTS.iter().find_map(|effort| {
            slug.strip_suffix(effort)
                .and_then(|base| base.strip_suffix('-'))
                .filter(|base| !base.is_empty())
                .map(|base| (base.to_owned(), (*effort).to_owned()))
        })
    };
    let mut listed: Vec<Listed> = Vec::new();
    for slug in &slugs {
        let grouped = variant(slug).filter(|(base, _)| {
            slugs
                .iter()
                .filter(|other| variant(other).is_some_and(|(b, _)| b == *base))
                .count()
                > 1
        });
        match grouped {
            Some((base, effort)) => match listed.iter_mut().find(|m| m.id == base) {
                Some(model) => model.efforts.get_or_insert_with(Vec::new).push(effort),
                None => listed.push(Listed {
                    id: base,
                    efforts: Some(vec![effort]),
                    tiers: None,
                }),
            },
            None if !listed.iter().any(|m| m.id == *slug) => listed.push(Listed::id(*slug)),
            None => {}
        }
    }
    for model in &mut listed {
        if let Some(efforts) = &mut model.efforts {
            efforts.sort_by_key(|e| EFFORTS.iter().position(|known| known == e));
        }
    }
    listed
}
