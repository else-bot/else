use super::*;
use crate::app::providers::{Availability, Profile, Provider};
use crate::app::providers::{FailureCode, Origin};
use crate::providers::cli::attempt::{Event, Protocol, StopCause, Violation};
use crate::providers::cli::turn::ToolSet;
use protocol::Terminal;
use serde_json::{Value, json};
use uuid::Uuid;

fn tracker(host: bool) -> Tracker {
    Tracker::new("grok-4.7", "session", ToolSet::new(host, true))
}

fn init(host: bool) -> Value {
    let mut tools = grok_home::MCP_TOOLS.to_vec();
    if host {
        tools.extend(grok_home::HOST_TOOLS.iter().map(|(_, name)| *name));
    }
    json!({"type":"system","subtype":"init","session_id":"session","model":"grok-4.7","tools":tools,"mcp_servers":[{"name":"elsebot","status":"connected"}]})
}

fn result(stop_reason: &str) -> Value {
    json!({"type":"result","subtype":"success","is_error":false,"stop_reason":stop_reason})
}

fn finish(t: &mut Tracker, event: &Value, stopping: Option<StopCause>) -> TurnOutcome {
    match t.on(event).unwrap().pop() {
        Some(Event::Finished(terminal)) => t.outcome(terminal, stopping, true),
        other => panic!("not terminal: {other:?}"),
    }
}

#[test]
fn a_native_grok_on_path_wins_and_the_installed_binary_replaces_anything_else() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, body: &str, mode: u32| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
        std::fs::set_permissions(&path, mode).unwrap();
        path
    };
    let native = file("path/grok", "\x7fELF", 0o755);
    let script = file("npm/.bin/grok", "#!/bin/sh\nexec node grok.js\n", 0o755);
    let home = dir.path().join("home");
    assert_eq!(installed(&home), None);
    file("home/bin/grok", "\x7fELF", 0o644);
    assert_eq!(installed(&home), None);
    let binary = file("home/bin/grok", "\x7fELF", 0o755);
    assert_eq!(installed(&home), Some(binary.clone()));

    let some = |path: &PathBuf| Some(path.clone());
    let chosen = |on_path: Result<Option<PathBuf>, String>, installed| {
        paths(choose(on_path.map(|p| p.map(Into::into)), installed))
    };
    assert_eq!(chosen(Ok(some(&native)), some(&binary)), Ok(some(&native)));
    assert_eq!(chosen(Ok(some(&script)), some(&binary)), Ok(some(&binary)));
    assert_eq!(chosen(Ok(None), some(&binary)), Ok(some(&binary)));
    assert_eq!(chosen(Err("shim".into()), some(&binary)), Ok(some(&binary)));
    assert_eq!(chosen(Ok(some(&script)), None), Ok(some(&script)));
    assert_eq!(chosen(Err("shim".into()), None), Err("shim".into()));
}

fn paths(found: Result<Option<super::super::Program>, String>) -> Result<Option<PathBuf>, String> {
    found.map(|p| p.map(|p| p.path().to_owned()))
}

#[tokio::test]
async fn a_configured_npm_script_gives_way_to_the_installed_binary() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, body: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&path, mode).unwrap();
        std::fs::canonicalize(path).unwrap()
    };
    let script = file("npm/.bin/grok", "#!/bin/sh\nexec node grok.js\n");
    let native = file("opt/grok", "\x7fELF");
    let home = dir.path().join("home");
    let host = Host::new(&dir.path().join("data"), &dir.path().join("bots"));
    assert_eq!(
        paths(lookup(&host, Some(&script), Some(&home)).await),
        Ok(Some(script.clone()))
    );
    let binary = file("home/bin/grok", "\x7fELF");
    let home = std::fs::canonicalize(home).unwrap();
    assert_eq!(
        paths(lookup(&host, Some(&script), Some(&home)).await),
        Ok(Some(binary))
    );
    assert_eq!(
        paths(lookup(&host, Some(&native), Some(&home)).await),
        Ok(Some(native))
    );
    let missing = dir.path().join("missing/grok");
    assert!(lookup(&host, Some(&missing), Some(&home)).await.is_err());
}

#[test]
fn text_is_streamed_once_and_only_a_terminal_result_completes() {
    let mut t = tracker(true);
    t.on(&init(true)).unwrap();
    assert_eq!(
        t.on(&json!({"type":"stream_event","event":{"type":"message_start","message":{"model":"grok-4.7"}}})),
        Ok(vec![Event::Accepted { model: "grok-4.7".into(), native_turn: "session".into() }])
    );
    assert_eq!(
        t.on(&json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hello"}}})),
        Ok(vec![Event::Text("hello".into())])
    );
    assert_eq!(
        t.on(&json!({"type":"assistant","message":{"model":"grok-4.7","content":[{"type":"text","text":"hello"}]}})),
        Ok(vec![])
    );
    assert_eq!(
        finish(&mut t, &result("end_turn"), None),
        TurnOutcome::Completed
    );
    assert!(t.resumable(&TurnOutcome::Completed));
    assert!(
        !t.resumable(&TurnOutcome::Interrupted),
        "only a completed native turn is resumed"
    );
}

#[test]
fn inventories_models_subagents_and_sessions_are_checked() {
    let edit = |change: fn(&mut Value)| {
        let mut event = init(true);
        change(&mut event);
        event
    };
    for event in [
        edit(|e| {
            e["tools"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name": "spawn_subagent"}))
        }),
        edit(|e| e["tools"].as_array_mut().unwrap().push(json!(7))),
        edit(|e| e["tools"] = json!("search_tool")),
        edit(|e| e["mcp_servers"][0]["status"] = json!("failed")),
        edit(|e| e["mcp_servers"][0]["name"] = json!(["elsebot"])),
        edit(|e| {
            e["mcp_servers"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"other","status":"connected"}))
        }),
        edit(|e| {
            e["mcp_servers"]
                .as_array_mut()
                .unwrap()
                .push(json!("elsebot"))
        }),
        edit(|e| e["model"] = json!("grok-4.6")),
        edit(|e| e["model"] = json!(4.7)),
        edit(|e| e["session_id"] = json!(1)),
        json!({"type":"assistant","parent_tool_use_id":"child"}),
        json!({"type":"system","subtype":"task_started"}),
        json!({"type":"assistant","session_id":"another"}),
        json!({"type":"control_request"}),
        json!({"subtype":"init"}),
    ] {
        assert!(tracker(true).on(&event).is_err(), "{event}");
    }
    assert!(tracker(false).on(&init(true)).is_err());
    assert!(tracker(false).on(&init(false)).is_ok());
    let mut t = tracker(true);
    t.on(&init(true)).unwrap();
    assert!(t.on(&init(true)).is_err(), "a second inventory is refused");
}

#[test]
fn an_inventory_without_some_allowed_tools_opens_and_only_extras_are_named() {
    let grok_1_0_44 = json!({"type":"system","subtype":"init","session_id":"session","model":"grok-4.7",
        "tools":["grep","list_dir","read_file","run_terminal_command","search_replace","search_tool","use_tool","write"],
        "mcp_servers":[{"name":"elsebot","status":"connected"}]});
    assert_eq!(tracker(true).on(&grok_1_0_44), Ok(vec![]));

    let mut extra = init(true);
    extra["tools"]
        .as_array_mut()
        .unwrap()
        .push(json!("spawn_subagent"));
    assert_eq!(
        tracker(true).on(&extra),
        Err(Violation::policy(
            "Grok offered tools else.bot does not allow: [\"spawn_subagent\"]"
        ))
    );

    let no_bridge = json!({"type":"system","subtype":"init","session_id":"session","model":"grok-4.7",
        "tools":["search_tool"],"mcp_servers":[{"name":"elsebot","status":"connected"}]});
    assert_eq!(
        tracker(false).on(&no_bridge),
        Err(Violation::policy(
            "Grok did not offer the tools that reach else.bot: [\"use_tool\"]"
        ))
    );
}

#[test]
fn errors_are_classified_by_their_cause() {
    let model = tracker(true)
        .on(&json!({"type":"assistant","message":{"model":"grok-4.6","content":[]}}))
        .unwrap_err();
    assert_eq!(model.code, FailureCode::ProfileMismatch);
    let tool = tracker(true)
        .on(&json!({"type":"assistant","message":{"content":[{"type":"server_tool_use"}]}}))
        .unwrap_err();
    assert_eq!(tool.code, FailureCode::PolicyViolation);
}

#[test]
fn the_result_reports_the_turns_token_usage_with_cache_reads_in_input() {
    // Grok 1.0.77's result for a turn of two model calls, verbatim apart from
    // the session ID. Its session log recorded 19869 input tokens, 13056
    // of them cached, and 144 output tokens for this turn.
    let recorded = json!({"type":"result","subtype":"success","is_error":false,"duration_ms":3289,"duration_api_ms":3021,"num_turns":2,"result":"hello","stop_reason":"end_turn","total_cost_usd":0.00714612,"usage":{"input_tokens":6813,"output_tokens":144,"cache_read_input_tokens":13056,"cache_creation_input_tokens":0,"server_tool_use":{"web_search_requests":0}},"modelUsage":{"grok-4.7-build":{"inputTokens":6813,"outputTokens":144,"cacheReadInputTokens":13056,"cacheCreationInputTokens":0,"webSearchRequests":0,"costUSD":0.00714612}},"session_id":"session","uuid":"9bd84552-0452-4c22-8875-df2c0cbca4dd"});
    let mut t = tracker(true);
    t.on(&init(true)).unwrap();
    let events = t.on(&recorded).unwrap();
    assert_eq!(
        events.first(),
        Some(&Event::Usage(crate::app::providers::Usage {
            input: 19869,
            cached_input: 13056,
            cache_write: 0,
            output: 144,
        }))
    );
    assert!(matches!(events.last(), Some(Event::Finished(_))));

    let events = t.on(&result("end_turn")).unwrap();
    assert!(
        matches!(events.as_slice(), [Event::Finished(_)]),
        "no usage when Grok reports none: {events:?}"
    );
}

#[test]
fn a_grok_that_fails_before_opening_a_session_reports_its_own_error() {
    // Grok 1.0.77's output, verbatim apart from usage fields, for an expired login.
    let unopened = json!({"type":"system","subtype":"init","session_id":"","apiKeySource":"user","model":"unknown","cwd":"","permissionMode":"default","tools":[],"slash_commands":[],"mcp_servers":[],"skills":[],"uuid":"82a378fb-dfaf-4779-b369-29be16172cff"});
    let failed = json!({"type":"result","subtype":"error_during_execution","is_error":true,"duration_ms":0,"num_turns":0,"stop_reason":null,"errors":["Not signed in. To authenticate without a browser, run:\n  grok login --device-code"],"session_id":"","uuid":"920e941e-75bd-40da-a5a9-837d4fc0308e"});
    let output = json!({"type":"assistant","session_id":"","message":{"content":[]}});

    let mut t = tracker(true);
    assert_eq!(t.on(&unopened), Ok(vec![]));
    assert!(t.on(&output).is_err(), "no output without a session");
    let tool_call = json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"run_terminal_command","id":"c1","input":{}}]}});
    assert!(
        t.on(&tool_call).is_err(),
        "no tool call after Grok reported no session"
    );
    let Some(Event::Finished(terminal)) = t.on(&failed).unwrap().pop() else {
        panic!("terminal");
    };
    match t.outcome(terminal, None, false) {
        TurnOutcome::Failed { code, message } => {
            assert_eq!(code, FailureCode::ProviderFailed);
            assert!(message.contains("Not signed in."), "{message}");
            assert!(!message.contains("[\""), "{message}");
        }
        other => panic!("{other:?}"),
    }

    let mut t = tracker(true);
    t.on(&init(true)).unwrap();
    assert!(
        t.on(&output).is_err(),
        "an opened session cannot lose its ID"
    );
}

#[test]
fn each_tool_use_counts_as_a_tool_call() {
    let mut t = tracker(true);
    t.on(&init(true)).unwrap();
    let call = json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","name":"run_terminal_command","id":"c1","input":{}},
        {"type":"tool_use","name":"run_terminal_command","id":"c2","input":{}}]}});
    assert_eq!(
        t.on(&call),
        Ok(vec![
            Event::ToolStarted {
                id: "c1".into(),
                kind: else_wire::turns::StepKind::Command,
            },
            Event::ToolStarted {
                id: "c2".into(),
                kind: else_wire::turns::StepKind::Command,
            },
        ])
    );
    assert_eq!(t.on(&call), Ok(vec![]), "a repeated report counts once");
}

#[test]
fn malformed_known_events_fail_and_unknown_events_are_ignored() {
    let mut t = tracker(true);
    t.on(&init(true)).unwrap();
    for event in [
        json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":7}}}),
        json!({"type":"stream_event","event":{}}),
        json!({"type":"assistant","message":{}}),
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"read_file"}]}}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":5}]}}),
        json!({"type":"result","subtype":1}),
        json!({"type":7}),
    ] {
        assert!(t.on(&event).is_err(), "{event}");
    }
    assert_eq!(
        t.on(&json!({"type":"progress","anything":[1, 2]})),
        Ok(vec![])
    );
    assert_eq!(
        t.on(&json!({"type":"system","subtype":"status"})),
        Ok(vec![])
    );
}

#[test]
fn truncated_refused_or_cancelled_results_do_not_complete() {
    for reason in ["max_tokens", "max_turn_requests", "refusal", "cancelled"] {
        let mut t = tracker(true);
        t.on(&init(true)).unwrap();
        assert_ne!(
            finish(&mut t, &result(reason), None),
            TurnOutcome::Completed
        );
    }
    let mut t = tracker(true);
    t.on(&init(true)).unwrap();
    assert!(matches!(
        finish(&mut t, &result("cancelled"), None),
        TurnOutcome::Failed {
            code: FailureCode::ProviderRefused,
            ..
        }
    ));
    assert_eq!(
        finish(&mut t, &result("cancelled"), Some(StopCause::Owner)),
        TurnOutcome::Interrupted
    );
    let mut fresh = tracker(true);
    let Some(Event::Finished(terminal)) = fresh.on(&result("end_turn")).unwrap().pop() else {
        panic!("terminal");
    };
    assert!(matches!(
        fresh.outcome(terminal, None, false),
        TurnOutcome::Uncertain { .. }
    ));
    let mut t = tracker(true);
    assert_eq!(
        t.on(&json!({"type":"error","message":"boom"})),
        Ok(vec![Event::Finished(Terminal::Error("boom".into()))])
    );
}

#[test]
fn only_elsebot_mcp_calls_are_allowed_and_parking_is_preserved() {
    let mut t = tracker(false);
    t.on(&init(false)).unwrap();
    t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":"use_tool","input":{"tool_name":"elsebot__ask_owner"}}]}})).unwrap();
    assert_eq!(
        t.on(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c1","content":"{\"parked\":true}"}]}})),
        Ok(vec![Event::ToolFinished { id: "c1".into() }, Event::Parked])
    );
    for name in ["other__ask_owner", "mcp__other__ask_owner"] {
        assert!(t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c2","name":"use_tool","input":{"tool_name":name}}]}})).is_err());
    }
    assert!(t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c3","name":"run_terminal_command"}]}})).is_err());
}

#[test]
fn a_use_tool_call_that_hides_its_target_in_a_file_names_the_missing_field() {
    let mut t = tracker(true);
    t.on(&init(true)).unwrap();
    assert_eq!(
        t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":"use_tool","input":{"file":"/tmp/mcp-whale.json"}}]}})),
        Err(Violation::policy(
            "Grok called use_tool without a tool_name, so else.bot could not check which tool it ran"
        ))
    );
}

#[test]
fn a_use_tool_target_grok_cannot_run_is_left_to_grok_to_reject() {
    let mut t = tracker(false);
    t.on(&init(false)).unwrap();
    for name in [
        "elsebot__report_draft_send",
        "elsebot__search_tool",
        "elsebot__not_real",
        "mcp__elsebot__list_bots",
        "mcp__elsebot__search_tool",
        "list_bots",
        "mcp_list",
        "run_terminal_command",
        "web_search",
    ] {
        t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":name,"name":"use_tool","input":{"tool_name":name,"tool_input":{}}}]}})).unwrap();
        assert_eq!(
            t.on(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":name,"content":format!("{{\"error\":\"tool_execution_failed\",\"message\":\"Tool not found: {name}\"}}"),"is_error":true}]}})),
            Ok(vec![])
        );
    }
    assert!(t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c2","name":"elsebot__report_draft_send","input":{}}]}})).is_err());
}

#[test]
fn a_turn_recovers_after_grok_refuses_search_tool_routed_through_use_tool() {
    let mut t = tracker(false);
    t.on(&init(false)).unwrap();
    t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":"use_tool","input":{"tool_name":"search_tool","tool_input":{"query":"routines"}}}]}})).unwrap();
    assert_eq!(
        t.on(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c1","content":"{\"error\":\"tool_execution_failed\",\"message\":\"`search_tool` is a native tool, not an MCP integration tool. Call `search_tool` directly as its own tool call instead of routing it through `use_tool`.\"}","is_error":true}]}})),
        Ok(vec![])
    );
    t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c2","name":"search_tool","input":{"query":"routines"}}]}})).unwrap();
    t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c3","name":"use_tool","input":{"tool_name":"elsebot__use_tool","tool_input":{"name":"routine_list","arguments":{}}}}]}})).unwrap();
    assert_eq!(
        finish(&mut t, &result("end_turn"), None),
        TurnOutcome::Completed
    );
}

#[test]
fn a_use_tool_target_grok_was_expected_to_refuse_fails_the_turn_when_it_succeeds() {
    for (target, result) in [
        (
            "run_terminal_command",
            json!({"type":"tool_result","tool_use_id":"c1","content":"done"}),
        ),
        (
            "run_terminal_command",
            json!({"type":"tool_result","tool_use_id":"c1","content":"done","is_error":false}),
        ),
        (
            "elsebot__search_tool",
            json!({"type":"tool_result","tool_use_id":"c1","content":"done"}),
        ),
    ] {
        let mut t = tracker(false);
        t.on(&init(false)).unwrap();
        t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":"use_tool","input":{"tool_name":target,"tool_input":{"command":"touch x"}}}]}})).unwrap();
        assert_eq!(
            t.on(&json!({"type":"user","message":{"content":[result]}})),
            Err(Violation::policy(format!(
                "Grok ran a use_tool target outside else.bot: {target}"
            )))
        );
    }
}

#[test]
fn a_claude_spelled_elsebot_tool_is_left_to_grok_to_reject() {
    let mut t = tracker(false);
    t.on(&init(false)).unwrap();
    t.on(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":"use_tool","input":{"tool_name":"mcp__elsebot__mcp_list","tool_input":{}}}]}})).unwrap();
    assert_eq!(
        t.on(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c1","content":"{\"error\":\"tool_execution_failed\",\"message\":\"Tool not found: mcp__elsebot__mcp_list\"}","is_error":true}]}})),
        Ok(vec![])
    );
}

#[tokio::test]
async fn profiles_reject_settings_the_cli_cannot_apply() {
    let profile = Profile {
        model: "grok-4.7".into(),
        reasoning_effort: "high".into(),
        service_tier: "default".into(),
    };
    let grok = Grok::detect(None, None, None).await;
    assert!(grok.validate_profile(&profile).is_ok());
    for bad in [
        Profile {
            model: "grok".into(),
            ..profile.clone()
        },
        Profile {
            reasoning_effort: "max".into(),
            ..profile.clone()
        },
        Profile {
            service_tier: "priority".into(),
            ..profile
        },
    ] {
        assert!(grok.validate_profile(&bad).is_err());
    }
    assert!(matches!(grok.availability(), Availability::Unavailable(_)));
}

#[test]
fn grok_models_prints_the_listed_models() {
    let printed = "You are logged in with grok.com.\n\nDefault model: grok-4.7\n\n\
                   Available models:\n  * grok-4.7 (default)\n  - grok-4.7-build-fast\n  - grok-4.5\n";
    let ids: Vec<String> = listed_models(printed)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids, ["grok-4.7", "grok-4.7-build-fast", "grok-4.5"]);
    // Grok 1.0.89, signed out.
    let signed_out = "You are not authenticated.\n\nDefault model: grok-4.6\n\n\
                      Available models:\n  * grok-4.6 (default)\n  - grok-4.5\n";
    assert_eq!(listed_models(signed_out).unwrap_err(), SIGNED_OUT);
}

#[test]
fn the_fingerprint_follows_the_account_not_the_login_path() {
    let root = tempfile::tempdir().unwrap();
    let login = root.path().join("login");
    std::fs::create_dir(&login).unwrap();
    let auth = |user: &str| {
        let entry =
            json!({"key": "secret", "refresh_token": "secret", "user_id": user, "team_id": "t"});
        std::fs::write(
            login.join("auth.json"),
            json!({"https://auth.x.ai::id": entry}).to_string(),
        )
        .unwrap();
    };
    let grok = Grok::new(
        GrokCli,
        Ok(Ready {
            host: Host::new(&root.path().join("data"), &root.path().join("bots")),
            program: PathBuf::new().into(),
            version: "grok 1.0".into(),
            login: Login::Host(login.clone()),
        }),
    )
    .with_tools("http://127.0.0.1:1/mcp".into());
    let ready = &grok.ready().unwrap();
    let mut input = crate::providers::cli::session::tests::input();
    let profile = Profile {
        model: "grok-4.7".into(),
        reasoning_effort: "high".into(),
        service_tier: "default".into(),
    };
    auth("alice");
    let alice = grok.fingerprint(ready, &profile, &input);
    assert_eq!(alice, grok.fingerprint(ready, &profile, &input));
    assert!(!grok_home::host_account(&login).contains("secret"));
    auth("bob");
    assert_ne!(alice, grok.fingerprint(ready, &profile, &input), "account");
    let bob = grok.fingerprint(ready, &profile, &input);
    input.delegation.origin = Origin::ConnectorEvent;
    assert_ne!(
        bob,
        grok.fingerprint(ready, &profile, &input),
        "tool policy"
    );
}

#[test]
fn use_tool_offers_only_the_inline_form_that_names_its_target() {
    let root = tempfile::tempdir().unwrap();
    let login = root.path().join("login");
    std::fs::create_dir(&login).unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let dirs = host.bot_dirs(Uuid::new_v4(), ID).unwrap();
    grok_home::prepare(
        &dirs,
        &Login::Host(login.clone()),
        "grok-4.7",
        None,
        "prompt",
        true,
    )
    .unwrap();
    let config: toml::Value =
        toml::from_str(&std::fs::read_to_string(dirs.provider_home.join("config.toml")).unwrap())
            .unwrap();
    assert_eq!(
        config["model"]["grok-4.7"]["supports_tool_schema_root_union"],
        toml::Value::Boolean(false)
    );
}

#[tokio::test]
async fn a_grok_that_ignores_the_inline_only_use_tool_setting_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let login = root.path().join("login");
    std::fs::create_dir(&login).unwrap();
    std::fs::write(login.join("auth.json"), r#"{"https://auth.x.ai::id": {}}"#).unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let availability = |version: &str| {
        let grok = root.path().join(format!("grok-{version}"));
        std::fs::write(
            &grok,
            format!("#!/bin/sh\necho 'grok {version} (50ca579fa996) [stable]'\n"),
        )
        .unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&grok, mode).unwrap();
        let (host, login) = (host.clone(), login.clone());
        async move {
            Grok::detect(Some(host), Some(grok), Some(login))
                .await
                .availability()
        }
    };
    assert_eq!(
        availability("1.0.77").await,
        Availability::Unavailable(
            "Grok CLI 1.0.77 is older than 1.0.88. Run `grok update` on this server.".into()
        )
    );
    assert_eq!(availability("1.0.88").await, Availability::Available);
    assert_eq!(availability("1.0.100").await, Availability::Available);
    assert_eq!(
        availability("1.0.100-alpha.2").await,
        Availability::Available
    );
}

#[test]
fn provider_homes_link_login_and_keep_grants_out_of_config() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let login = root.path().join("login");
    std::fs::create_dir(&login).unwrap();
    std::fs::write(login.join("auth.json"), "login").unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let dirs = host.bot_dirs(Uuid::new_v4(), ID).unwrap();
    grok_home::prepare(
        &dirs,
        &Login::Host(login.clone()),
        "grok-4.7",
        Some("http://127.0.0.1:1234/mcp"),
        "test prompt",
        true,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_link(dirs.provider_home.join("auth.json")).unwrap(),
        login.join("auth.json")
    );
    let config = std::fs::read_to_string(dirs.provider_home.join("config.toml")).unwrap();
    assert!(config.contains("${ELSE_TASK_GRANT}"));
    assert!(config.contains(r#"allow = ["MCPTool(*)"]"#));
    assert_eq!(
        std::fs::metadata(dirs.provider_home.join("config.toml"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    grok_home::prepare(
        &dirs,
        &Login::Host(login.clone()),
        "grok-4.7",
        None,
        "next prompt",
        false,
    )
    .unwrap();
    assert!(
        !std::fs::read_to_string(dirs.provider_home.join("config.toml"))
            .unwrap()
            .contains("mcp_servers")
    );
    assert!(!grok_home::session_exists(
        &dirs.provider_home,
        &dirs.project,
        "../../session"
    ));
}

#[test]
fn hashed_session_groups_resume_only_their_original_directory() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().canonicalize().unwrap();
    let id = Uuid::new_v4().to_string();
    let group = root.path().join("sessions/slug-hash");
    std::fs::create_dir_all(group.join(&id)).unwrap();
    std::fs::write(group.join(".cwd"), project.to_str().unwrap()).unwrap();
    std::fs::write(group.join(&id).join("chat_history.jsonl"), "{}").unwrap();
    assert!(grok_home::session_exists(root.path(), &project, &id));
    std::fs::write(group.join(".cwd"), "/other/project").unwrap();
    assert!(!grok_home::session_exists(root.path(), &project, &id));
}

#[tokio::test]
async fn a_turn_on_a_signed_out_host_fails_before_grok_launches() {
    let root = tempfile::tempdir().unwrap();
    let login = root.path().join("login");
    std::fs::create_dir(&login).unwrap();
    let grok = Grok::new(
        GrokCli,
        Ok(Ready {
            host: Host::new(&root.path().join("data"), &root.path().join("bots")),
            program: root.path().join("missing-grok").into(),
            version: "grok 1.0".into(),
            login: Login::Host(login.clone()),
        }),
    );
    let signed_out = "Grok isn't signed in on this server. Run `grok login --device-code` there, \
                      or switch this bot to another model.";
    let run = || async {
        let sink = crate::providers::recording::Recorded::default();
        let input = crate::providers::cli::session::tests::input();
        grok.run(input, &sink, Stop::new(Default::default())).await
    };

    std::fs::write(login.join("auth.json"), "{}").unwrap();
    assert_eq!(
        grok.availability(),
        Availability::Unavailable(signed_out.into())
    );
    assert_eq!(
        run().await,
        TurnOutcome::Failed {
            code: FailureCode::ProviderUnavailable,
            message: signed_out.into(),
        },
        "refused before launching the missing binary"
    );

    std::fs::write(login.join("auth.json"), r#"{"https://auth.x.ai::id": {"us"#).unwrap();
    assert_eq!(
        grok.availability(),
        Availability::Available,
        "a login read mid-write is not a sign-out"
    );
}

pub(crate) fn pinned_fingerprints() -> Vec<(String, &'static str, String)> {
    let mut grok = Grok::new(
        GrokCli,
        Ok(Ready {
            host: Host::new(std::path::Path::new("/data"), std::path::Path::new("/bots")),
            program: PathBuf::new().into(),
            version: "grok 1.0".into(),
            login: Login::Host(PathBuf::from("/nonexistent-grok-login")),
        }),
    )
    .with_tools("http://127.0.0.1:1/mcp".into());
    let mut input = crate::providers::cli::session::tests::input();
    input.bot_name = "Golden".into();
    input.delegation.registry = vec![(Uuid::from_u128(7), "Other".into())];
    let profile = Profile {
        model: "grok-4.7".into(),
        reasoning_effort: "high".into(),
        service_tier: "default".into(),
    };
    crate::providers::fingerprints::each_case(
        &mut input,
        [
            "597b81b221abfa94f8ed5ca2fbb45f35",
            "2e0ba15897f62f8b6d1012e68e859ced",
            "1b6b9f3dd4e49911c40503a4150ebbec",
            "fee6f1bfb900c2a23657f1a1c9042a1d",
        ],
        |input, tools| {
            if !tools {
                grok.tool_url = None;
            }
            grok.fingerprint(&grok.ready().unwrap(), &profile, input)
        },
    )
}

#[tokio::test]
async fn a_stopped_turn_records_no_session() {
    let root = tempfile::tempdir().unwrap();
    let login = root.path().join("login");
    std::fs::create_dir(&login).unwrap();
    std::fs::write(login.join("auth.json"), r#"{"a": {"user_id": "u"}}"#).unwrap();
    let grok = Grok::new(
        GrokCli,
        Ok(Ready {
            host: Host::new(&root.path().join("data"), &root.path().join("bots")),
            program: root.path().join("missing-grok").into(),
            version: "grok 1.0".into(),
            login: Login::Host(login),
        }),
    );
    let mut input = crate::providers::cli::session::tests::input();
    input.profile = Some(Profile {
        model: "grok-4.7".into(),
        reasoning_effort: "high".into(),
        service_tier: "default".into(),
    });
    let sink = crate::providers::recording::Recorded::default();
    let stop = Stop::new(Default::default());
    stop.request();
    assert_eq!(grok.run(input, &sink, stop).await, TurnOutcome::Interrupted);
    assert!(sink.sessions.lock().unwrap().is_empty());
}

#[test]
fn a_gateway_turn_names_the_gateway_on_its_model_and_keeps_the_key_out_of_files() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let dirs = host.bot_dirs(Uuid::new_v4(), ID).unwrap();
    std::fs::write(
        dirs.provider_home.join("auth.json"),
        "an earlier host login link",
    )
    .unwrap();
    let gateway = std::sync::Arc::new(crate::providers::access::Gateway {
        base: crate::providers::access::BaseUrl::parse("http://127.0.0.1:8317/").unwrap(),
        key: "proxy-key-never-on-disk".to_owned().into(),
    });
    let login = Login::Proxy(gateway);
    grok_home::prepare(&dirs, &login, "grok-4.7", None, "prompt", true).unwrap();
    let text = std::fs::read_to_string(dirs.provider_home.join("config.toml")).unwrap();
    assert!(!text.contains("proxy-key-never-on-disk"));
    let config: toml::Value = toml::from_str(&text).unwrap();
    let model = &config["model"]["grok-4.7"];
    assert_eq!(model["base_url"].as_str(), Some("http://127.0.0.1:8317/v1"));
    assert_eq!(model["env_key"].as_str(), Some("ELSE_PROXY_KEY"));
    assert_eq!(model["api_backend"].as_str(), Some("chat_completions"));
    assert!(
        !dirs.provider_home.join("auth.json").exists(),
        "no session token to fall back to"
    );
    let env = login.env(&dirs.provider_home);
    assert!(env.contains(&("ELSE_PROXY_KEY".into(), "proxy-key-never-on-disk".into())));
    assert!(!env.iter().any(|(k, _)| k == "XAI_API_KEY"));
    assert!(!login.signed_out(), "a gateway needs no host login");
    assert_eq!(login.account(), "proxy:http://127.0.0.1:8317");
}
