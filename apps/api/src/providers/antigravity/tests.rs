use super::*;
use crate::app::providers::{Availability, Profile, Provider};
use crate::providers::cli::attempt::Event;
use serde_json::Value;
use uuid::Uuid;

const MCP_CALL: &str = include_str!("fixtures/mcp_call.jsonl");
const HOST_SHELL_GATE: &str = include_str!("fixtures/host_shell_gate.jsonl");
const INTERRUPTED: &str = include_str!("fixtures/interrupted.jsonl");
const SIGNED_OUT_RUN: &str = include_str!("fixtures/signed_out.jsonl");
const UNKNOWN_MODEL: &str = include_str!("fixtures/unknown_model.jsonl");
const MODEL: &str = "claude-sonnet-5-5";

fn lines(recorded: &str) -> Vec<Value> {
    recorded
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Feed a recorded stream to a tracker: every event it read, then the
/// outcome of its terminal result, or the first violation.
fn replay(
    t: &mut Tracker,
    recorded: &str,
    stopping: Option<StopCause>,
) -> Result<(Vec<Event<Terminal>>, TurnOutcome), Violation> {
    let mut seen = Vec::new();
    let mut accepted = false;
    for event in lines(recorded) {
        for read in t.on(&event)? {
            accepted |= matches!(read, Event::Accepted { .. });
            if let Event::Finished(terminal) = read {
                return Ok((seen, t.outcome(terminal, stopping, accepted)));
            }
            seen.push(read);
        }
    }
    panic!("the stream has no result");
}

fn text(events: &[Event<Terminal>]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn opened(t: &mut Tracker) -> String {
    let init = lines(MCP_CALL).remove(0);
    t.on(&init).unwrap();
    init["conversation_id"].as_str().unwrap().to_owned()
}

fn step(conversation: &str, extra: Value) -> Value {
    let mut step = json!({"conversation_id": conversation, "step_index": 5, "state": "DONE"});
    step.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({"event": "step_update", "step_update": step})
}

#[test]
fn an_else_bot_tool_call_streams_its_reply_and_completes() {
    let mut t = Tracker::new(MODEL, None, ToolSet::Elsebot);
    let (events, outcome) = replay(&mut t, MCP_CALL, None).unwrap();
    assert_eq!(outcome, TurnOutcome::Completed);
    assert_eq!(
        events[0],
        Event::Accepted {
            model: MODEL.into(),
            native_turn: "b2361103-e9fd-4078-b9b8-e46a7cc02724".into(),
        }
    );
    assert_eq!(
        text(&events),
        "The elsebot `mcp_list` tool returned `ECHO:{\"text\": \"zebra\"}`. It echoed back the argument I sent.\n"
    );
    assert_eq!(
        events.iter().filter(|e| **e == Event::EndMessage).count(),
        1,
        "a reply step without text ends no message"
    );
    assert!(!events.contains(&Event::Parked));
    assert_eq!(
        t.conversation(),
        Some("b2361103-e9fd-4078-b9b8-e46a7cc02724")
    );
    assert!(t.resumable(&TurnOutcome::Completed));
    assert!(!t.resumable(&TurnOutcome::Interrupted));
}

#[test]
fn every_settled_step_adds_its_tokens_with_cache_reads_in_input() {
    let mut t = Tracker::new(MODEL, None, ToolSet::Elsebot);
    let conversation = opened(&mut t);
    let events = t
        .on(&step(
            &conversation,
            json!({"step_type": "agent_response", "usage": {"input_tokens": 241, "output_tokens": 131, "thinking_tokens": 40, "cache_read_tokens": 4238, "total_tokens": 372}}),
        ))
        .unwrap();
    assert_eq!(
        events,
        vec![Event::Usage(crate::app::providers::Usage {
            input: 4479,
            cached_input: 4238,
            cache_write: 0,
            output: 131,
        })]
    );
    let active = step(
        &conversation,
        json!({"state": "ACTIVE", "step_type": "agent_response", "usage": {"input_tokens": 9}}),
    );
    assert_eq!(
        t.on(&active),
        Ok(vec![]),
        "a running step's usage is not final"
    );
}

#[test]
fn the_host_shell_runs_only_in_a_turn_with_the_host_tools() {
    let mut host = Tracker::new(MODEL, None, ToolSet::HostAndElsebot);
    let (events, outcome) = replay(&mut host, HOST_SHELL_GATE, None).unwrap();
    assert_eq!(outcome, TurnOutcome::Completed);
    assert!(text(&events).contains("forbidden-two"));

    let mut elsebot_only = Tracker::new(MODEL, None, ToolSet::Elsebot);
    assert_eq!(
        replay(&mut elsebot_only, HOST_SHELL_GATE, None).unwrap_err(),
        Violation::policy("Antigravity called a tool else.bot does not allow: run_command")
    );
}

#[test]
fn a_stop_ends_as_interrupted_and_an_unrequested_interruption_fails() {
    let mut t = Tracker::new(MODEL, None, ToolSet::HostAndElsebot);
    assert_eq!(
        replay(&mut t, INTERRUPTED, Some(StopCause::Owner))
            .unwrap()
            .1,
        TurnOutcome::Interrupted
    );
    let mut t = Tracker::new(MODEL, None, ToolSet::HostAndElsebot);
    assert_eq!(
        replay(&mut t, INTERRUPTED, None).unwrap().1,
        TurnOutcome::failed(
            FailureCode::ProviderFailed,
            "Antigravity was interrupted: interrupted"
        )
    );
}

#[test]
fn a_run_refused_before_any_conversation_fails_with_the_cli_error() {
    let mut t = Tracker::new(MODEL, None, ToolSet::Elsebot);
    let (_, outcome) = replay(&mut t, SIGNED_OUT_RUN, None).unwrap();
    assert_eq!(
        outcome,
        TurnOutcome::failed(
            FailureCode::ProviderFailed,
            "Antigravity stopped before opening a conversation: authentication failed or timed out"
        )
    );
    assert_eq!(t.conversation(), None);

    let mut t = Tracker::new("nope-model", None, ToolSet::Elsebot);
    let TurnOutcome::Failed { message, .. } = replay(&mut t, UNKNOWN_MODEL, None).unwrap().1 else {
        panic!("an unknown model fails");
    };
    assert!(message.contains("is not recognized"), "{message}");
}

#[test]
fn a_signed_out_turn_reports_the_sign_in_step_unless_a_gateway_refused_it() {
    let agy = AntigravityCli;
    let ready = |login| Ready {
        host: Host::new(Path::new("/data"), Path::new("/bots")),
        program: PathBuf::new().into(),
        version: "1.5.26".into(),
        login,
    };
    let input = crate::providers::cli::session::tests::input();
    let refused = TurnOutcome::failed(
        FailureCode::ProviderFailed,
        "Antigravity stopped before opening a conversation: authentication failed or timed out",
    );
    assert_eq!(
        agy.concluded(&ready(Login::Google), &input, false, refused.clone()),
        TurnOutcome::failed(FailureCode::ProviderUnavailable, SIGNED_OUT)
    );
    assert_eq!(
        agy.concluded(&ready(gateway_login()), &input, false, refused.clone()),
        refused
    );
}

#[test]
fn events_outside_the_turns_policy_end_the_attempt() {
    let init = lines(MCP_CALL).remove(0);
    let conversation = init["conversation_id"].as_str().unwrap().to_owned();
    let edit = |change: fn(&mut Value)| {
        let mut event = init.clone();
        change(&mut event);
        event
    };
    for event in [
        edit(|e| e["init"]["model"] = json!("gemini-4-neon")),
        edit(|e| e["init"]["agent"] = Value::Null),
        edit(|e| e["init"]["permission_mode"] = json!("always-proceed")),
        edit(|e| e["conversation_id"] = json!("not-a-uuid")),
        json!({"event": "step_update", "step_update": {"conversation_id": conversation, "state": "DONE", "step_type": "user_input"}}),
        json!({"event": "control_request"}),
    ] {
        assert!(
            Tracker::new(MODEL, None, ToolSet::Elsebot)
                .on(&event)
                .is_err(),
            "{event}"
        );
    }
    let resumed = Uuid::new_v4().to_string();
    assert!(
        Tracker::new(MODEL, Some(&resumed), ToolSet::Elsebot)
            .on(&init)
            .is_err(),
        "a resumed session continues only its own conversation"
    );

    for extra in [
        json!({"step_type": "tool", "tool_name": "invoke_subagent", "tool_info": {"name": "invoke_subagent"}}),
        json!({"step_type": "tool", "tool_name": "browser_subagent", "tool_info": {}}),
        json!({"step_type": "tool", "tool_name": "mcp_elsebot_not_a_tool", "tool_info": {}}),
        json!({"step_type": "tool", "tool_name": "mcp_github_create_issue", "tool_info": {}}),
        json!({"step_type": "tool", "tool_name": "call_mcp_tool", "tool_info": {"parameters": {"ServerName": "github", "ToolName": "mcp_list"}}}),
        json!({"step_type": "agent_response", "subagent_info": {"subagents": []}}),
        json!({"step_type": "agent_response", "conversation_id": "a-child-conversation"}),
    ] {
        let mut t = Tracker::new(MODEL, None, ToolSet::HostAndElsebot);
        let conversation = opened(&mut t);
        assert!(
            t.on(&step(&conversation, extra.clone())).is_err(),
            "{extra}"
        );
    }
    let mut t = Tracker::new(MODEL, None, ToolSet::Elsebot);
    let conversation = opened(&mut t);
    for allowed in ["manage_task", "list_resources", "read_resource"] {
        let call = json!({"step_type": "tool", "tool_name": allowed, "tool_info": {}});
        assert_eq!(t.on(&step(&conversation, call)), Ok(vec![]), "{allowed}");
    }
}

#[test]
fn a_parked_else_bot_result_parks_the_turn_through_either_call_form() {
    let parked = r#"{"parked":true,"status":"pending"}"#;
    for call in [
        json!({"tool_name": "mcp_elsebot_mcp_request", "tool_info": {"name": "mcp_elsebot_mcp_request", "parameters": {}, "output": parked}}),
        json!({"tool_name": "call_mcp_tool", "tool_info": {"parameters": {"ServerName": "elsebot", "ToolName": "mcp_request"}, "output": parked}}),
    ] {
        let mut t = Tracker::new(MODEL, None, ToolSet::Elsebot);
        let conversation = opened(&mut t);
        let mut done = call.clone();
        done["step_type"] = json!("tool");
        assert_eq!(
            t.on(&step(&conversation, done)),
            Ok(vec![Event::Parked]),
            "{call}"
        );
    }
    let mut t = Tracker::new(MODEL, None, ToolSet::Elsebot);
    let conversation = opened(&mut t);
    let failed = json!({"state": "ERROR", "step_type": "tool", "tool_name": "mcp_elsebot_mcp_request",
        "tool_info": {"error": {"type": "TOOL_ERROR", "message": "denied"}}});
    assert_eq!(t.on(&step(&conversation, failed)), Ok(vec![]));
}

#[test]
fn agy_models_collapses_effort_variants_into_one_model() {
    let printed = "Fetching available models...\n\
        gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)\n\
        gemini-4-neon-high\tGemini 4 Neon (High)\n\
        gemini-4-neon-low\tGemini 4 Neon (Low)\n\
        gemini-4-carbon-high\tGemini 4 Carbon (High)\n\
        gemini-pro-orchestrator\tOrchestrator (Carbon)\n\
        claude-sonnet-5-5\tclaude-sonnet-5-5\n";
    let listed = antigravity_home::listed_models(printed);
    let ids: Vec<(&str, Option<Vec<String>>)> = listed
        .iter()
        .map(|m| (m.id.as_str(), m.efforts.clone()))
        .collect();
    let efforts = |list: &[&str]| Some(list.iter().map(|e| (*e).to_owned()).collect());
    assert_eq!(
        ids,
        [
            ("gemini-4-neon", efforts(&["low", "high", "xhigh"])),
            ("gemini-4-carbon-high", None),
            ("gemini-pro-orchestrator", None),
            ("claude-sonnet-5-5", None),
        ]
    );
    assert!(antigravity_home::listed_models("ERROR\n").is_empty());
    assert!(
        antigravity_home::listed_models(
            "Fetching available models...\nError: Please sign in to view available models."
        )
        .is_empty()
    );
}

#[test]
fn versions_before_the_verified_cli_are_unsupported() {
    assert!(antigravity_home::supported("1.5.26"));
    assert!(antigravity_home::supported("1.6.0\n"));
    assert!(antigravity_home::supported("1.5.30-beta.1"));
    assert!(!antigravity_home::supported("1.5.25"));
    assert!(!antigravity_home::supported("garbage"));
}

#[tokio::test]
async fn an_old_cli_is_unavailable_with_the_update_step() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let agy = root.path().join("agy");
    std::fs::write(&agy, "#!/bin/sh\necho 1.5.20\n").unwrap();
    std::fs::set_permissions(&agy, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let provider = Antigravity::detect(Some(host), Some(agy), gateway_login()).await;
    assert_eq!(
        provider.availability(),
        Availability::Unavailable(
            "Antigravity CLI 1.5.20 is older than 1.5.26. Run `agy update` on this server.".into()
        )
    );
}

#[tokio::test]
async fn a_signed_out_host_is_unavailable_with_the_sign_in_step() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let agy = root.path().join("agy");
    std::fs::write(
        &agy,
        "#!/bin/sh\n[ \"$1\" = --version ] && { echo 1.5.26; exit 0; }\n\
         echo 'Fetching available models...' >&2\n\
         echo 'Error: Please sign in to view available models.' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&agy, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let provider = Antigravity::detect(Some(host), Some(agy), Login::Google).await;
    assert_eq!(
        provider.availability(),
        Availability::Unavailable(SIGNED_OUT.into())
    );
}

fn gateway_login() -> Login {
    Login::Proxy(std::sync::Arc::new(crate::providers::access::Gateway {
        base: crate::providers::access::BaseUrl::parse("http://127.0.0.1:8317/").unwrap(),
        key: "proxy-key-never-on-disk".to_owned().into(),
    }))
}

fn files(home: &Path) -> String {
    let mut text = String::new();
    for entry in walk(home) {
        text.push_str(&std::fs::read_to_string(entry).unwrap_or_default());
    }
    text
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_bot_home_offers_only_the_turns_tools_and_keeps_the_gateway_key_off_disk() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let dirs = host.bot_dirs(Uuid::new_v4(), ID).unwrap();
    let home = &dirs.provider_home;
    let config = home.join(".gemini/config");
    let read = |path: &str| std::fs::read_to_string(home.join(path)).unwrap();
    let json = |path: &str| serde_json::from_str::<Value>(&read(path)).unwrap();
    let login = gateway_login();
    antigravity_home::prepare(
        &dirs,
        &antigravity_home::Launch {
            login: &login,
            instructions: "Be helpful.",
            tools: Some(("http://127.0.0.1:7878/tools/v1/mcp", "grant-1")),
            host_tools: true,
            project: Path::new("/srv/bots/my project"),
        },
    )
    .unwrap();
    let agent = read(".gemini/config/agents/elsebot/agent.md");
    assert!(agent.contains(
        "tools: [\"run_command\",\"view_file\",\"write_to_file\",\"replace_file_content\",\"multi_replace_file_content\"]"
    ));
    assert!(agent.ends_with("---\nBe helpful.\n"));
    let server = &json(".gemini/config/mcp_config.json")["mcpServers"]["elsebot"];
    assert_eq!(server["serverUrl"], "http://127.0.0.1:7878/tools/v1/mcp");
    assert_eq!(server["headers"]["Authorization"], "Bearer grant-1");
    assert_eq!(server["tools"]["mcp_request"]["eager"], true);
    let settings = json(".gemini/antigravity-cli/settings.json");
    assert_eq!(
        settings["permissions"]["allow"],
        json!([
            "mcp(elsebot/*)",
            "command(*)",
            "read_file(*)",
            "write_file(*)"
        ])
    );
    assert_eq!(settings["enableTerminalSandbox"], false);
    assert_eq!(settings["disableSlashCommands"], true);
    let hook = &json(".gemini/config/hooks.json")["elsebot-host-shell"]["PreToolUse"][0];
    assert_eq!(hook["matcher"], "run_command");
    assert_eq!(hook["hooks"][0]["command"], "./else-host-gate.sh");
    assert!(config.join(antigravity_home::GATE_SCRIPT).is_file());
    let script = read(".gemini/config/else-host-gate.sh");
    assert!(script.contains(
        "'http://127.0.0.1:7878/hooks/v1/antigravity/pre-tool-use?project=/srv/bots/my%20project'"
    ));
    assert!(
        !script.contains("grant-1"),
        "the script reads the grant from its environment"
    );
    assert_eq!(
        json(".gemini/config/config.json")["plugins"]["swarm"]["enabled"],
        false
    );
    for file in walk(home) {
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode & 0o077, 0, "{} is private", file.display());
    }
    assert!(!files(home).contains("proxy-key-never-on-disk"));
    let env = login.env(home, Some(MODEL));
    for pair in [
        ("AGY_LLM_GATEWAY_URL", "http://127.0.0.1:8317"),
        ("AGY_LLM_GATEWAY_API_KEY", "proxy-key-never-on-disk"),
        ("AGY_LLM_GATEWAY_MODELS", MODEL),
        ("HOME", home.to_str().unwrap()),
    ] {
        assert!(env.contains(&(pair.0.into(), pair.1.into())), "{pair:?}");
    }

    antigravity_home::prepare(
        &dirs,
        &antigravity_home::Launch {
            login: &Login::Google,
            instructions: "Be helpful.",
            tools: None,
            host_tools: false,
            project: &dirs.project,
        },
    )
    .unwrap();
    assert!(read(".gemini/config/agents/elsebot/agent.md").contains("tools: []"));
    assert_eq!(
        json(".gemini/config/mcp_config.json"),
        json!({"mcpServers": {}})
    );
    assert_eq!(json(".gemini/config/hooks.json"), json!({}));
    assert!(
        !files(home).contains("grant-1"),
        "a later turn drops the grant"
    );
    assert_eq!(
        json(".gemini/antigravity-cli/settings.json")["permissions"]["allow"],
        json!(["mcp(elsebot/*)"])
    );
}

#[test]
fn an_api_key_login_names_the_gemini_provider_and_stays_in_the_environment() {
    let root = tempfile::tempdir().unwrap();
    let login = Login::ApiKey(std::sync::Arc::new("AIza-test-key".to_owned().into()));
    antigravity_home::prepare_scratch(root.path(), &login).unwrap();
    let settings =
        std::fs::read_to_string(root.path().join(".gemini/antigravity-cli/settings.json")).unwrap();
    assert!(settings.contains("\"modelProvider\": \"gemini\""));
    assert!(!settings.contains("AIza-test-key"));
    assert!(
        login
            .env(root.path(), None)
            .contains(&("GEMINI_API_KEY".into(), "AIza-test-key".into()))
    );
    assert!(login.account().starts_with("gemini-api-key:"));
    assert!(!login.account().contains("AIza"));
}

/// Run the bot's gate script against a server that answers every request
/// with `reply` (`None`: nothing listens), as Antigravity runs it: from the
/// config directory, the event on stdin, the grant in its environment.
async fn gate(reply: Option<&'static str>) -> (Value, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let dirs = host.bot_dirs(Uuid::new_v4(), ID).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/tools/v1/mcp", listener.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    match reply {
        None => drop(listener),
        Some(reply) => {
            let seen = seen.clone();
            tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = vec![0; 16 * 1024];
                let read = socket.read(&mut request).await.unwrap();
                *seen.lock().unwrap() = String::from_utf8_lossy(&request[..read]).into_owned();
                socket.write_all(reply.as_bytes()).await.unwrap();
            });
        }
    }
    antigravity_home::prepare(
        &dirs,
        &antigravity_home::Launch {
            login: &Login::Google,
            instructions: "",
            tools: Some((&url, "grant")),
            host_tools: true,
            project: &dirs.project,
        },
    )
    .unwrap();
    let config = dirs.provider_home.join(".gemini/config");
    let mut child = tokio::process::Command::new("sh")
        .args(["-c", "./else-host-gate.sh"])
        .current_dir(&config)
        .env("ELSE_TASK_GRANT", "grant-xyz")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(br#"{"toolCall":{"name":"run_command","args":{"CommandLine":"ls"}}}"#)
        .await
        .unwrap();
    drop(stdin);
    let output = child.wait_with_output().await.unwrap();
    let decision = serde_json::from_slice(&output.stdout).unwrap();
    let request = seen.lock().unwrap().clone();
    (decision, request)
}

fn http(status: &str, body: &str) -> &'static str {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .leak()
}

#[tokio::test]
async fn the_host_gate_passes_on_only_the_apis_decisions_and_otherwise_denies() {
    let (allowed, request) = gate(Some(http("200 OK", r#"{"decision":"allow"}"#))).await;
    assert_eq!(allowed, json!({"decision": "allow"}));
    assert!(
        request.contains("authorization: Bearer grant-xyz")
            || request.contains("Authorization: Bearer grant-xyz"),
        "{request}"
    );
    assert!(request.contains("project="), "{request}");
    let reason = r#"{"decision":"deny","reason":"else.bot blocked this command."}"#;
    assert_eq!(
        gate(Some(http("200 OK", reason))).await.0,
        json!({"decision": "deny", "reason": "else.bot blocked this command."})
    );
    for reply in [
        None,
        Some(http("200 OK", "<html>proxy login</html>")),
        Some(http("200 OK", "{}")),
        Some(http(
            "200 OK",
            "{\"decision\":\"deny\",\"reason\":\"two\nlines\"}",
        )),
        Some(http(
            "200 OK",
            r#"{"decision":"deny","reason":"an "unescaped" quote"}"#,
        )),
        Some(http(
            "200 OK",
            r#"{"decision":"deny","reason":"a bad \q escape"}"#,
        )),
        Some(http("302 Found", r#"{"decision":"allow"}"#)),
        Some(http("500 Internal Server Error", r#"{"decision":"allow"}"#)),
    ] {
        let (decision, _) = gate(reply).await;
        assert_eq!(decision["decision"], "deny", "{reply:?}: {decision}");
        assert_eq!(
            decision["reason"],
            "else.bot could not check this command, so it did not run."
        );
    }
    let escaped = r#"{"decision":"deny","reason":"ask with exactly\n```\ncd '/tmp/a b' && rm -rf \"x\"\n```"}"#;
    assert_eq!(
        gate(Some(http("200 OK", escaped))).await.0,
        serde_json::from_str::<Value>(escaped).unwrap(),
        "a reason with valid escapes reaches agy unchanged"
    );
}

#[test]
fn a_stop_the_cli_confirmed_is_an_interruption_before_the_prompt_was_acknowledged() {
    let interrupted = Terminal {
        status: "ERROR".into(),
        error: "interrupted".into(),
        finished_reason: Some("interrupted".into()),
    };
    let unopened = Tracker::new(MODEL, None, ToolSet::Elsebot);
    assert_eq!(
        unopened.outcome(interrupted.clone(), Some(StopCause::Owner), false),
        TurnOutcome::Interrupted
    );
    let mut opened_only = Tracker::new(MODEL, None, ToolSet::Elsebot);
    opened(&mut opened_only);
    assert_eq!(
        opened_only.outcome(interrupted.clone(), Some(StopCause::Owner), false),
        TurnOutcome::Interrupted
    );
    let failed = Terminal {
        status: "ERROR".into(),
        error: "boom".into(),
        finished_reason: Some("error".into()),
    };
    assert!(matches!(
        opened_only.outcome(failed, Some(StopCause::Owner), false),
        TurnOutcome::Uncertain { .. }
    ));
}

#[test]
fn a_session_whose_conversation_could_not_be_recorded_is_not_resumed() {
    let root = tempfile::tempdir().unwrap();
    let native = Uuid::new_v4().to_string();
    let session = |home: PathBuf| Session {
        tracker: Tracker::new(MODEL, None, ToolSet::Elsebot),
        home,
        native_id: native.clone(),
        recorded: Recorded::Pending,
    };
    let init = lines(MCP_CALL).remove(0);
    let mut saved = session(root.path().to_owned());
    saved.on(&init).unwrap();
    assert!(saved.resumable(&TurnOutcome::Completed));
    assert!(antigravity_home::conversation(root.path(), &native).is_some());

    let blocked = root.path().join("blocked");
    std::fs::write(&blocked, "a file where the home should be").unwrap();
    let mut unsaved = session(blocked);
    unsaved.on(&init).unwrap();
    assert!(!unsaved.resumable(&TurnOutcome::Completed));
}

#[test]
fn sessions_resume_only_a_recorded_conversation_the_cli_still_holds() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let native = Uuid::new_v4().to_string();
    let conversation = Uuid::new_v4().to_string();
    assert!(!antigravity_home::session_exists(home, &native));
    antigravity_home::remember(home, &native, &conversation).unwrap();
    assert_eq!(
        antigravity_home::conversation(home, &native),
        Some(conversation.clone())
    );
    assert!(
        !antigravity_home::session_exists(home, &native),
        "the CLI no longer holds it"
    );
    let db = home.join(".gemini/antigravity-cli/conversations");
    std::fs::create_dir_all(&db).unwrap();
    std::fs::write(db.join(format!("{conversation}.db")), "").unwrap();
    assert!(antigravity_home::session_exists(home, &native));
    assert!(!antigravity_home::session_exists(home, "../../escape"));
    assert!(antigravity_home::remember(home, &native, "../not-a-uuid").is_err());
}

#[tokio::test]
async fn profiles_reject_settings_the_cli_cannot_apply() {
    let agy = Antigravity::detect(None, None, Login::Google).await;
    let profile = |model: &str, effort: &str| Profile {
        model: model.into(),
        reasoning_effort: effort.into(),
        service_tier: "default".into(),
    };
    assert!(
        agy.validate_profile(&profile("gemini-4-neon", "high"))
            .is_ok()
    );
    assert!(
        agy.validate_profile(&profile("gemini-4-neon", "default"))
            .is_ok()
    );
    assert!(
        agy.validate_profile(&profile("gemini-4-neon", "ultra"))
            .is_err()
    );
    assert!(agy.validate_profile(&profile("two words", "high")).is_err());
}

pub(crate) fn pinned_fingerprints() -> Vec<(String, &'static str, String)> {
    let mut agy = Antigravity::new(
        AntigravityCli,
        Ok(Ready {
            host: Host::new(Path::new("/data"), Path::new("/bots")),
            program: PathBuf::new().into(),
            version: "1.5.26".into(),
            login: Login::Google,
        }),
    )
    .with_tools("http://127.0.0.1:1/mcp".into());
    let mut input = crate::providers::cli::session::tests::input();
    input.bot_name = "Golden".into();
    input.delegation.registry = vec![(Uuid::from_u128(7), "Other".into())];
    let profile = Profile {
        model: "gemini-4-neon".into(),
        reasoning_effort: "high".into(),
        service_tier: "default".into(),
    };
    crate::providers::fingerprints::each_case(
        &mut input,
        [
            "16ecdb7bda0723ecef3bced52210ee19",
            "6ba92285cbc915d3fe3ed4189005953b",
            "e1e7169e110250e5748801fa9c36a9ae",
            "be9f045b6081489293984f893da6669a",
        ],
        |input, tools| {
            if !tools {
                agy.tool_url = None;
            }
            agy.fingerprint(&agy.ready().unwrap(), &profile, input)
        },
    )
}

#[tokio::test]
async fn a_direct_login_is_available_only_when_it_lists_models() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let availability = |name: &str, models: &str, login: Login| {
        let agy = root.path().join(name);
        std::fs::write(
            &agy,
            format!("#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 1.5.26; exit 0; }}\nprintf '%s' '{models}'\n"),
        )
        .unwrap();
        std::fs::set_permissions(&agy, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let host = host.clone();
        async move {
            Antigravity::detect(Some(host), Some(agy), login)
                .await
                .availability()
        }
    };
    assert_eq!(
        availability(
            "listed",
            "gemini-4-neon-high\tGemini 4 Neon (High)\n",
            Login::Google
        )
        .await,
        Availability::Available
    );
    assert_eq!(
        availability(
            "stdout",
            "Error: Please sign in to view available models.\n",
            Login::Google
        )
        .await,
        Availability::Unavailable(SIGNED_OUT.into())
    );
    let Availability::Unavailable(empty) = availability("empty", "", Login::Google).await else {
        panic!("a listing without models is not a usable login");
    };
    assert!(
        empty.starts_with("Antigravity could not list its models"),
        "{empty}"
    );
    let key = Login::ApiKey(std::sync::Arc::new("bad-key".to_owned().into()));
    let Availability::Unavailable(refused) =
        availability("key", "Error: API key not valid\n", key).await
    else {
        panic!("a refused key is unavailable");
    };
    assert!(refused.contains("GEMINI_API_KEY"), "{refused}");
    assert!(!refused.contains("bad-key"));
}

#[test]
fn a_dropped_turn_leaves_no_grant_and_attachments_resolve_from_the_workspace() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let dirs = host.bot_dirs(Uuid::new_v4(), ID).unwrap();
    antigravity_home::prepare(
        &dirs,
        &antigravity_home::Launch {
            login: &Login::Google,
            instructions: "",
            tools: Some(("http://127.0.0.1:1/tools/v1/mcp", "grant-to-forget")),
            host_tools: false,
            project: &dirs.project,
        },
    )
    .unwrap();
    assert!(files(&dirs.provider_home).contains("grant-to-forget"));
    drop(Session {
        tracker: Tracker::new(MODEL, None, ToolSet::Elsebot),
        home: dirs.provider_home.clone(),
        native_id: Uuid::new_v4().to_string(),
        recorded: Recorded::Pending,
    });
    assert!(!files(&dirs.provider_home).contains("grant-to-forget"));
}

#[tokio::test]
async fn attachments_are_copied_where_the_tools_start_whatever_the_guest_did_to_the_project() {
    use crate::app::messages::Attachment;
    use crate::app::providers::InputFile;
    use crate::providers::cli::session::{Opened, PreparedTurn};
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let dirs = host.bot_dirs(Uuid::new_v4(), ID).unwrap();
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dirs.project.join(".attachments")).unwrap();
    let mut input = crate::providers::cli::session::tests::input();
    let attachment = Attachment {
        id: Uuid::new_v4(),
        name: "plan.pdf".into(),
        media_type: "application/pdf".into(),
        size: 3,
    };
    input.files = vec![InputFile {
        attachment: attachment.clone(),
        data: b"pdf".to_vec().into(),
    }];
    let profile = Profile {
        model: "gemini-4-neon".into(),
        reasoning_effort: "default".into(),
        service_tier: "default".into(),
    };
    let ready = Ready {
        host: host.clone(),
        program: PathBuf::new().into(),
        version: "1.5.26".into(),
        login: Login::Google,
    };
    let workspace = AntigravityCli.workspace(&dirs, ToolSet::Host).unwrap();
    let turn = PreparedTurn::new(
        &input,
        "fp".into(),
        Opened::Fresh(Uuid::new_v4().to_string()),
    );
    let launch = AntigravityCli
        .launch(
            &ready,
            Start {
                input: &input,
                profile: &profile,
                dirs: &dirs,
                workspace: &workspace,
                tools: ToolSet::Host,
                tool_url: None,
                turn: &turn,
            },
        )
        .await
        .unwrap();
    let staged = workspace.join(crate::providers::attachments::relative_path(&attachment));
    assert_eq!(std::fs::read(&staged).unwrap(), b"pdf");
    assert!(!workspace.starts_with(&dirs.project));
    assert!(
        !std::fs::symlink_metadata(workspace.join(".attachments"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        !launch.args.iter().any(|a| a == "--effort"),
        "default leaves the model's own effort"
    );
}
