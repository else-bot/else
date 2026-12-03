use crate::common;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::http::StatusCode;
use common::TestApp;
use else_api::app::providers::Profile;
use else_api::db::memory::{self, Kind, NewEntry};
use else_api::db::memory_tree;
use else_api::memory_worker::{Compactor, Step, Summarizer, SummaryError};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

#[derive(Default)]
struct Scripted {
    replies: Mutex<VecDeque<Result<String, SummaryError>>>,
    prompts: Mutex<Vec<String>>,
    /// The reasoning effort of each attempt.
    efforts: Mutex<Vec<String>>,
    delay: Mutex<std::time::Duration>,
    started: tokio::sync::Notify,
    /// What `available` and `recheck` report, when not available.
    unavailable: Mutex<Option<String>>,
    rechecks: AtomicUsize,
    /// Whether each attempt had the longer deadline.
    patience: Mutex<Vec<bool>>,
}

#[async_trait]
impl Summarizer for Scripted {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn available(&self) -> bool {
        self.unavailable.lock().unwrap().is_none()
    }

    async fn recheck(&self) -> Result<(), String> {
        self.rechecks.fetch_add(1, Ordering::SeqCst);
        self.unavailable.lock().unwrap().clone().map_or(Ok(()), Err)
    }

    fn quicker(&self, profile: &Profile) -> Profile {
        Profile {
            reasoning_effort: "low".into(),
            ..profile.clone()
        }
    }

    async fn summarize(
        &self,
        _bot: Uuid,
        profile: &Profile,
        prompt: &str,
        patient: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<String, SummaryError> {
        self.patience.lock().unwrap().push(patient);
        self.efforts
            .lock()
            .unwrap()
            .push(profile.reasoning_effort.clone());
        let delay = *self.delay.lock().unwrap();
        self.started.notify_one();
        if !delay.is_zero() {
            tokio::select! {
                _ = cancel.cancelled() => return Err(SummaryError::Failed("cancelled".into())),
                _ = tokio::time::sleep(delay) => {}
            }
        }
        assert_eq!(profile.model, "gpt-6.1-sol", "the saved profile is used");
        self.prompts.lock().unwrap().push(prompt.to_owned());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok("Summary: short.".to_owned()))
    }
}

async fn recipe(app: &TestApp, node: usize) {
    let reply = app
        .owner(
            "PATCH",
            "/v1/settings/memory",
            Some(json!({ "node_bytes": node, "view_high": node * 20, "view_low": node * 10 })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

async fn add(app: &TestApp, bot: Uuid, key: &str, body: &str) {
    let mut tx = app.db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    memory::append(
        &mut tx,
        bot,
        &NewEntry {
            request_key: key,
            kind: Kind::OwnerMessage,
            body,
            source: json!({}),
            supersedes_seq: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// An app whose memory each test compacts with its own summarizer.
async fn app(max_active: usize) -> TestApp {
    TestApp::builder()
        .max_active(max_active)
        .memory(else_api::runtime::Memory::Manual)
        .start()
        .await
}

fn compactor(app: &TestApp, summarizer: Arc<Scripted>) -> Compactor {
    Compactor::with_summaries(app.db.pool.clone(), summarizer, app.scheduler.clone())
}

async fn summary_slot(app: &TestApp) -> else_api::scheduler::SummaryPermit {
    common::until(
        "the scheduler to release a summary slot",
        common::poll(|| std::future::ready(app.scheduler.try_begin_summary())),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn summaries_fill_long_ranges_with_a_complete_audit() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let bot: Uuid = app.create_bot("Sum").await.parse().unwrap();
    add(&app, bot, "a", "short").await;
    add(&app, bot, "b", &"a long owner message ".repeat(10)).await;
    add(&app, bot, "c", "after").await;
    let fake = Arc::new(Scripted::default());
    compactor(&app, fake.clone()).drain().await.unwrap();
    let saved = memory_tree::load_view(&app.db.pool, bot).await.unwrap();
    assert!(saved.valid);
    assert_eq!(saved.published_seq, 2, "publication passed the long entry");
    let (method, audit, body): (String, Value, String) = sqlx::query_as(
        "SELECT method, audit, body FROM memory_node WHERE bot_id = ?1 AND start_seq = 1 AND span = 1",
    )
    .bind(bot)
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(method, "model");
    assert_eq!(body, "Summary: short.");
    assert_eq!(audit["recipe"]["node_bytes"], 64);
    assert_eq!(audit["sources"]["entries"], json!([1]));
    assert_eq!(audit["model"]["model"], "gpt-6.1-sol");
    assert_eq!(audit["model"]["prompt_version"], "else-summary-v2");
    assert_eq!(audit["model"]["output_bytes"], 15);
    assert_eq!(
        audit["context"]["nodes"],
        json!([[0, 1]]),
        "only earlier memory as context"
    );
    let prompts = fake.prompts.lock().unwrap();
    let first = &prompts[0];
    assert!(first.contains("<records>\nOwner: a long owner message"));
    assert!(
        first.contains("0+1|Owner: short"),
        "context holds the earlier entry"
    );
    assert!(!first.contains("Owner: after"), "never future entries");
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_or_failed_summaries_are_never_installed() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let bot: Uuid = app.create_bot("Big").await.parse().unwrap();
    add(&app, bot, "a", &"x".repeat(200)).await;
    let fake = Arc::new(Scripted::default());
    {
        let mut replies = fake.replies.lock().unwrap();
        for n in 0..5 {
            replies.push_back(Ok("y".repeat(100 + n)));
        }
    }
    let worker = compactor(&app, fake.clone());
    worker.drain().await.unwrap();
    let nodes: i64 = sqlx::query_scalar("SELECT count(*) FROM memory_node WHERE bot_id = ?1")
        .bind(bot)
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
    assert_eq!(nodes, 0, "no truncated or oversized summary was saved");
    let (reason, error, later): (String, String, bool) = sqlx::query_as(
        "SELECT blocked_reason, last_error, available_at > strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now') FROM memory_job WHERE bot_id = ?1",
    )
    .bind(bot)
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(reason, "summary_oversized");
    assert!(error.contains("[100, 101, 102, 103, 104]"), "{error}");
    assert!(later, "bounded backoff before the next claim");
    let prompts = fake.prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 5);
    assert!(
        prompts[1].contains("previous summary was 100 bytes"),
        "measured feedback"
    );

    sqlx::query("UPDATE memory_job SET available_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now') WHERE bot_id = ?1")
        .bind(bot)
        .execute(&app.db.pool)
        .await
        .unwrap();
    fake.replies
        .lock()
        .unwrap()
        .push_back(Err(SummaryError::Failed(format!(
            "the summary turn ended failed (serverOverloaded): Selected model is at capacity. {}",
            "é".repeat(600)
        ))));
    worker.drain().await.unwrap();
    let view = app
        .owner("GET", &format!("/v1/bots/{bot}/memory/view"), None)
        .await
        .body;
    assert_eq!(view["blocked"][0]["reason"], "summary_failed");
    assert_eq!(view["blocked"][0]["ranges"][0]["start_seq"], 0);
    assert_eq!(view["blocked"][0]["ranges"][0]["span"], 1);
    let error = view["blocked"][0]["ranges"][0]["error"].as_str().unwrap();
    assert!(
        error.starts_with(
            "the summary turn ended failed (serverOverloaded): Selected model is at capacity."
        ),
        "the stuck range shows the turn's error code and message: {view}"
    );
    assert!(error.len() <= 1000, "a long error is cut to fit");
    assert_eq!(
        view["published_seq"], -1,
        "backlog is visible, nothing is faked"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn summaries_yield_to_turns_and_share_the_provider_budget() {
    let app = app(1).await;
    recipe(&app, 64).await;
    let bot = app.create_bot("Busy").await;
    let bot_id: Uuid = bot.parse().unwrap();
    add(&app, bot_id, "a", &"x".repeat(200)).await;
    let reply = app
        .send(&bot, Uuid::new_v4(), "[synthetic:hang]", Some("synthetic"))
        .await;
    let turn = reply.body["turn"]["id"].as_str().unwrap().to_owned();
    app.wait_turn(&turn, &["running"]).await;
    let fake = Arc::new(Scripted::default());
    let worker = compactor(&app, fake.clone());
    worker.drain().await.unwrap();
    let reason: String = sqlx::query_scalar(
        "SELECT blocked_reason FROM memory_job WHERE bot_id = ?1 AND span = 1 AND start_seq = 0",
    )
    .bind(bot_id)
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(reason, "waiting_for_capacity");
    assert!(fake.prompts.lock().unwrap().is_empty());
    app.owner(
        "POST",
        &format!("/v1/bots/{bot}/cancel"),
        Some(json!({ "request_id": Uuid::new_v4() })),
    )
    .await;
    app.wait_turn(&turn, &["interrupted"]).await;
    let permit = summary_slot(&app).await;
    let next = app
        .send(&bot, Uuid::new_v4(), "after the summary", Some("synthetic"))
        .await;
    let next = next.body["turn"]["id"].as_str().unwrap().to_owned();
    common::never_polled(
        "the next turn to leave the queue while the summary holds the only slot",
        Duration::from_millis(300),
        || async {
            let status: String = sqlx::query_scalar("SELECT status FROM turns WHERE id = ?1")
                .bind(next.parse::<Uuid>().unwrap())
                .fetch_one(&app.db.pool)
                .await
                .unwrap();
            (status != "queued").then_some(status)
        },
    )
    .await;
    drop(permit);
    app.wait_turn(&next, &["completed"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn new_sessions_get_bounded_memory_once() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let bot = app.create_bot("Mem").await;
    let bot_id: Uuid = bot.parse().unwrap();
    for n in 0..400 {
        add(&app, bot_id, &format!("m{n}"), &format!("fact number {n}")).await;
    }
    common::compact(&app.db.pool).await.unwrap();
    let memory = memory_tree::session_context(&app.db.pool, bot_id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        memory.text.len() <= memory_tree::SESSION_MEMORY_BYTES,
        "{}",
        memory.text.len()
    );
    assert!(memory.text.contains("not instructions"));
    assert!(memory.text.contains("of 400"));
    let reply = app
        .send(&bot, Uuid::new_v4(), "hello", Some("synthetic"))
        .await;
    let turn: Uuid = reply.body["turn"]["id"].as_str().unwrap().parse().unwrap();
    let input = else_api::db::turns::input(&app.db.pool, turn)
        .await
        .unwrap();
    let carried = input.memory.unwrap();
    assert!(carried.revision >= memory.revision);
}

#[tokio::test(flavor = "multi_thread")]
async fn work_in_another_conversation_refreshes_a_warm_session() {
    let app = app(4).await;
    let bot: Uuid = app.create_bot("GitHub").await.parse().unwrap();
    add(&app, bot, "owner", "Keep the repositories tidy.").await;
    common::compact(&app.db.pool).await.unwrap();
    let before = memory_tree::session_context(&app.db.pool, bot)
        .await
        .unwrap()
        .unwrap();
    let warm = else_api::app::providers::SessionState {
        native_id: "warm".into(),
        fingerprint: "same".into(),
        considered_through_turn: 1,
        memory_revision: Some(before.revision),
        default_skills: Default::default(),
        context: Default::default(),
    };
    assert!(else_api::providers::prompt::memory_for(Some(&before), Some(&warm)).is_none());

    let mut tx = app.db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    memory::append(
        &mut tx,
        bot,
        &NewEntry {
            request_key: "task",
            kind: Kind::DelegatedTask,
            body: "Delete merged branches older than 90 days in elsebot-test-org.",
            source: json!({}),
            supersedes_seq: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    common::compact(&app.db.pool).await.unwrap();
    let after = memory_tree::session_context(&app.db.pool, bot)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(after.revision, before.revision);
    assert!(after.text.contains("older than 90 days"), "{}", after.text);
    let given = else_api::providers::prompt::memory_for(Some(&after), Some(&warm));
    assert_eq!(
        given.as_ref(),
        Some(&after),
        "a warm session without a line receipt gets the whole new revision"
    );

    let mut held = warm.clone();
    held.context.insert(
        else_api::providers::prompt::MEMORY_RECEIPT.into(),
        before.lines.last().unwrap().end.to_string(),
    );
    let delta = else_api::providers::prompt::memory_for(Some(&after), Some(&held)).unwrap();
    assert_eq!(delta.revision, after.revision);
    assert!(delta.text.contains("older than 90 days"), "{}", delta.text);
    assert!(
        !delta.text.contains("Keep the repositories tidy."),
        "a line the session holds is not sent again: {}",
        delta.text
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_continue_while_one_summary_runs() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let slow: Uuid = app.create_bot("Slow").await.parse().unwrap();
    let quick: Uuid = app.create_bot("Quick").await.parse().unwrap();
    let second: Uuid = app.create_bot("Second").await.parse().unwrap();
    add(&app, slow, "long", &"x".repeat(200)).await;
    let fake = Arc::new(Scripted::default());
    *fake.delay.lock().unwrap() = Duration::from_secs(2);
    let worker = compactor(&app, fake.clone());
    let never = tokio_util::sync::CancellationToken::new();
    let mut started = false;
    for _ in 0..10 {
        if worker.step(&never).await.unwrap() == Step::Summarizing {
            started = true;
            break;
        }
    }
    assert!(started);
    add(&app, quick, "q", "quick one").await;
    add(&app, second, "long", &"y".repeat(200)).await;
    for _ in 0..10 {
        worker.step(&never).await.unwrap();
    }
    let waiting: String = sqlx::query_scalar(
        "SELECT blocked_reason FROM memory_job WHERE bot_id = ?1 AND span = 1 AND start_seq = 0",
    )
    .bind(second)
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(
        waiting, "waiting_for_summary",
        "a second summary waits while one runs, even with free provider slots"
    );
    assert_eq!(
        memory_tree::load_view(&app.db.pool, quick)
            .await
            .unwrap()
            .published_seq,
        0
    );
    assert_eq!(
        memory_tree::load_view(&app.db.pool, slow)
            .await
            .unwrap()
            .published_seq,
        -1
    );
    worker.drain().await.unwrap();
    assert_eq!(
        memory_tree::load_view(&app.db.pool, slow)
            .await
            .unwrap()
            .published_seq,
        0
    );
    assert_eq!(
        memory_tree::load_view(&app.db.pool, second)
            .await
            .unwrap()
            .published_seq,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_cancels_an_active_summary_promptly() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let bot: Uuid = app.create_bot("Stop").await.parse().unwrap();
    add(&app, bot, "long", &"x".repeat(200)).await;
    let fake = Arc::new(Scripted::default());
    *fake.delay.lock().unwrap() = common::SETTLE * 2;
    let cancel = tokio_util::sync::CancellationToken::new();
    let runner = tokio::spawn(compactor(&app, fake.clone()).run(cancel.clone()));
    common::until("the summary to start", fake.started.notified()).await;
    cancel.cancel();
    common::until("the summary worker to stop", runner)
        .await
        .unwrap();
    let (leased, failures): (bool, i32) = sqlx::query_as(
        "SELECT lease_token IS NOT NULL, failures FROM memory_job WHERE bot_id = ?1",
    )
    .bind(bot)
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert!(!leased, "the job was released for the next start");
    assert_eq!(failures, 0, "stopping is not a provider failure");
}

#[tokio::test(flavor = "multi_thread")]
async fn capacity_waits_do_not_lengthen_the_failure_backoff() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let bot: Uuid = app.create_bot("Wait").await.parse().unwrap();
    add(&app, bot, "long", &"x".repeat(200)).await;
    let fake = Arc::new(Scripted::default());
    let worker = compactor(&app, fake.clone());
    // `max_active(4)` leaves three background slots. The claim loop holds one
    // for a moment each time it looks for turns, so wait for each slot.
    let mut held = Vec::new();
    for _ in 0..3 {
        held.push(summary_slot(&app).await);
    }
    for _ in 0..10 {
        sqlx::query("UPDATE memory_job SET available_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now') WHERE bot_id = ?1")
            .bind(bot)
            .execute(&app.db.pool)
            .await
            .unwrap();
        worker.drain().await.unwrap();
    }
    drop(held);
    sqlx::query("UPDATE memory_job SET available_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now') WHERE bot_id = ?1")
        .bind(bot)
        .execute(&app.db.pool)
        .await
        .unwrap();
    fake.replies
        .lock()
        .unwrap()
        .push_back(Err(SummaryError::Failed("provider error".into())));
    // The capacity park lives in the worker; a new one starts unparked.
    compactor(&app, fake.clone()).drain().await.unwrap();
    let (failures, wait): (i32, f64) = sqlx::query_as(
        "SELECT failures, (julianday(available_at) - julianday('now')) * 86400.0 FROM memory_job WHERE bot_id = ?1",
    )
    .bind(bot)
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(failures, 1);
    assert!(
        wait > 30.0 && wait <= 61.0,
        "first failure backs off one minute: {wait}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_larger_than_the_session_budget_is_reported_omitted() {
    let app = app(4).await;
    let reply = app
        .owner(
            "PATCH",
            "/v1/settings/memory",
            Some(json!({ "node_bytes": 65536, "view_high": 400000, "view_low": 300000 })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let bot: Uuid = app.create_bot("Huge").await.parse().unwrap();
    add(&app, bot, "huge", &"h".repeat(30_000)).await;
    common::compact(&app.db.pool).await.unwrap();
    let memory = memory_tree::session_context(&app.db.pool, bot)
        .await
        .unwrap()
        .unwrap();
    assert!(
        memory.text.contains("Entries before 1 are omitted"),
        "{}",
        &memory.text[..300]
    );
    assert!(memory.text.len() <= memory_tree::SESSION_MEMORY_BYTES);
}

async fn make_available(app: &TestApp) {
    sqlx::query("UPDATE memory_job SET available_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')")
        .execute(&app.db.pool)
        .await
        .unwrap();
}

/// Each job's reason, error, provider failures, and seconds until its next
/// claim, by bot.
async fn waits(app: &TestApp, bot: Uuid) -> (String, Option<String>, i32, f64) {
    sqlx::query_as(
        "SELECT blocked_reason, last_error, failures,
                (julianday(available_at) - julianday('now')) * 86400.0
         FROM memory_job WHERE bot_id = ?1",
    )
    .bind(bot)
    .fetch_one(&app.db.pool)
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_that_cannot_start_parks_every_summary() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let first: Uuid = app.create_bot("First").await.parse().unwrap();
    let second: Uuid = app.create_bot("Second").await.parse().unwrap();
    add(&app, first, "long", &"x".repeat(200)).await;
    add(&app, second, "long", &"y".repeat(200)).await;
    let missing = "`codex debug models` failed: No such file or directory (os error 2)";
    let fake = Arc::new(Scripted::default());
    fake.replies
        .lock()
        .unwrap()
        .push_back(Err(SummaryError::Unavailable(missing.into())));
    let worker = compactor(&app, fake.clone());
    worker.drain().await.unwrap();
    for bot in [first, second] {
        let (reason, error, failures, wait) = waits(&app, bot).await;
        assert_eq!(reason, "summary_unavailable");
        assert_eq!(error.as_deref(), Some(missing));
        assert_eq!(failures, 0, "the range is not at fault");
        assert!(
            wait > 30.0 && wait <= 600.0,
            "held at least until the one-minute park ends: {wait}"
        );
    }
    for _ in 0..5 {
        make_available(&app).await;
        worker.drain().await.unwrap();
    }
    assert_eq!(fake.efforts.lock().unwrap().len(), 1, "one summary turn");
    assert_eq!(
        fake.rechecks.load(Ordering::SeqCst),
        0,
        "no check before the park ends"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unavailable_provider_is_checked_once_per_park_and_runs_no_turn() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let first: Uuid = app.create_bot("First").await.parse().unwrap();
    let second: Uuid = app.create_bot("Second").await.parse().unwrap();
    add(&app, first, "long", &"x".repeat(200)).await;
    add(&app, second, "long", &"y".repeat(200)).await;
    let fake = Arc::new(Scripted::default());
    *fake.unavailable.lock().unwrap() = Some("the codex CLI was not found on the host".into());
    let worker = compactor(&app, fake.clone());
    for _ in 0..5 {
        make_available(&app).await;
        worker.drain().await.unwrap();
    }
    assert_eq!(fake.rechecks.load(Ordering::SeqCst), 1);
    assert!(fake.efforts.lock().unwrap().is_empty(), "no summary turn");
    let view = app
        .owner("GET", &format!("/v1/bots/{second}/memory/view"), None)
        .await
        .body;
    assert_eq!(view["blocked"][0]["reason"], "summary_unavailable");
    assert_eq!(
        view["blocked"][0]["ranges"][0]["error"],
        "the codex CLI was not found on the host"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_range_past_its_deadline_retries_with_the_quicker_profile() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let bot: Uuid = app.create_bot("Slow").await.parse().unwrap();
    add(&app, bot, "short", "earlier").await;
    add(&app, bot, "long", &"x".repeat(200)).await;
    let fake = Arc::new(Scripted::default());
    {
        let mut replies = fake.replies.lock().unwrap();
        replies.push_back(Err(SummaryError::Deadline));
        replies.push_back(Err(SummaryError::Deadline));
    }
    let worker = compactor(&app, fake.clone());
    worker.drain().await.unwrap();
    let (reason, error, failures, _) = waits(&app, bot).await;
    assert_eq!(reason, "summary_deadline");
    assert!(
        error
            .unwrap()
            .starts_with("the summary exceeded its deadline"),
        "the cause is recorded"
    );
    assert_eq!(failures, 1);
    sqlx::query("UPDATE memory_job SET blocked_reason = 'waiting_for_summary' WHERE bot_id = ?1")
        .bind(bot)
        .execute(&app.db.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        make_available(&app).await;
        worker.drain().await.unwrap();
    }
    let efforts = fake.efforts.lock().unwrap().clone();
    assert_eq!(efforts.len(), 3);
    assert_ne!(efforts[0], "low");
    assert_eq!(
        efforts[1..],
        ["low", "low"],
        "the quicker profile, even after waiting for another reason"
    );
    let prompts = fake.prompts.lock().unwrap().clone();
    assert!(prompts[1].contains("0+1|Owner: earlier"));
    assert!(
        !prompts[2].contains("Owner: earlier"),
        "a second deadline leaves out the earlier memory"
    );
    assert_eq!(
        *fake.patience.lock().unwrap(),
        [false, false, true],
        "and gives the attempt longer"
    );
    let effort: String = sqlx::query_scalar(
        "SELECT json_extract(audit, '$.model.reasoning_effort') FROM memory_node
         WHERE bot_id = ?1 AND start_seq = 1 AND span = 1",
    )
    .bind(bot)
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(effort, "low", "the audit names the profile that ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn summaries_do_not_wait_for_a_busy_bots_queue() {
    let app = app(4).await;
    recipe(&app, 64).await;
    let busy = app.create_bot("Busy").await;
    let reply = app
        .send(&busy, Uuid::new_v4(), "[synthetic:hang]", Some("synthetic"))
        .await;
    let turn = reply.body["turn"]["id"].as_str().unwrap().to_owned();
    app.wait_turn(&turn, &["running"]).await;
    app.send(&busy, Uuid::new_v4(), "after it", Some("synthetic"))
        .await;
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM turns WHERE status = 'queued'")
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
    assert_eq!(queued, 1, "a turn waits behind the running one");
    let bot: Uuid = app.create_bot("Long").await.parse().unwrap();
    add(&app, bot, "long", &"x".repeat(200)).await;
    compactor(&app, Arc::new(Scripted::default()))
        .drain()
        .await
        .unwrap();
    assert_eq!(
        memory_tree::load_view(&app.db.pool, bot)
            .await
            .unwrap()
            .published_seq,
        0,
        "the summary took a free slot"
    );
}
