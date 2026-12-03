use crate::common;

use else_api::db::memory::{self, Kind, NewEntry};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread")]
async fn files_are_private_durable_and_every_connection_enforces_foreign_keys() {
    let db = common::TestDb::migrated().await;
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let path = db.pool.connect_options().get_filename().to_owned();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut connections = Vec::new();
    for _ in 0..8 {
        let mut conn = db.pool.acquire().await.unwrap();
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(mode, "wal");
        assert!(
            sqlx::query("INSERT INTO conversations (id, bot_id) VALUES (?1, ?2)")
                .bind(Uuid::new_v4())
                .bind(Uuid::new_v4())
                .execute(&mut *conn)
                .await
                .is_err()
        );
        connections.push(conn);
    }
    drop(connections);
    db.pool.close().await;
    let reopened = else_api::db::connect(&db.url).await.unwrap();
    assert!(
        else_api::db::installation::check_installed(&reopened)
            .await
            .unwrap()
            .is_some()
    );
    else_api::db::migrate(&reopened).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
            .fetch_one(&reopened)
            .await
            .unwrap(),
        "ok"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lexical_search_accepts_phrases_alternatives_exclusions_and_punctuation() {
    let app = common::TestApp::installed().await;
    let bot: Uuid = app.main_bot().await.parse().unwrap();
    for (key, body) in [
        ("a", "red fox at the café"),
        ("b", "red slow fox"),
        ("c", "blue bird"),
    ] {
        let mut tx = app.db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        memory::append(
            &mut tx,
            bot,
            &NewEntry {
                request_key: key,
                kind: Kind::AssistantMessage,
                body,
                source: serde_json::json!({}),
                supersedes_seq: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    for (query, count) in [
        ("\"red fox\"", 1),
        ("fox OR bird", 3),
        ("red -slow", 1),
        ("café", 1),
        ("", 0),
        ("\"", 0),
        ("{}():*", 0),
        ("fox\" OR (", 2),
    ] {
        let result = memory::search(
            &app.db.pool,
            bot,
            query,
            false,
            None,
            0,
            memory::SEARCH_BUDGET,
        )
        .await
        .unwrap();
        assert_eq!(result.hits.len(), count, "{query}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_past_its_budget_is_interrupted_and_frees_its_connection() {
    let app = common::TestApp::installed().await;
    let bot: Uuid = app.main_bot().await.parse().unwrap();
    for i in 0..200 {
        let key = format!("k{i}");
        let body = format!("common words repeated in entry {i}");
        let mut tx = app.db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        memory::append(
            &mut tx,
            bot,
            &NewEntry {
                request_key: &key,
                kind: Kind::AssistantMessage,
                body: &body,
                source: serde_json::json!({}),
                supersedes_seq: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    let one = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with((*app.db.pool.connect_options()).clone())
        .await
        .unwrap();
    let late = memory::search(&one, bot, "common", false, None, 0, Duration::ZERO).await;
    assert!(
        matches!(late, Err(memory::SearchError::TimedOut)),
        "{:?}",
        late.err()
    );
    let count: i64 = sqlx::query_scalar(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10000)
         SELECT count(*) FROM n",
    )
    .fetch_one(&one)
    .await
    .unwrap();
    assert_eq!(count, 10000, "the connection drops the expired budget");
    let held = one.acquire().await.unwrap();
    let started = std::time::Instant::now();
    let queued = memory::search(
        &one,
        bot,
        "common",
        false,
        None,
        0,
        Duration::from_millis(200),
    )
    .await;
    assert!(
        matches!(queued, Err(memory::SearchError::TimedOut)),
        "{:?}",
        queued.err()
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "waiting for a connection counts against the budget"
    );
    drop(held);
    let page = memory::search(&one, bot, "common", false, None, 0, memory::SEARCH_BUDGET)
        .await
        .unwrap();
    assert_eq!(page.hits.len(), 20);
    assert_eq!(page.next_offset, Some(20));
}
