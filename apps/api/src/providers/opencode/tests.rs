use super::*;
use crate::app::providers::{Availability, FailureCode, Profile, Provider, TurnOutcome, Usage};
use crate::providers::cli::attempt::{Event, Protocol, StopCause, Violation};
use crate::providers::cli::stream::Exit;
use opencode_home::HostTools;
use serde_json::{Value, json};
use uuid::Uuid;

const MCP_AND_SHELL: &str = include_str!("fixtures/mcp_and_shell.jsonl");
const HOST_SHELL_GATE: &str = include_str!("fixtures/host_shell_gate.jsonl");
const INTERRUPTED: &str = include_str!("fixtures/interrupted.jsonl");
const AUTH_REFUSED: &str = include_str!("fixtures/auth_refused.jsonl");
const SIGNED_OUT_RUN: &str = include_str!("fixtures/signed_out.jsonl");
const BAD_MODEL: &str = include_str!("fixtures/bad_model.jsonl");
const MODEL: &str = "opencode-go/glm-5.4";

fn lines(recorded: &str) -> Vec<Value> {
    recorded
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The session a recorded stream ran in.
fn session_of(recorded: &str) -> String {
    lines(recorded)
        .iter()
        .find_map(|e| e["sessionID"].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("ses_elsebot_none")
        .to_owned()
}

fn tracker(recorded: &str, tools: ToolSet, account: Account) -> Tracker {
    Tracker::new(MODEL, &session_of(recorded), tools, account)
}

fn key() -> Account {
    Account::Key(std::sync::Arc::new("key".to_owned().into()))
}

fn exit(code: i32) -> Message {
    Message::Exit(Exit {
        code: Some(code),
        signal: None,
        stderr: String::new(),
    })
}

/// Feed a recorded stream and then the CLI's `exit` to a tracker: every
/// event it read, then the outcome, or the first violation.
fn replay(
    t: &mut Tracker,
    recorded: &str,
    exit: Message,
    stopping: Option<StopCause>,
) -> Result<(Vec<Event<Exit>>, TurnOutcome), Violation> {
    let mut seen = Vec::new();
    let mut accepted = false;
    let messages = lines(recorded).into_iter().map(Message::Event);
    for message in messages.chain([exit]) {
        for read in t.on(&message)? {
            accepted |= matches!(read, Event::Accepted { .. });
            if let Event::Finished(terminal) = read {
                return Ok((seen, t.outcome(terminal, stopping, accepted)));
            }
            seen.push(read);
        }
    }
    unreachable!("the exit is always last");
}

fn text(events: &[Event<Exit>]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_turn_with_both_tool_sets_streams_each_step_and_completes_on_a_clean_exit() {
    let mut t = tracker(MCP_AND_SHELL, ToolSet::HostAndElsebot, key());
    let (events, outcome) = replay(&mut t, MCP_AND_SHELL, exit(0), None).unwrap();
    assert_eq!(outcome, TurnOutcome::Completed);
    assert_eq!(
        events[0],
        Event::Accepted {
            model: MODEL.into(),
            native_turn: "ses_d8cf92e70ffeQCYWQBM1D5B1Sk".into(),
        }
    );
    assert_eq!(text(&events), "calling mcp now shell done ");
    assert_eq!(
        events.iter().filter(|e| **e == Event::EndMessage).count(),
        3,
        "each step that wrote text ends its message"
    );
    assert!(!events.contains(&Event::Parked));
    assert_eq!(
        events.iter().filter(|e| **e == Event::ToolCalled).count(),
        2,
        "the MCP call and the shell call"
    );
    assert!(t.resumable(&TurnOutcome::Completed));
    assert!(t.resumable(&TurnOutcome::Interrupted));
    assert!(!t.resumable(&TurnOutcome::failed(FailureCode::ProviderFailed, "x")));
}

#[test]
fn each_step_adds_its_tokens_with_cache_in_input_and_reasoning_in_output() {
    let session = "ses_elsebot_tokens";
    let mut t = Tracker::new(MODEL, session, ToolSet::Elsebot, key());
    let finish = json!({"type": "step_finish", "sessionID": session, "part": {"type": "step-finish",
        "reason": "stop", "tokens": {"input": 4663, "output": 4, "reasoning": 11, "cache": {"read": 900, "write": 40}}}});
    let events = t.on(&Message::Event(finish)).unwrap();
    assert_eq!(
        events[1],
        Event::Usage(Usage {
            input: 5603,
            cached_input: 900,
            cache_write: 40,
            output: 15,
        })
    );
}

#[test]
fn the_host_shell_runs_only_in_a_turn_with_the_host_tools() {
    let mut host = tracker(HOST_SHELL_GATE, ToolSet::HostAndElsebot, key());
    let (events, outcome) = replay(&mut host, HOST_SHELL_GATE, exit(0), None).unwrap();
    assert_eq!(outcome, TurnOutcome::Completed);
    assert_eq!(text(&events), "running second done ");

    let mut elsebot_only = tracker(HOST_SHELL_GATE, ToolSet::Elsebot, key());
    assert_eq!(
        replay(&mut elsebot_only, HOST_SHELL_GATE, exit(0), None).unwrap_err(),
        Violation::policy("OpenCode called a tool else.bot does not allow: shell")
    );
}

#[test]
fn events_outside_the_turns_policy_end_the_attempt() {
    let session = "ses_elsebot_policy";
    let tool = |name: &str| {
        Message::Event(
            json!({"type": "tool_use", "sessionID": session, "part": {"type": "tool",
            "tool": name, "state": {"status": "completed", "input": {}, "output": ""}}}),
        )
    };
    let mut t = Tracker::new(MODEL, session, ToolSet::HostAndElsebot, key());
    for allowed in ["patch", "opencode_worktree_remove"] {
        assert_eq!(
            t.on(&tool(allowed)).map(|_| ()),
            Ok(()),
            "{allowed} rides on edit"
        );
    }
    let missing = Message::Event(json!({"type": "tool_use", "sessionID": session, "part": {
        "type": "tool", "tool": "todowrite", "state": {"status": "error", "input": {},
        "error": "No tool named \"todowrite\" is currently available"}}}));
    assert_eq!(
        t.on(&missing),
        Ok(vec![]),
        "a call that never ran lets the model recover"
    );
    for (message, violation) in [
        (
            tool("websearch"),
            "OpenCode called a tool else.bot does not allow: websearch",
        ),
        (
            tool("elsebot_not_a_tool"),
            "OpenCode called an unknown else.bot tool: not_a_tool",
        ),
        (
            Message::Event(
                json!({"type": "text", "sessionID": "ses_other", "part": {"text": "hi"}}),
            ),
            "OpenCode reported a session other than the bot's",
        ),
        (
            Message::Event(json!({"type": "error", "sessionID": "ses_other", "error": {}})),
            "OpenCode failed another session",
        ),
    ] {
        assert_eq!(t.on(&message), Err(Violation::policy(violation)));
    }
    let mut fresh = Tracker::new(MODEL, session, ToolSet::Elsebot, key());
    let progress = Message::Event(json!({"type": "background_wait", "sessionID": session}));
    assert_eq!(
        fresh.on(&progress).map(|events| events.len()),
        Ok(1),
        "an unknown event is a progress note; the first one opens the turn"
    );
}

#[test]
fn a_parked_else_bot_result_parks_the_turn() {
    let session = "ses_elsebot_park";
    let mut t = Tracker::new(MODEL, session, ToolSet::Elsebot, key());
    let call = |status: &str, output: &str| {
        Message::Event(
            json!({"type": "tool_use", "sessionID": session, "part": {"type": "tool",
            "tool": "elsebot_delegate", "state": {"status": status, "input": {}, "output": output}}}),
        )
    };
    let parked = t
        .on(&call("completed", r#"{"status":"pending","parked":true}"#))
        .unwrap();
    assert!(parked.contains(&Event::Parked));
    assert!(
        !t.on(&call("error", r#"{"parked":true}"#))
            .unwrap()
            .contains(&Event::Parked)
    );
}

#[test]
fn a_stop_the_cli_confirmed_by_exiting_is_an_interruption() {
    let interrupted = |stopping, exit| {
        let mut t = tracker(INTERRUPTED, ToolSet::HostAndElsebot, key());
        replay(&mut t, INTERRUPTED, exit, stopping).unwrap().1
    };
    assert_eq!(
        interrupted(Some(StopCause::Owner), exit(130)),
        TurnOutcome::Interrupted
    );
    let signaled = Message::Exit(Exit {
        code: None,
        signal: Some(2),
        stderr: String::new(),
    });
    assert_eq!(
        interrupted(Some(StopCause::Parked), signaled),
        TurnOutcome::Interrupted
    );
    assert_eq!(
        interrupted(None, exit(130)),
        TurnOutcome::failed(
            FailureCode::ProviderFailed,
            "OpenCode exited with code 130 mid-turn. "
        ),
        "an interruption nobody asked for fails"
    );
}

#[test]
fn errors_fail_the_turn_with_what_the_owner_can_do() {
    let outcome = |recorded: &str, account: Account| {
        let mut t = tracker(recorded, ToolSet::Elsebot, account);
        replay(&mut t, recorded, exit(1), None).unwrap().1
    };
    assert_eq!(
        outcome(SIGNED_OUT_RUN, Account::None),
        TurnOutcome::failed(
            FailureCode::ProviderUnavailable,
            "OpenCode isn't signed in on this server, so only its free models run. Run `opencode \
             auth login` there, set OPENCODE_API_KEY for else.bot, or switch this bot to a free \
             model."
        )
    );
    let expired = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let TurnOutcome::Failed { code, message } = outcome(AUTH_REFUSED, Account::Expired(expired))
    else {
        panic!("an expired sign-in fails");
    };
    assert_eq!(code, FailureCode::ProviderUnavailable);
    assert!(
        message.contains("ends at 2027-01-15 08:00 UTC"),
        "{message}"
    );
    assert_eq!(
        outcome(SIGNED_OUT_RUN, key()),
        TurnOutcome::failed(
            FailureCode::InvalidProfile,
            "OpenCode cannot run opencode-go/glm-5.4: Model unavailable: opencode/claude-opus-4-7 \
             Pick a model from `opencode models`."
        )
    );
    assert_eq!(
        outcome(BAD_MODEL, key()),
        TurnOutcome::failed(
            FailureCode::InvalidProfile,
            "OpenCode cannot run opencode-go/glm-5.4: Invalid model reference: bad Pick a model \
             from `opencode models`."
        )
    );
    assert_eq!(
        outcome(AUTH_REFUSED, key()),
        TurnOutcome::failed(
            FailureCode::ProviderUnavailable,
            "OpenCode failed (provider.auth): fake 401"
        )
    );
    let error = |kind: &str, message: &str| {
        format!(
            r#"{{"type":"error","sessionID":"ses_elsebot_none","error":{{"type":"{kind}","message":"{message}"}}}}"#
        )
    };
    let TurnOutcome::Failed { code, .. } = outcome(
        &error("provider.free-limit", "Free usage limit reached."),
        Account::None,
    ) else {
        panic!("a usage limit fails");
    };
    assert_eq!(code, FailureCode::ProviderRefused);
    assert_eq!(
        outcome(
            &error(
                "provider.no-route",
                "Variant unavailable for opencode-go/glm-5.4: max"
            ),
            key()
        ),
        TurnOutcome::failed(
            FailureCode::InvalidProfile,
            "OpenCode has no such reasoning effort for opencode-go/glm-5.4: Variant unavailable \
             for opencode-go/glm-5.4: max"
        )
    );
}

#[test]
fn a_crash_fails_the_turn_with_its_stderr() {
    let mut t = tracker(INTERRUPTED, ToolSet::HostAndElsebot, key());
    let crash = Message::Exit(Exit {
        code: Some(3),
        signal: None,
        stderr: "INFO starting server\npanic: database is locked\n".into(),
    });
    assert_eq!(
        replay(&mut t, INTERRUPTED, crash, None).unwrap().1,
        TurnOutcome::failed(
            FailureCode::ProviderFailed,
            "OpenCode exited with code 3 mid-turn. panic: database is locked"
        )
    );
    let mut hung = tracker(INTERRUPTED, ToolSet::HostAndElsebot, key());
    let unknown = Message::Exit(Exit {
        code: None,
        signal: None,
        stderr: String::new(),
    });
    assert_eq!(
        replay(&mut hung, INTERRUPTED, unknown, None).unwrap().1,
        TurnOutcome::Uncertain {
            message: "OpenCode closed its output mid-turn but did not exit.".into()
        },
        "an exit never seen is not a failure"
    );
    let mut silent = Tracker::new(MODEL, "ses_elsebot_x", ToolSet::Elsebot, key());
    assert_eq!(
        replay(&mut silent, "", exit(0), None).unwrap().1,
        TurnOutcome::failed(
            FailureCode::ProviderFailed,
            "OpenCode exited without running the turn. "
        )
    );
}

#[test]
fn only_the_hosts_opencode_account_is_lent_and_only_while_it_outlives_a_turn() {
    let now = chrono::DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
    let export = |credentials: Value| {
        opencode_home::exported_account(&serde_json::to_vec(&credentials).unwrap(), now)
    };
    let oauth = |expires: i64| {
        json!({"id": "c1", "integrationID": "opencode", "active": true, "value": {"type": "oauth",
            "refresh": "refresh-never-lent", "access": "access-1", "expires": expires}})
    };
    let Account::Key(lent) = export(json!([oauth(1_797_000_000_000 + 86_400_000)])) else {
        panic!("a valid sign-in is lent");
    };
    assert_eq!(lent.as_str(), "access-1");
    assert_eq!(
        export(json!([oauth(1_797_000_000_000 + 60_000)])),
        Account::Expired(chrono::DateTime::from_timestamp_millis(1_797_000_060_000).unwrap()),
        "a token that would expire mid-turn is not lent"
    );
    let Account::Key(api) = export(json!([
        {"integrationID": "anthropic", "active": true, "value": {"type": "api", "key": "sk-ant"}},
        {"integrationID": "opencode", "active": true, "value": {"type": "api", "key": "zen-key"}},
    ])) else {
        panic!("an OpenCode API key is lent");
    };
    assert_eq!(api.as_str(), "zen-key");
    assert_eq!(
        export(
            json!([{"integrationID": "anthropic", "active": true, "value": {"type": "api", "key": "sk-ant"}}])
        ),
        Account::None
    );
    assert_eq!(
        opencode_home::exported_account(b"Error: no server", now),
        Account::Unreadable("`opencode auth export` printed no credential list".into()),
        "an unreadable export is not a sign-out"
    );
}

#[test]
fn versions_before_the_verified_cli_are_unsupported() {
    assert!(opencode_home::supported("opencode v2.5.1"));
    assert!(opencode_home::supported("v2.6.0-beta.1"));
    assert!(opencode_home::supported("3.0.0"));
    assert!(!opencode_home::supported("opencode v2.5.0"));
    assert!(!opencode_home::supported("1.14.2"));
    assert!(!opencode_home::supported("garbage"));
    assert_eq!(opencode_home::release("opencode v2.5.1\n"), "2.5.1");
}

fn fake(dir: &Path, name: &str, script: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}")).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    path
}

#[tokio::test]
async fn readiness_names_the_step_that_makes_the_cli_usable() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let availability = |program: Option<PathBuf>| {
        let host = host.clone();
        async move {
            OpenCode::detect(Some(host), program, Login::Host)
                .await
                .availability()
        }
    };
    let old = fake(root.path(), "old", "echo 'opencode v2.4.0'\n");
    assert_eq!(
        availability(Some(old)).await,
        Availability::Unavailable(
            "OpenCode 2.4.0 is older than 2.5.1. Run `opencode upgrade` on this server.".into()
        )
    );
    let Availability::Unavailable(missing) = availability(None).await else {
        panic!("no CLI is unavailable");
    };
    assert!(missing.contains("ELSE_OPENCODE_BIN"), "{missing}");
    let listing = "[ \"$1\" = --version ] && { echo 'opencode v2.5.1'; exit 0; }\n\
                   [ \"$1\" = auth ] && { echo '[]'; exit 0; }\n";
    let listed = fake(
        root.path(),
        "listed",
        &format!("{listing}printf 'opencode/big-pickle\\nopencode-go/glm-5.4\\n'\n"),
    );
    assert_eq!(availability(Some(listed)).await, Availability::Available);
    let empty = fake(
        root.path(),
        "empty",
        &format!("{listing}echo 'Fetching...'\n"),
    );
    assert_eq!(
        availability(Some(empty)).await,
        Availability::Unavailable("`opencode models` listed no model.".into())
    );
}

#[tokio::test]
async fn listing_runs_with_the_hosts_account_and_never_quotes_its_key() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let opencode = fake(
        root.path(),
        "opencode",
        "[ \"$1\" = --version ] && { echo 'opencode v2.5.1'; exit 0; }\n\
         [ \"$1\" = auth ] && { echo '[{\"integrationID\":\"opencode\",\"active\":true,\"value\":{\"type\":\"api\",\"key\":\"zen-secret\"}}]'; exit 0; }\n\
         [ -n \"$OPENCODE_API_KEY\" ] || { echo 'opencode/big-pickle'; exit 0; }\n\
         echo \"Error: $OPENCODE_API_KEY refused\" >&2; exit 1\n",
    );
    let provider = OpenCode::detect(Some(host), Some(opencode), Login::Host).await;
    let Availability::Unavailable(why) = provider.availability() else {
        panic!("a refused listing is unavailable");
    };
    assert!(why.contains("[hidden] refused"), "{why}");
    assert!(!why.contains("zen-secret"), "{why}");
}

#[tokio::test]
async fn a_sign_in_too_close_to_its_end_keeps_the_last_catalog_and_names_the_step() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let opencode = fake(
        root.path(),
        "opencode",
        "[ \"$1\" = --version ] && { echo 'opencode v2.5.1'; exit 0; }\n\
         [ \"$1\" = auth ] && { echo '[{\"integrationID\":\"opencode\",\"active\":true,\"value\":{\"type\":\"oauth\",\"access\":\"a\",\"expires\":1000}}]'; exit 0; }\n\
         echo 'opencode/big-pickle'\n",
    );
    let provider = OpenCode::detect(Some(host), Some(opencode), Login::Host).await;
    assert_eq!(
        provider.availability(),
        Availability::Available,
        "free models still run"
    );
    assert_eq!(
        provider.list_models().await,
        Err(
            "OpenCode's sign-in on this server ends at 1970-01-01 00:00 UTC, too soon to lend to \
             a bot. Use OpenCode there once so it renews the sign-in, or set OPENCODE_API_KEY \
             for else.bot."
                .into()
        )
    );
}

#[tokio::test]
async fn an_unreadable_sign_in_keeps_the_last_catalog_and_says_why() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let opencode = fake(
        root.path(),
        "opencode",
        "[ \"$1\" = --version ] && { echo 'opencode v2.5.1'; exit 0; }\n\
         [ \"$1\" = auth ] && { echo 'database is locked' >&2; exit 1; }\n\
         echo 'opencode/big-pickle'\n",
    );
    let provider = OpenCode::detect(Some(host), Some(opencode), Login::Host).await;
    assert_eq!(provider.availability(), Availability::Available);
    let Err(why) = provider.list_models().await else {
        panic!("an unreadable sign-in keeps the last catalog");
    };
    assert!(
        why.starts_with("else.bot could not read OpenCode's sign-in on this server (`opencode auth export` failed"),
        "{why}"
    );
    assert!(!why.contains("isn't signed in"), "{why}");
}

#[test]
fn opencode_models_lists_each_routed_model_once() {
    let listed = opencode_home::listed_models(
        "opencode-go/glm-5.4\nopencode/big-pickle\n\nWARN something\nopencode/big-pickle\n",
    );
    let ids: Vec<&str> = listed.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["opencode-go/glm-5.4", "opencode/big-pickle"]);
}

#[tokio::test]
async fn profiles_take_a_routed_model_and_a_known_effort() {
    let opencode = OpenCode::detect(None, None, Login::Host).await;
    let profile = |model: &str, effort: &str| Profile {
        model: model.into(),
        reasoning_effort: effort.into(),
        service_tier: "default".into(),
    };
    assert!(
        opencode
            .validate_profile(&profile("opencode-go/glm-5.4", "high"))
            .is_ok()
    );
    for (model, effort) in [
        ("glm-5.4", "high"),
        ("opencode-go/", "high"),
        ("opencode-go/glm-5.4", "ultra"),
    ] {
        assert!(
            opencode.validate_profile(&profile(model, effort)).is_err(),
            "{model} {effort}"
        );
    }
    assert_eq!(
        opencode_home::model_ref("opencode-go/glm-5.4", "default"),
        "opencode-go/glm-5.4"
    );
}

fn config(home: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(home.join(".config/opencode/opencode.json")).unwrap())
        .unwrap()
}

fn rules(config: &Value) -> Vec<(String, String)> {
    config["agents"]["elsebot"]["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["action"].as_str().unwrap().to_owned(),
                r["effect"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn a_bot_home_allows_only_the_turns_tools_and_gates_the_shell() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let tools = "http://127.0.0.1:7878/tools/v1/mcp";
    let hook = "http://127.0.0.1:7878/hooks/v1/opencode/pre-tool-use?project=/srv/p";
    let launch = |tools, host| opencode_home::Launch {
        instructions: "Be helpful.",
        tools,
        host,
    };
    opencode_home::prepare(home, &launch(Some(tools), HostTools::Gated(hook))).unwrap();
    let gated = config(home);
    let owned = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(a, e)| ((*a).to_owned(), (*e).to_owned()))
            .collect()
    };
    assert_eq!(
        rules(&gated),
        owned(&[
            ("*", "deny"),
            ("read", "allow"),
            ("edit", "allow"),
            ("glob", "allow"),
            ("grep", "allow"),
            ("external_directory", "allow"),
            ("shell", "ask"),
            ("elsebot_*", "allow"),
        ])
    );
    let server = &gated["mcp"]["servers"]["elsebot"];
    assert_eq!(server["url"], tools);
    assert_eq!(
        server["headers"]["Authorization"],
        "Bearer {env:ELSE_TASK_GRANT}"
    );
    assert_eq!(server["codemode"], false);
    let plugin = home.join(opencode_home::GATE_PLUGIN);
    assert_eq!(gated["plugins"], json!([plugin]));
    let script = std::fs::read_to_string(plugin.join("server.js")).unwrap();
    assert!(
        script.contains(&format!("const url = \"{hook}\";")),
        "{script}"
    );
    assert_eq!(
        gated["agents"]["elsebot"]["system"],
        format!("{{file:{}}}", home.join("system.md").display())
    );
    assert_eq!(
        std::fs::read_to_string(home.join("system.md")).unwrap(),
        "Be helpful."
    );

    opencode_home::prepare(home, &launch(Some(tools), HostTools::None)).unwrap();
    let event = config(home);
    assert_eq!(
        rules(&event),
        owned(&[("*", "deny"), ("elsebot_*", "allow")])
    );
    assert_eq!(event["plugins"], json!([]));
    assert!(!plugin.exists(), "a turn without the shell has no gate");

    opencode_home::prepare(home, &launch(None, HostTools::Ungated)).unwrap();
    let ungated = config(home);
    assert!(ungated["mcp"].is_null());
    assert!(
        rules(&ungated).contains(&("shell".into(), "allow".into())),
        "without else.bot's tools there is no grant to check, as on Codex"
    );
}

#[test]
fn the_launch_environment_keeps_the_owners_opencode_out() {
    let home = Path::new("/data/bots/b/opencode-home");
    let env = opencode_home::env(home, &key());
    let get = |k: &str| {
        env.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(get("HOME"), Some("/data/bots/b/opencode-home"));
    assert_eq!(
        get("XDG_DATA_HOME"),
        Some("/data/bots/b/opencode-home/.local/share")
    );
    assert_eq!(get("OPENCODE_DISABLE_PROJECT_CONFIG"), Some("1"));
    assert_eq!(get("OPENCODE_API_KEY"), Some("key"));
    assert_eq!(
        opencode_home::env(home, &Account::None)
            .iter()
            .find(|(k, _)| k == "OPENCODE_API_KEY"),
        None
    );
}

#[test]
fn sessions_resume_only_one_opencode_opened_in_a_store_the_bot_still_holds() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let native = Uuid::from_u128(0xabc).to_string();
    assert_eq!(
        opencode_home::session_id(&native).as_deref(),
        Some("ses_elsebot_00000000000000000000000000000abc")
    );
    assert!(!opencode_home::session_exists(home, &native));
    crate::providers::cli::recorded::record(home, &native, "").unwrap();
    assert!(
        !opencode_home::session_exists(home, &native),
        "the bot's OpenCode store is gone"
    );
    let db = home.join(".local/share/opencode");
    std::fs::create_dir_all(&db).unwrap();
    std::fs::write(db.join("opencode.db"), "").unwrap();
    assert!(opencode_home::session_exists(home, &native));
    assert!(!opencode_home::session_exists(home, "../../escape"));
}

pub(crate) fn pinned_fingerprints() -> Vec<(String, &'static str, String)> {
    let mut opencode = OpenCode::new(
        OpenCodeCli,
        Ok(Ready {
            host: Host::new(Path::new("/data"), Path::new("/bots")),
            program: PathBuf::new().into(),
            version: "opencode v2.5.1".into(),
            login: Login::Host,
        }),
    )
    .with_tools("http://127.0.0.1:1/mcp".into());
    let mut input = crate::providers::cli::session::tests::input();
    input.bot_name = "Golden".into();
    input.delegation.registry = vec![(Uuid::from_u128(7), "Other".into())];
    let profile = Profile {
        model: MODEL.into(),
        reasoning_effort: "high".into(),
        service_tier: "default".into(),
    };
    crate::providers::fingerprints::each_case(
        &mut input,
        [
            "b5779748007f08a02385408be2652f74",
            "1c765f913795dd4b9d7d639a0caad462",
            "3d5c462995b760de7e5dd0a051c3e28a",
            "50deefdb14228b750b825dd89cf78bee",
        ],
        |input, tools| {
            if !tools {
                opencode.tool_url = None;
            }
            opencode.fingerprint(&opencode.ready().unwrap(), &profile, input)
        },
    )
}

#[tokio::test]
async fn a_launch_runs_the_agent_in_the_bots_session_with_the_profile() {
    use crate::app::messages::Attachment;
    use crate::app::providers::InputFile;
    use crate::providers::cli::session::{Opened, PreparedTurn};
    let root = tempfile::tempdir().unwrap();
    let host = Host::new(&root.path().join("data"), &root.path().join("bots"));
    let dirs = host.bot_dirs(Uuid::new_v4(), ID).unwrap();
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
        model: MODEL.into(),
        reasoning_effort: "high".into(),
        service_tier: "default".into(),
    };
    let ready = Ready {
        host: host.clone(),
        program: PathBuf::new().into(),
        version: "opencode v2.5.1".into(),
        login: Login::ApiKey(std::sync::Arc::new("zen-key".to_owned().into())),
    };
    let workspace = OpenCodeCli.workspace(&dirs, ToolSet::Host).unwrap();
    let native = Uuid::from_u128(0xdef).to_string();
    let turn = PreparedTurn::new(&input, "fp".into(), Opened::Fresh(native));
    let launch = OpenCodeCli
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
    let args: Vec<&str> = launch.args.iter().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(
        args,
        [
            "run",
            "--standalone",
            "--format",
            "json",
            "--agent",
            "elsebot",
            "-m",
            "opencode-go/glm-5.4#high",
            "--session",
            "ses_elsebot_00000000000000000000000000000def",
            "--title",
            "else.bot",
            "--archived",
        ]
    );
    assert!(
        launch
            .env
            .contains(&("OPENCODE_API_KEY".into(), "zen-key".into()))
    );
    assert!(matches!(launch.delivery, Delivery::Stdin(ref packet) if *packet == turn.packet));
    let staged = workspace.join(crate::providers::attachments::relative_path(&attachment));
    assert_eq!(std::fs::read(&staged).unwrap(), b"pdf");
    assert!(!workspace.starts_with(&dirs.project));
}
