use crate::common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::TestApp;
use common::recorder::{Harness, harness};
use else_api::providers::{host::Host, opencode::OpenCode, opencode_home::Login};
use serde_json::{Value, json};
use uuid::Uuid;

/// `opencode` 2.5.1 as else.bot drives it, in the shape of its recorded
/// `run --format json` streams: one turn calls an else.bot tool and ends
/// with exit 0, a `[slow]` one runs until SIGINT, which it answers by
/// exiting 130 with no further event.
const FAKE_OPENCODE: &str = r#"#!/usr/bin/env python3
import json, os, signal, sys, time
here = os.path.dirname(os.path.realpath(__file__))
a = sys.argv[1:]
if a[:1] == ["--version"]:
    print("opencode v2.5.1")
    sys.exit()
if a[:2] == ["auth", "export"]:
    print(json.dumps([{"integrationID": "opencode", "active": True,
                       "value": {"type": "oauth", "refresh": "refresh-never-lent", "access": "access-lent",
                                 "expires": int(time.time() * 1000) + 86400000}}]))
    sys.exit()
if a[:1] == ["models"]:
    print("opencode-go/glm-5.4\nopencode/big-pickle")
    sys.exit()
arg = lambda flag: a[a.index(flag) + 1]
session = arg("--session")
prompt = sys.stdin.read()
store = os.path.join(os.environ["XDG_DATA_HOME"], "opencode")
os.makedirs(store, exist_ok=True)
open(os.path.join(store, "opencode.db"), "a").close()
config = json.load(open(os.path.join(os.environ["XDG_CONFIG_HOME"], "opencode", "opencode.json")))
with open(os.path.join(here, "launches.jsonl"), "a") as f:
    f.write(json.dumps({"session": session, "args": a, "prompt": prompt,
                        "key": os.environ.get("OPENCODE_API_KEY"), "home": os.environ["HOME"],
                        "rules": config["agents"]["elsebot"]["permissions"]}) + "\n")
out = lambda kind, **e: print(json.dumps({"type": kind, "timestamp": 0, "sessionID": session, **e}), flush=True)
step = lambda: out("step_start", part={"type": "step-start"})
finish = lambda reason: out("step_finish", part={"type": "step-finish", "reason": reason,
    "tokens": {"input": 100, "output": 10, "reasoning": 5, "cache": {"read": 50, "write": 0}}})
step()
if "[slow]" in prompt:
    signal.signal(signal.SIGINT, lambda *_: sys.exit(130))
    out("text", part={"type": "text", "text": "Working on it."})
    open(os.path.join(here, "slow"), "w").close()
    while True:
        time.sleep(1)
out("text", part={"type": "text", "text": "Listing your servers."})
out("tool_use", part={"type": "tool", "id": "call_0", "tool": "elsebot_mcp_list",
    "state": {"status": "completed", "input": {}, "output": "[]"}})
finish("tool-calls")
step()
out("text", part={"type": "text", "text": "You have no MCP servers."})
finish("stop")
"#;

struct Fixture {
    _dir: tempfile::TempDir,
    fake: PathBuf,
    host: Host,
    h: Harness,
}

async fn fixture() -> Fixture {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let fake = root.join("fake");
    std::fs::create_dir(&fake).unwrap();
    let program = fake.join("opencode");
    std::fs::write(&program, FAKE_OPENCODE).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let host = Host::new(&root.join("data"), &root.join("projects"));
    let opencode = OpenCode::detect(Some(host.clone()), Some(program), Login::Host)
        .await
        .with_tools("http://127.0.0.1:9/tools/v1/mcp".into());
    let h = harness(
        TestApp::builder()
            .max_active(2)
            .providers(vec![Arc::new(opencode)]),
    )
    .await;
    let saved = h
        .app
        .owner(
            "PATCH",
            "/v1/settings/providers/opencode",
            Some(json!({ "model": "opencode-go/glm-5.4", "reasoning_effort": "high", "service_tier": "default" })),
        )
        .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    Fixture {
        _dir: dir,
        fake,
        host,
        h,
    }
}

async fn send(app: &TestApp, bot: &str, text: &str) -> Uuid {
    let sent = app.send(bot, Uuid::new_v4(), text, Some("opencode")).await;
    assert!(sent.status.is_success(), "{}", sent.body);
    sent.body["turn"]["id"].as_str().unwrap().parse().unwrap()
}

fn launches(fake: &Path) -> Vec<Value> {
    std::fs::read_to_string(fake.join("launches.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

async fn replies(app: &TestApp) -> String {
    sqlx::query_scalar(
        "SELECT coalesce(group_concat(text, '|'), '') FROM items WHERE kind = 'assistant'",
    )
    .fetch_one(&app.db.pool)
    .await
    .unwrap()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_with_a_tool_call_completes_and_the_next_turn_resumes_its_session() {
    let fx = fixture().await;
    let bot = fx.h.app.main_bot().await;
    let first = send(&fx.h.app, &bot, "Which MCP servers do I have?").await;
    let status =
        fx.h.app
            .wait_turn(first, &["completed", "failed", "uncertain"])
            .await;
    assert_eq!(status, "completed");
    let reply = replies(&fx.h.app).await;
    assert!(reply.contains("Listing your servers."), "{reply}");
    assert!(reply.contains("You have no MCP servers."), "{reply}");

    let second = send(&fx.h.app, &bot, "Thanks").await;
    assert_eq!(
        fx.h.app
            .wait_turn(second, &["completed", "failed", "uncertain"])
            .await,
        "completed"
    );
    let launches = launches(&fx.fake);
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert!(
        launches[0]["session"]
            .as_str()
            .unwrap()
            .starts_with("ses_elsebot_"),
        "{launches:?}"
    );
    assert_eq!(
        launches[1]["session"], launches[0]["session"],
        "the session resumes"
    );
    let args: Vec<&str> = launches[0]["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert!(
        args.windows(2)
            .any(|w| w == ["-m", "opencode-go/glm-5.4#high"]),
        "{args:?}"
    );
    assert!(
        args.windows(2).any(|w| w == ["--agent", "elsebot"]),
        "{args:?}"
    );
    assert!(
        launches[0]["prompt"]
            .as_str()
            .unwrap()
            .contains("Which MCP servers")
    );
    assert_eq!(
        launches[0]["key"], "access-lent",
        "only the access token is lent"
    );
    assert!(
        !std::fs::read_to_string(fx.fake.join("launches.jsonl"))
            .unwrap()
            .contains("refresh-never-lent")
    );
    assert!(
        launches[0]["home"]
            .as_str()
            .unwrap()
            .ends_with("opencode-home"),
        "{launches:?}"
    );
    assert_eq!(
        launches[0]["rules"][0],
        json!({"action": "*", "resource": "*", "effect": "deny"})
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_interrupts_a_running_turn_and_reaps_the_cli() {
    let fx = fixture().await;
    let bot = fx.h.app.main_bot().await;
    let turn = send(&fx.h.app, &bot, "[slow] keep working").await;
    fx.h.app.wait_turn(turn, &["running"]).await;
    let slow = fx.fake.join("slow");
    common::until(
        "the slow turn",
        common::poll(|| std::future::ready(slow.is_file().then_some(()))),
    )
    .await;
    let stop =
        fx.h.app
            .owner(
                "POST",
                &format!("/v1/bots/{bot}/cancel"),
                Some(json!({ "request_id": Uuid::new_v4() })),
            )
            .await;
    assert!(stop.status.is_success(), "{}", stop.body);
    let status =
        fx.h.app
            .wait_turn(turn, &["interrupted", "uncertain", "failed", "completed"])
            .await;
    assert_eq!(
        status, "interrupted",
        "OpenCode confirmed the stop by exiting"
    );
    assert!(fx.host.live_processes(turn).is_empty());
    assert!(replies(&fx.h.app).await.contains("Working on it."));
}
