use crate::common;

use std::sync::Arc;

use axum::http::StatusCode;
use chrono::DateTime;
use common::guest::Guest;
use common::recorder::{GATE, Harness, harness, tool};
use common::{TestApp, TestDb};
use else_api::computers::{ComputerConfig, ComputerManager};
use serde_json::{Value, json};
use uuid::Uuid;

async fn with_computer() -> (Harness, Arc<Guest>) {
    let db = Arc::new(TestDb::migrated().await);
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let guest = Arc::new(Guest::new());
    let manager = Arc::new(ComputerManager::new(
        db.pool.clone(),
        guest.clone(),
        ComputerConfig::default(),
    ));
    manager.reconcile_startup().await.unwrap();
    (
        harness(TestApp::builder().db(db).computers(manager)).await,
        guest,
    )
}

const FULL: &str = "The server's disk is almost full (7% free, 10% is kept in reserve). Free \
    space on the server, or ask a bot to delete files on its computer: the server gets that space \
    back once the computer stops, unless it was restored from a backup.";

fn list() -> Value {
    json!({ "command": "du -sh ~/.cache", "effect": "local" })
}

/// Save a routine from an owner turn and start its first run, held
/// running; returns the run's turn and grant.
async fn routine_run(h: &Harness, bot: &str) -> (Uuid, String) {
    let (setup, token) = h.running(bot, GATE).await;
    let created = tool(
        &h.app,
        &token,
        "routine_create",
        json!({ "name": "Build", "prompt": format!("{GATE} Build the site."),
                "cron": "0 9 1 1 *" }),
    )
    .await;
    created.ok();
    let next = created.result["routine"]["next_run_at"].as_str().unwrap();
    let due = DateTime::parse_from_rfc3339(next).unwrap().to_utc();
    h.release(setup).await;
    h.app.wait_turn(setup, &["completed"]).await;
    let admitted =
        else_api::db::routines::admit_due(&h.app.db.pool, &h.app.state.registry, None, due, 8)
            .await
            .unwrap();
    assert_eq!(admitted.queued, 1);
    h.app.scheduler.wake();
    let run: Uuid = sqlx::query_scalar("SELECT turn_id FROM routine_runs")
        .fetch_one(&h.app.db.pool)
        .await
        .unwrap();
    let (_, token) = h.started(run).await;
    (run, token)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_host_disk_warns_bots_then_keeps_computers_for_owner_cleanup() {
    let (h, guest) = with_computer().await;
    let app = &h.app;
    let bot = app.main_bot().await;

    guest.host(50, 400);
    let (turn, token) = h.running(&bot, GATE).await;
    let packet = h.packets().await.last().unwrap().clone();
    assert!(
        packet.contains(
            "[else.bot host disk] The server's disk is getting full: 12% of its 400 GB is free, \
             and 10% is kept in reserve."
        ),
        "{packet}"
    );
    tool(app, &token, "computer_run", list()).await.ok();
    h.release(turn).await;
    app.wait_turn(turn, &["completed"]).await;

    guest.host(30, 400);
    let listed = app.owner("GET", "/v1/computers", None).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert_eq!(
        listed.body["host_disk"],
        json!({ "state": "full", "free_bytes": 30u64 << 30, "total_bytes": 400u64 << 30,
                "reserve_bytes": 40u64 << 30, "reserve_percent": 10, "largest": [] })
    );
    sqlx::query("UPDATE bot_computers SET image = 'img:old'")
        .execute(&app.db.pool)
        .await
        .unwrap();
    let upgrade = app
        .owner("POST", &format!("/v1/bots/{bot}/computer/upgrade"), None)
        .await;
    assert_eq!(upgrade.status, StatusCode::CONFLICT, "{}", upgrade.body);
    assert_eq!(upgrade.body["error"]["code"], "upgrade_refused");
    assert_eq!(upgrade.body["error"]["message"], FULL);

    let (run, token) = routine_run(&h, &bot).await;
    let packet = h.packets().await.last().unwrap().clone();
    assert!(
        packet.contains("use your computer only to delete files"),
        "{packet}"
    );
    let refused = tool(app, &token, "computer_run", list()).await;
    assert!(refused.error, "{}", refused.body);
    assert_eq!(
        refused.result["error"],
        format!("HOST_DISK_FULL: {FULL} Nothing was run."),
        "{}",
        refused.body
    );
    h.release(run).await;
    app.wait_turn(run, &["completed"]).await;

    let (turn, token) = h.running(&bot, GATE).await;
    let cleaned = tool(
        app,
        &token,
        "computer_run",
        json!({ "command": "rm -rf ~/.cache/bun", "effect": "local" }),
    )
    .await;
    cleaned.ok();
    h.release(turn).await;
    app.wait_turn(turn, &["completed"]).await;

    let other = app.create_bot("Writer").await;
    let (turn, token) = h.running(&other, GATE).await;
    let created = tool(app, &token, "computer_run", list()).await;
    assert!(created.error, "{}", created.body);
    assert_eq!(
        created.body["result"]["content"][0]["text"],
        format!("COMPUTER_UNAVAILABLE: {FULL}"),
        "no new computer below the reserve"
    );
    h.release(turn).await;
    app.wait_turn(turn, &["completed"]).await;

    guest.host(80, 400);
    let (turn, token) = h.running(&bot, GATE).await;
    let packet = h.packets().await.last().unwrap().clone();
    assert!(
        packet.contains("[else.bot host disk] The server's disk has room again"),
        "{packet}"
    );
    tool(app, &token, "computer_run", list()).await.ok();
    h.release(turn).await;
    app.wait_turn(turn, &["completed"]).await;
}

/// The server channel's next `server.disk` event, skipping its pause.
async fn next_disk(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    common::until("a server.disk event", async {
        loop {
            let Some(Ok(Message::Text(text))) = socket.next().await else {
                panic!("the socket closed");
            };
            let event: Value = serde_json::from_str(&text).unwrap();
            if event["event"] == "server.disk" {
                return event["data"]["host_disk"].clone();
            }
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_sees_the_host_disk_live_while_it_is_low_or_full() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let (h, guest) = with_computer().await;
    guest.host(30, 400);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = h.app.router.clone();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut request = format!("ws://{addr}/v1/ws").into_client_request().unwrap();
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", common::TOKEN).parse().unwrap(),
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    socket
        .send(Message::Text(
            json!({ "op": "subscribe", "channel": "server" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        next_disk(&mut socket).await,
        json!({ "state": "full", "free_bytes": 30u64 << 30, "total_bytes": 400u64 << 30,
                "reserve_bytes": 40u64 << 30, "reserve_percent": 10, "largest": [] })
    );

    guest.host(50, 400);
    let bot = h.app.main_bot().await;
    let (turn, _) = h.running(&bot, GATE).await;
    assert_eq!(
        next_disk(&mut socket).await["state"],
        "low",
        "a turn reads it"
    );
    h.release(turn).await;
    h.app.wait_turn(turn, &["completed"]).await;

    guest.host(80, 400);
    h.app.owner("GET", "/v1/computers", None).await;
    assert_eq!(next_disk(&mut socket).await["state"], "ok");
}
