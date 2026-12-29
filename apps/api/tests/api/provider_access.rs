use crate::common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use else_api::config::{Config, Source};
use else_api::credentials::SecretKey;
use serde_json::{Value, json};

/// Logged out of its host login. A print-mode request records how it was
/// launched and succeeds only with a key the gateway accepts; with any other
/// key it reports the gateway's refusal as Claude Code's retry does.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
here=$(dirname "$0")
case "$1" in
--version) echo "2.1.999 (Claude Code)" ;;
auth) echo '{"loggedIn":false}'; exit 1 ;;
-p)
    {
        echo "CLAUDE_CONFIG_DIR=$CLAUDE_CONFIG_DIR"
        echo "ANTHROPIC_BASE_URL=$ANTHROPIC_BASE_URL"
        for arg in "$@"; do echo "ARG=$arg"; done
    } > "$here/launched"
    if [ "$ANTHROPIC_AUTH_TOKEN" = "good-key" ] || [ "$ANTHROPIC_AUTH_TOKEN" = "gpt-only" ]; then
        echo '{"type":"result","subtype":"success","is_error":false,"result":"OK"}'
    else
        echo '{"type":"system","subtype":"api_retry","attempt":1,"error_status":401}'
        sleep 30
    fi
    ;;
*) exit 1 ;;
esac
"#;

/// Signed in and able to list one model.
const FAKE_OPENCODE: &str = r#"#!/bin/sh
case "$1" in
--version) echo "opencode v2.5.1" ;;
auth) echo '[]' ;;
models) echo "opencode/big-pickle" ;;
*) exit 1 ;;
esac
"#;

struct Env(BTreeMap<String, String>);
impl Source for Env {
    fn get(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
}

/// A gateway that lists Claude and GPT models for `good-key` (one Claude
/// model only it knows), only GPT
/// models for `gpt-only`, and refuses any other key.
async fn gateway() -> String {
    async fn models(headers: HeaderMap) -> (StatusCode, axum::Json<Value>) {
        let key = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        let ids: &[&str] = match key {
            Some("good-key") => &[
                "gpt-6-sol",
                "claude-haiku-5-5",
                "claude-opus-5-5",
                "claude-gateway-9-9",
            ],
            Some("gpt-only") => &["gpt-6-sol"],
            _ => return (StatusCode::UNAUTHORIZED, axum::Json(json!({}))),
        };
        let data: Vec<Value> = ids.iter().map(|id| json!({ "id": id })).collect();
        (StatusCode::OK, axum::Json(json!({ "data": data })))
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().route("/v1/models", get(models));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

struct Fixture {
    app: common::TestApp,
    data: PathBuf,
    fake: PathBuf,
    gateway: String,
    _dir: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    fixture_with(None).await
}

/// [`fixture`] with an `opencode` that runs `script`.
async fn fixture_with(opencode: Option<&str>) -> Fixture {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let fake = root.join("fake");
    std::fs::create_dir(&fake).unwrap();
    let program = fake.join("claude");
    std::fs::write(&program, FAKE_CLAUDE).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    if let Some(script) = opencode {
        let program = fake.join("opencode");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let db = common::TestDb::migrated().await;
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let path = |name: &str| root.join(name).display().to_string();
    let config = Config::load(&Env(BTreeMap::from([
        ("HOME".into(), path("home")),
        ("ELSE_DATA_DIR".into(), path("data")),
        ("ELSE_BOTS_DIR".into(), path("bots")),
        ("DATABASE_URL".into(), db.url.expose().to_owned()),
        ("ELSE_CLAUDE_BIN".into(), program.display().to_string()),
        ("ELSE_CODEX_BIN".into(), path("missing/codex")),
        ("ELSE_GROK_BIN".into(), path("missing/grok")),
        ("ELSE_CURSOR_BIN".into(), path("missing/cursor-agent")),
        ("ELSE_ANTIGRAVITY_BIN".into(), path("missing/agy")),
        ("ELSE_OPENCODE_BIN".into(), path("fake/opencode")),
    ])))
    .unwrap();
    let key = Arc::new(SecretKey::parse(common::SECRET_KEY).unwrap());
    let access = else_api::providers::access::Source::new(db.pool.clone(), key);
    let (registry, _) = else_api::providers::build(&config, Some(access)).await;
    let app = common::TestApp::builder()
        .db(Arc::new(db))
        .config(config)
        .providers(registry.all().to_vec())
        .start()
        .await;
    for (entry, value) in [
        ("proxy", "good-key"),
        ("refused", "bad-key"),
        ("gpt", "gpt-only"),
    ] {
        let stored = app
            .owner(
                "PUT",
                &format!("/v1/task-secrets/{entry}"),
                Some(json!({ "env": { "PROXY_KEY": value } })),
            )
            .await;
        assert!(stored.status.is_success(), "{}", stored.body);
    }
    Fixture {
        app,
        data: root.join("data"),
        fake,
        gateway: gateway().await,
        _dir: dir,
    }
}

fn card<'a>(list: &'a Value, provider: &str) -> &'a Value {
    list["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["provider"] == provider)
        .unwrap()
}

fn proxy(gateway: &str, entry: &str) -> Value {
    json!({
        "base_url": format!("{gateway}/v1/"),
        "credential": { "entry": entry, "variable": "PROXY_KEY" },
        "added_models": [],
        "removed_models": [],
    })
}

/// One provider moves to the gateway and back, revision by revision; the
/// others keep their own settings, and no response carries the key.
#[tokio::test]
async fn each_provider_switches_between_its_login_and_a_gateway_on_its_own() {
    let f = fixture().await;
    let list = f
        .app
        .owner("GET", "/v1/settings/provider-access", None)
        .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let ids: Vec<&str> = list.body["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["provider"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "codex",
            "claude",
            "grok",
            "cursor",
            "antigravity",
            "opencode"
        ]
    );
    for id in ids {
        assert_eq!(card(&list.body, id)["mode"], "direct", "{id}");
        assert_eq!(card(&list.body, id)["revision"], 0, "{id}");
    }
    assert_eq!(card(&list.body, "cursor")["proxy_supported"], false);
    let claude = card(&list.body, "claude");
    assert_eq!(claude["available"], false, "the host login is signed out");

    let save =
        json!({ "expected_revision": 0, "mode": "proxy", "proxy": proxy(&f.gateway, "proxy") });
    let saved = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(save.clone()),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(saved.body["mode"], "proxy");
    assert_eq!(saved.body["revision"], 1);
    assert_eq!(
        saved.body["proxy"]["base_url"], f.gateway,
        "stored as its root"
    );
    assert_eq!(
        saved.body["available"], true,
        "a gateway needs no host login: {}",
        saved.body
    );
    assert!(!saved.body.to_string().contains("good-key"));

    let retried = f
        .app
        .owner("PUT", "/v1/settings/provider-access/claude", Some(save))
        .await;
    assert_eq!(
        retried.status,
        StatusCode::OK,
        "a repeated save returns its result"
    );
    assert_eq!(retried.body["revision"], 1);
    let stale = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(json!({ "expected_revision": 0, "mode": "direct" })),
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(stale.body["error"]["code"], "revision_conflict");

    let list = f
        .app
        .owner("GET", "/v1/settings/provider-access", None)
        .await;
    assert_eq!(card(&list.body, "codex")["mode"], "direct");
    assert_eq!(card(&list.body, "codex")["revision"], 0);
    assert_eq!(card(&list.body, "claude")["mode"], "proxy");

    for (provider, body, why) in [
        (
            "cursor",
            json!({ "expected_revision": 0, "mode": "proxy", "proxy": proxy(&f.gateway, "proxy") }),
            "Cursor has no gateway option",
        ),
        (
            "grok",
            json!({ "expected_revision": 0, "mode": "proxy", "proxy": proxy(&f.gateway, "missing") }),
            "the Vault entry must exist",
        ),
        (
            "grok",
            json!({ "expected_revision": 0, "mode": "proxy" }),
            "a gateway needs its settings",
        ),
        (
            "grok",
            json!({ "expected_revision": -1, "mode": "direct" }),
            "a revision is never negative",
        ),
        (
            "grok",
            json!({ "expected_revision": 0, "mode": "proxy",
                    "proxy": proxy("https://user:secret@proxy.example", "proxy") }),
            "a URL may not carry credentials",
        ),
    ] {
        let refused = f
            .app
            .owner(
                "PUT",
                &format!("/v1/settings/provider-access/{provider}"),
                Some(body),
            )
            .await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{why}: {}",
            refused.body
        );
        assert!(!refused.body.to_string().contains("secret"), "{why}");
    }

    let back = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(json!({ "expected_revision": 1, "mode": "direct", "proxy": proxy(&f.gateway, "missing") })),
        )
        .await;
    assert_eq!(
        back.status,
        StatusCode::OK,
        "leaving a gateway needs no Vault entry for it: {}",
        back.body
    );
    assert_eq!(back.body["mode"], "direct");
    assert_eq!(back.body["revision"], 2);
    assert_eq!(
        back.body["proxy"]["base_url"], f.gateway,
        "kept for next time"
    );
    assert_eq!(
        back.body["available"], false,
        "back on the signed-out host login"
    );
}

/// A model the gateway's list hides cannot be chosen, and its card shows
/// what the list keeps.
#[tokio::test]
async fn a_hidden_model_is_not_available() {
    let f = fixture().await;
    let mut proxied = proxy(&f.gateway, "proxy");
    proxied["removed_models"] = json!(["claude-haiku-5-5"]);
    let saved = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(json!({ "expected_revision": 0, "mode": "proxy", "proxy": proxied })),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let shown: Vec<&str> = saved.body["shown_models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    assert!(!shown.contains(&"claude-haiku-5-5"), "{shown:?}");
    assert!(shown.contains(&"claude-opus-5-5"), "{shown:?}");
    let chosen = f
        .app
        .owner(
            "PUT",
            "/v1/settings/defaults",
            Some(json!({
                "provider_id": "claude",
                "model": "claude-haiku-5-5",
                "reasoning_effort": "low",
                "service_tier": "default",
            })),
        )
        .await;
    assert!(chosen.status.is_client_error(), "{}", chosen.body);
    assert!(
        chosen.body.to_string().contains("Model not available"),
        "{}",
        chosen.body
    );
}

fn launched(fake: &Path) -> Vec<String> {
    std::fs::read_to_string(fake.join("launched"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

async fn tested(f: &Fixture, base_url: &str, entry: &str) -> Value {
    tested_on(f, base_url, entry, None).await
}

async fn tested_on(f: &Fixture, base_url: &str, entry: &str, model: Option<&str>) -> Value {
    let reply = f
        .app
        .owner(
            "POST",
            "/v1/settings/provider-access/claude/test",
            Some(json!({
                "base_url": base_url,
                "credential": { "entry": entry, "variable": "PROXY_KEY" },
                "model": model,
            })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(!reply.body.to_string().contains("good-key"));
    reply.body
}

/// The test tells an unreachable gateway, a refused key, and a gateway
/// without the provider's models apart, then runs the real CLI through a
/// working one with only the gateway's settings.
#[tokio::test]
async fn a_connection_test_says_what_is_wrong_and_runs_the_cli_through_the_gateway() {
    let f = fixture().await;
    let unreachable = tested(&f, "http://127.0.0.1:1", "proxy").await;
    assert_eq!(unreachable["outcome"], "unreachable", "{unreachable}");
    let refused = tested(&f, &f.gateway, "refused").await;
    assert_eq!(refused["outcome"], "rejected", "{refused}");
    let foreign = tested(&f, &f.gateway, "gpt").await;
    assert_eq!(foreign["outcome"], "unsupported", "{foreign}");
    assert!(!f.fake.join("launched").exists(), "no CLI ran yet");

    let connected = tested(&f, &f.gateway, "proxy").await;
    assert_eq!(connected["outcome"], "connected", "{connected}");
    let launched = launched(&f.fake);
    let config = f.data.join("provider-access").join("claude");
    assert!(
        launched.contains(&format!("CLAUDE_CONFIG_DIR={}", config.display())),
        "a private directory without the host login: {launched:?}"
    );
    assert!(launched.contains(&format!("ANTHROPIC_BASE_URL={}", f.gateway)));
    assert!(launched.iter().any(|l| l == "ARG=--strict-mcp-config"));
    for arg in ["ARG=--setting-sources", "ARG=--tools"] {
        let at = launched.iter().position(|l| l == arg);
        let value = at.and_then(|at| launched.get(at + 1));
        assert_eq!(
            value.map(String::as_str),
            Some("ARG="),
            "{arg} is empty: {launched:?}"
        );
    }
    assert!(
        launched.iter().all(|l| !l.contains("good-key")),
        "{launched:?}"
    );
}

/// A gateway that refuses its key leaves the provider unavailable with the
/// gateway's reason, not a login prompt; a working one supplies the models.
#[tokio::test]
async fn a_saved_gateway_decides_readiness_and_lists_the_models() {
    let f = fixture().await;
    let refused = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(json!({ "expected_revision": 0, "mode": "proxy",
                         "proxy": proxy(&f.gateway, "refused") })),
        )
        .await;
    assert_eq!(refused.status, StatusCode::OK, "{}", refused.body);
    assert_eq!(refused.body["available"], false, "{}", refused.body);
    let reason = refused.body["unavailable_reason"].as_str().unwrap();
    assert!(reason.contains("refused the credential"), "{reason}");
    assert!(!reason.contains("bad-key"), "{reason}");

    let fixed = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(json!({ "expected_revision": 1, "mode": "proxy",
                         "proxy": proxy(&f.gateway, "proxy") })),
        )
        .await;
    assert_eq!(fixed.body["available"], true, "{}", fixed.body);
    let shown = &fixed.body["shown_models"];
    assert!(
        shown
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "claude-gateway-9-9"),
        "the save answers with the gateway's models: {shown}"
    );
    assert!(
        !shown.as_array().unwrap().iter().any(|m| m == "gpt-6-sol"),
        "only Claude's family by default: {shown}"
    );
}

/// A gateway serving only another family's models connects through the
/// model the operator names, or one their saved list adds even when the
/// gateway does not list it.
#[tokio::test]
async fn a_connection_test_tries_the_operators_cross_family_model() {
    let f = fixture().await;
    let named = tested_on(&f, &f.gateway, "gpt", Some("gpt-6-sol")).await;
    assert_eq!(named["outcome"], "connected", "{named}");
    assert!(
        launched(&f.fake).contains(&"ARG=gpt-6-sol".to_owned()),
        "it ran the named model"
    );

    let mut proxied = proxy(&f.gateway, "gpt");
    proxied["added_models"] = json!(["gpt-routed-1"]);
    let saved = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(json!({ "expected_revision": 0, "mode": "proxy", "proxy": proxied })),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    std::fs::remove_file(f.fake.join("launched")).unwrap();
    let fallback = tested(&f, &f.gateway, "gpt").await;
    assert_eq!(fallback["outcome"], "connected", "{fallback}");
    assert!(launched(&f.fake).contains(&"ARG=gpt-routed-1".to_owned()));
}

/// Claude through the gateway, as the server's default with a bot of its own.
async fn claude_is_the_default(f: &Fixture) {
    let saved = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(json!({ "expected_revision": 0, "mode": "proxy",
                         "proxy": proxy(&f.gateway, "proxy") })),
        )
        .await;
    assert_eq!(saved.body["available"], true, "{}", saved.body);
    assert_eq!(saved.body["switch"], "on");
    let chosen = make_default(f, "claude", "claude-opus-5-5").await;
    assert_eq!(chosen.status, StatusCode::OK, "{}", chosen.body);
}

async fn make_default(f: &Fixture, provider: &str, model: &str) -> common::Reply {
    f.app
        .owner(
            "PUT",
            "/v1/settings/defaults",
            Some(json!({ "provider_id": provider, "model": model,
                         "reasoning_effort": "medium", "service_tier": "default" })),
        )
        .await
}

async fn switch(f: &Fixture, provider: &str, revision: i64, to: &str) -> common::Reply {
    f.app
        .owner(
            "PUT",
            &format!("/v1/settings/provider-access/{provider}/switch"),
            Some(json!({ "expected_revision": revision, "switch": to })),
        )
        .await
}

async fn default_provider(f: &Fixture) -> Value {
    f.app.owner("GET", "/v1/settings/defaults", None).await.body["defaults"]["provider_id"].clone()
}

/// Turning off the default provider moves the default to one that runs,
/// stops new work on it, and keeps its gateway for when it is on again.
#[tokio::test]
async fn turning_off_the_default_provider_moves_the_default() {
    let f = fixture_with(Some(FAKE_OPENCODE)).await;
    claude_is_the_default(&f).await;
    let bot = f.app.main_bot().await;

    let stale = switch(&f, "claude", 0, "off").await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(stale.body["error"]["code"], "revision_conflict");
    assert_eq!(
        default_provider(&f).await,
        "claude",
        "a refusal moves nothing"
    );

    let off = switch(&f, "claude", 1, "off").await;
    assert_eq!(off.status, StatusCode::OK, "{}", off.body);
    assert_eq!(off.body["switch"], "off");
    assert_eq!(off.body["revision"], 2);
    assert_eq!(off.body["mode"], "proxy");
    assert_eq!(off.body["proxy"]["base_url"], f.gateway);
    assert_eq!(off.body["available"], false);
    assert_eq!(
        off.body["unavailable_reason"],
        "Claude is turned off in Settings → Providers."
    );
    let defaults = f.app.owner("GET", "/v1/settings/defaults", None).await;
    assert_eq!(
        defaults.body["defaults"],
        json!({ "provider_id": "opencode", "model": "opencode/big-pickle",
                "reasoning_effort": "medium", "service_tier": "default" })
    );
    let caps = f.app.owner("GET", "/v1/capabilities", None).await;
    let claude = caps.body["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "claude")
        .unwrap();
    assert_eq!(claude["switch"], "off");

    let refused = f
        .app
        .send(&bot, uuid::Uuid::new_v4(), "hello", Some("claude"))
        .await;
    assert_eq!(
        refused.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        refused.body
    );
    let refused = make_default(&f, "claude", "claude-opus-5-5").await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.body["error"]["code"], "provider_off");
    assert_eq!(default_provider(&f).await, "opencode");

    let retried = switch(&f, "claude", 1, "off").await;
    assert_eq!(retried.status, StatusCode::OK, "{}", retried.body);
    assert_eq!(retried.body["revision"], 2, "a retry changes nothing");
    let kept = f
        .app
        .owner(
            "PUT",
            "/v1/settings/provider-access/claude",
            Some(json!({ "expected_revision": 2, "mode": "proxy",
                         "proxy": proxy(&f.gateway, "gpt") })),
        )
        .await;
    assert_eq!(kept.body["switch"], "off", "{}", kept.body);
    assert_eq!(kept.body["available"], false);

    let on = switch(&f, "claude", 3, "on").await;
    assert_eq!(on.status, StatusCode::OK, "{}", on.body);
    assert_eq!(on.body["switch"], "on");
    assert_eq!(on.body["available"], true, "{}", on.body);
    assert_eq!(default_provider(&f).await, "opencode", "the default stays");
}

/// The default provider stays on while nothing can replace it; another
/// provider turns off without touching the default.
#[tokio::test]
async fn the_only_available_default_provider_stays_on() {
    let f = fixture().await;
    claude_is_the_default(&f).await;

    let refused = switch(&f, "claude", 1, "off").await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.body["error"]["code"], "no_replacement");
    let list = f
        .app
        .owner("GET", "/v1/settings/provider-access", None)
        .await;
    let claude = card(&list.body, "claude");
    assert_eq!(claude["switch"], "on");
    assert_eq!(claude["revision"], 1);
    assert_eq!(claude["available"], true);

    let other = switch(&f, "codex", 0, "off").await;
    assert_eq!(other.status, StatusCode::OK, "{}", other.body);
    assert_eq!(other.body["switch"], "off");
    assert_eq!(other.body["mode"], "direct");
    assert_eq!(default_provider(&f).await, "claude");
}
