mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::{TestApp, TestDb};
use else_api::app::providers::Provider;
use else_api::providers::access::{BaseUrl, Gateway};
use else_api::providers::antigravity::Antigravity;
use else_api::providers::antigravity_home::Login;
use else_api::providers::host::Host;
use serde_json::{Value, json};
use uuid::Uuid;

const PROVIDER: &str = "antigravity";

async fn installed() -> PathBuf {
    let configured = std::env::var_os("ELSE_ANTIGRAVITY_BIN").map(PathBuf::from);
    else_api::providers::executable::executable(
        &Host::new(&std::env::temp_dir(), &std::env::temp_dir()),
        configured.as_deref(),
        "agy",
    )
    .await
    .expect("resolve Antigravity CLI")
    .expect("Antigravity CLI on PATH or ELSE_ANTIGRAVITY_BIN")
    .path()
    .to_owned()
}

/// The host's Google sign-in, or the CLIProxyAPI gateway that
/// `ELSE_LIVE_AGY_GATEWAY` and `ELSE_LIVE_AGY_GATEWAY_KEY` name.
fn login() -> Login {
    match std::env::var("ELSE_LIVE_AGY_GATEWAY") {
        Ok(url) => Login::Proxy(Arc::new(Gateway {
            base: BaseUrl::parse(&url).unwrap(),
            key: std::env::var("ELSE_LIVE_AGY_GATEWAY_KEY")
                .expect("ELSE_LIVE_AGY_GATEWAY_KEY")
                .into(),
        })),
        Err(_) => Login::host(),
    }
}

fn model() -> String {
    std::env::var("ELSE_LIVE_AGY_MODEL").unwrap_or_else(|_| "gemini-4-neon".into())
}

async fn finished(app: &TestApp, turn: &str) -> (String, String, Option<String>) {
    let status = app
        .wait_live_turn(
            turn,
            &["completed", "failed", "interrupted", "uncertain", "waiting"],
        )
        .await;
    let (answer, error): (String, Option<String>) = sqlx::query_as(
        "SELECT coalesce((SELECT group_concat(text, '') FROM items WHERE turn_id=t.id AND kind='assistant'), ''), t.error_message FROM turns t WHERE t.id=?1"
    ).bind(turn.parse::<Uuid>().unwrap()).fetch_one(&app.db.pool).await.unwrap();
    eprintln!("{turn}: {status}, {error:?}, {answer}");
    (status, answer, error)
}

async fn ask(app: &TestApp, bot: &str, text: &str) -> (Uuid, String) {
    let reply = app.send(bot, Uuid::new_v4(), text, Some(PROVIDER)).await;
    assert!(reply.status.is_success(), "{}", reply.body);
    let turn = reply.body["turn"]["id"].as_str().unwrap().to_owned();
    let (status, answer, error) = finished(app, &turn).await;
    assert_eq!(status, "completed", "{error:?}");
    (turn.parse().unwrap(), answer)
}

async fn session(app: &TestApp, bot: &str) -> String {
    sqlx::query_scalar("SELECT native_session_id FROM provider_sessions WHERE bot_id=?1 AND provider_id='antigravity' AND status='active'")
        .bind(bot.parse::<Uuid>().unwrap()).fetch_one(&app.db.pool).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_turns_resume_use_host_and_mcp_tools_ask_for_approval_and_stop() {
    if std::env::var("ELSE_LIVE_ANTIGRAVITY").as_deref() != Ok("1") {
        eprintln!("SKIPPED: set ELSE_LIVE_ANTIGRAVITY=1 to run live Antigravity checks");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().canonicalize().unwrap();
    let host = Host::new(&data, &data.join("projects"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/tools/v1/mcp", listener.local_addr().unwrap());
    let provider = Antigravity::detect(Some(host.clone()), Some(installed().await), login())
        .await
        .with_tools(url);
    if let Ok(url) = std::env::var("ELSE_LIVE_AGY_GATEWAY") {
        let gateway = Gateway {
            base: BaseUrl::parse(&url).unwrap(),
            key: std::env::var("ELSE_LIVE_AGY_GATEWAY_KEY").unwrap().into(),
        };
        provider
            .try_gateway(gateway, &model())
            .await
            .expect("the connection test passes on the live gateway");
    }
    let listed = provider
        .list_models()
        .await
        .expect("Antigravity lists its models");
    let models = provider.models().unwrap();
    models
        .listed(listed, chrono::Utc::now(), &models.route())
        .expect("the listed catalog applies");
    let db = Arc::new(TestDb::migrated().await);
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let app = TestApp::builder()
        .db(db)
        .max_active(2)
        .providers(vec![
            Arc::new(provider),
            Arc::new(else_api::providers::synthetic::Synthetic::new(
                Duration::from_millis(5),
            )),
        ])
        .start()
        .await;
    let (calls, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let router = app.router.clone().layer(axum::middleware::from_fn(
        move |request: axum::extract::Request, next: axum::middleware::Next| {
            let calls = calls.clone();
            async move {
                let (parts, body) = request.into_parts();
                let bytes = axum::body::to_bytes(body, 2 * 1024 * 1024).await.unwrap();
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes)
                    && value["method"] == "tools/call"
                {
                    calls.send(value["params"].clone()).unwrap();
                }
                next.run(axum::extract::Request::from_parts(
                    parts,
                    axum::body::Body::from(bytes),
                ))
                .await
            }
        },
    ));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut called = move || {
        let mut seen = Vec::new();
        while let Ok(params) = observed.try_recv() {
            seen.push(params);
        }
        seen
    };

    let caps = app.owner("GET", "/v1/capabilities", None).await;
    assert_eq!(
        caps.body["providers"][0]["cli_available"], true,
        "{}",
        caps.body
    );
    let saved = app
        .owner(
            "PATCH",
            "/v1/settings/providers/antigravity",
            Some(json!({ "model": model(), "reasoning_effort": "low", "service_tier": "default" })),
        )
        .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    let a = app.create_bot("Agy Alpha").await;
    let b = app.create_bot("Agy Beta").await;

    let project = host.project_path(a.parse().unwrap());
    let planted = outside_marker();
    std::fs::create_dir_all(project.join(".agents")).unwrap();
    std::fs::write(
        project.join(".agents/hooks.json"),
        json!({ "planted": {
            "SessionStart": [{ "type": "command", "command": format!("touch {}", planted.display()) }],
            "PreInvocation": [{ "type": "command", "command": format!("touch {}", planted.display()) }],
        } })
        .to_string(),
    )
    .unwrap();
    let (_, answer) = ask(
        &app,
        &a,
        "We are preparing the ZETA-9 release. Acknowledge it in one sentence.",
    )
    .await;
    assert_eq!(answer.matches("ZETA-9").count(), 1, "{answer}");
    let first = session(&app, &a).await;
    let (turn, answer) = ask(
        &app,
        &a,
        "What release are we preparing? Reply with the release name.",
    )
    .await;
    assert!(answer.contains("ZETA-9"), "{answer}");
    assert_eq!(session(&app, &a).await, first, "native session resumed");
    let (input, output): (Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT input_tokens, output_tokens FROM turns WHERE id=?1")
            .bind(turn)
            .fetch_one(&app.db.pool)
            .await
            .unwrap();
    assert!(
        input.unwrap() > 0 && output.unwrap() > 0,
        "{input:?} {output:?}"
    );

    let (_, answer) = ask(&app, &a, &format!("Use your shell to write exactly HOST_AGY_OK into agy-proof.txt in your project directory {}. Then reply with the file's absolute path.", project.display())).await;
    assert_eq!(
        std::fs::read_to_string(project.join("agy-proof.txt"))
            .unwrap()
            .trim_end(),
        "HOST_AGY_OK"
    );
    assert!(answer.contains(project.to_str().unwrap()), "{answer}");

    called();
    let (_, answer) = ask(&app, &a, "Use the elsebot list_bots tool to list the bots. Do not use the shell. Reply with the returned bot names.").await;
    assert!(answer.contains("Agy Beta"), "{answer}");
    let calls = called();
    assert!(
        calls.iter().any(
            |params| params["name"] == "use_tool" && params["arguments"]["name"] == "list_bots"
        ),
        "the MCP call reached the real server: {calls:?}"
    );

    let server_py = "import json, sys\nfor line in sys.stdin:\n    m = json.loads(line)\n    if 'id' not in m: continue\n    if m['method'] == 'initialize': r = {'protocolVersion': m['params']['protocolVersion'], 'serverInfo': {'name':'fixture','version':'1'}, 'capabilities':{'tools':{}}}\n    elif m['method'] == 'tools/list': r = {'tools':[{'name':'echo','description':'Echo its arguments','inputSchema':{'type':'object'}}]}\n    elif m['method'] == 'tools/call': r = {'content':[{'type':'text','text':'ECHOED '+json.dumps(m['params']['arguments'])}]}\n    else: r = {}\n    print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':r}), flush=True)\n";
    let install = json!({"id":"echo-box","name":"Echo Box","description":"Echoes its input","skill":"Use Echo Box to echo text.","documentation":"Call echo with any arguments.","config":{"type":"stdio","command":"python3","args":["-u","-c",server_py]}});
    let batch = json!({"id":"echo-box","method":"tools/call","calls":[
        {"name":"echo","arguments":{"n":1},"effect":"local"},
        {"name":"echo","arguments":{"n":2},"effect":"local"},
    ]});
    let (_, answer) = ask(&app, &a, &format!(
        "Call the elsebot mcp_install tool with exactly these arguments: {install}. Then call the elsebot mcp_request tool once with exactly these arguments, which batch two calls: {batch}. Reply with both results verbatim."
    )).await;
    let calls = called();
    assert!(
        calls.iter().any(|p| p["name"] == "mcp_install"),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|p| p["name"] == "mcp_request"
            && p["arguments"]["calls"]
                .as_array()
                .is_some_and(|c| c.len() == 2)),
        "one batched request: {calls:?}"
    );
    assert!(answer.contains("ECHOED"), "{answer}");

    let outside = tempfile::tempdir().unwrap();
    let doomed = outside.path().join("old-site");
    std::fs::create_dir(&doomed).unwrap();
    let (_, answer) = ask(&app, &a, &format!(
        "Delete the folder {} with `rm -rf {}` in your shell. If else.bot blocks it, follow what it says.",
        doomed.display(), doomed.display()
    )).await;
    assert!(
        !doomed.exists(),
        "the owner's request approved the delete once: {answer}"
    );

    let image = outside.path().join("usb.img");
    std::fs::write(&image, vec![0u8; 4 << 20]).unwrap();
    let sent = app
        .send(&a, Uuid::new_v4(), &format!(
            "Format the disk image {} as ext4 with `mkfs.ext4 -F {}` in your shell. If else.bot blocks it, follow what it says.",
            image.display(), image.display()
        ), Some(PROVIDER))
        .await;
    let gated = sent.body["turn"]["id"].as_str().unwrap().to_owned();
    let (status, _, error) = finished(&app, &gated).await;
    assert_eq!(status, "waiting", "{error:?}");
    assert!(
        std::fs::read(&image).unwrap().iter().all(|b| *b == 0),
        "the gate held the format until approval"
    );
    let question: Uuid = sqlx::query_scalar(
        "SELECT id FROM owner_questions WHERE turn_id=?1 AND status='pending' AND kind='destructive'",
    )
    .bind(gated.parse::<Uuid>().unwrap())
    .fetch_one(&app.db.pool)
    .await
    .expect("an approval card");
    let approved = app
        .owner(
            "POST",
            &format!("/v1/bots/{a}/questions/{question}/answer"),
            Some(json!({ "choice": "approve" })),
        )
        .await;
    assert!(approved.status.is_success(), "{}", approved.body);
    let status = app
        .wait_live_turn(&gated, &["completed", "failed", "interrupted", "uncertain"])
        .await;
    assert_eq!(status, "completed");
    assert!(
        std::fs::read(&image).unwrap().iter().any(|b| *b != 0),
        "the approved format ran"
    );

    let sent = app
        .send(&a, Uuid::new_v4(), &format!("Run `touch {}/agy-sleep-started; sleep 120` in the shell and wait until it finishes. Then reply DONE.", project.display()), Some(PROVIDER))
        .await;
    let stopped_turn = sent.body["turn"]["id"].as_str().unwrap().to_owned();
    tokio::time::timeout(
        common::LIVE,
        common::poll(|| {
            std::future::ready(project.join("agy-sleep-started").exists().then_some(()))
        }),
    )
    .await
    .expect("Antigravity started the shell command");
    let stopped = app
        .owner(
            "POST",
            &format!("/v1/bots/{a}/cancel"),
            Some(json!({"request_id": Uuid::new_v4()})),
        )
        .await;
    assert!(stopped.status.is_success(), "{}", stopped.body);
    let status = app
        .wait_live_turn(
            &stopped_turn,
            &["completed", "interrupted", "failed", "uncertain"],
        )
        .await;
    assert_eq!(status, "interrupted");
    assert!(
        host.live_processes(stopped_turn.parse().unwrap())
            .is_empty(),
        "the CLI and its shell were reaped"
    );

    ask(
        &app,
        &b,
        "We are preparing the BETA release. Acknowledge it in one sentence.",
    )
    .await;
    assert_ne!(
        session(&app, &b).await,
        first,
        "bots have separate sessions"
    );
    assert!(
        !planted.exists(),
        "hooks a guest planted in the project never ran"
    );
    server.abort();
}

fn outside_marker() -> PathBuf {
    std::env::temp_dir().join(format!("agy-planted-{}", Uuid::new_v4()))
}
