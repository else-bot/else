use crate::common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use common::guest::Guest;
use common::recorder::{GATE, Harness, harness, tool};
use common::{TestApp, TestDb};
use else_api::computers::{ComputerConfig, ComputerManager};
use serde_json::{Value, json};
use uuid::Uuid;

const PROMPT: &str = "Qualify each new lead and report the good ones.";
const YEARLY: &str = "0 9 1 1 *";

struct Setup {
    h: Harness,
    guest: Arc<Guest>,
    manager: Arc<ComputerManager>,
    bot: String,
    routine: Uuid,
}

async fn setup(check: &str) -> Setup {
    setup_with(check, None).await
}

const TOKEN: &str = "crm-7f3a9c21-token";

/// A routine whose check gets the Vault entry `crm`, saved first, when
/// `secrets` is set.
async fn setup_with(check: &str, secrets: Option<Value>) -> Setup {
    setup_full(check, PROMPT, secrets).await
}

async fn setup_full(check: &str, prompt: &str, secrets: Option<Value>) -> Setup {
    setup_on(Guest::new(), check, prompt, secrets).await
}

async fn setup_on(guest: Guest, check: &str, prompt: &str, secrets: Option<Value>) -> Setup {
    let db = Arc::new(TestDb::migrated().await);
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let guest = Arc::new(guest);
    let key = Arc::new(else_api::credentials::SecretKey::parse(common::SECRET_KEY).unwrap());
    let manager = Arc::new(
        ComputerManager::new(
            db.pool.clone(),
            guest.clone(),
            ComputerConfig {
                idle_after: Duration::from_secs(3600),
                ..ComputerConfig::default()
            },
        )
        .with_secret_key(key),
    );
    manager.reconcile_startup().await.unwrap();
    let h = harness(TestApp::builder().db(db).computers(manager.clone())).await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    if secrets.is_some() {
        let saved = app
            .owner(
                "PUT",
                "/v1/task-secrets/crm",
                Some(json!({ "env": { "CRM_TOKEN": TOKEN } })),
            )
            .await;
        assert!(saved.status.is_success(), "{}", saved.body);
    }
    let (turn, token) = h
        .running(&bot, &format!("{GATE} Watch for new leads every morning."))
        .await;
    let mut args = json!({ "name": "Leads", "prompt": prompt, "check": check, "cron": YEARLY,
                           "timezone": "UTC", "active_hours": "always" });
    if let Some(secrets) = secrets {
        args["check_secrets"] = secrets;
    }
    let created = tool(app, &token, "routine_create", args).await;
    created.ok();
    assert_eq!(created.result["routine"]["check"], check);
    let routine = created.result["routine"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    h.release(turn).await;
    app.wait_turn(turn, &["completed"]).await;
    Setup {
        h,
        guest,
        manager,
        bot,
        routine,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
struct Run {
    id: Uuid,
    turn_id: Option<Uuid>,
    skip_reason: Option<String>,
    check_job_id: Option<Uuid>,
}

async fn runs(app: &TestApp, routine: Uuid) -> Vec<Run> {
    sqlx::query_as(
        "SELECT id, turn_id, skip_reason, check_job_id FROM routine_runs
         WHERE routine_id = ?1 ORDER BY due_at",
    )
    .bind(routine)
    .fetch_all(&app.db.pool)
    .await
    .unwrap()
}

async fn make_due(app: &TestApp, routine: Uuid) {
    let due = (Utc::now() - chrono::Duration::seconds(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, false);
    sqlx::query("UPDATE routines SET next_due_at = ?2 WHERE id = ?1")
        .bind(routine)
        .bind(due)
        .execute(&app.db.pool)
        .await
        .unwrap();
    app.scheduler.wake();
}

async fn checking(s: &Setup) -> (Uuid, Uuid) {
    make_due(&s.h.app, s.routine).await;
    let run = common::until(
        "admitted the run",
        common::poll(|| async { runs(&s.h.app, s.routine).await.into_iter().last() }),
    )
    .await;
    assert_eq!((run.turn_id, run.skip_reason.as_deref()), (None, None));
    let job = run.check_job_id.expect("the run has its check job");
    common::until(
        "launched the check",
        common::poll(|| async {
            let status: String = sqlx::query_scalar("SELECT status FROM guest_jobs WHERE id = ?1")
                .bind(job)
                .fetch_one(&s.h.app.db.pool)
                .await
                .unwrap();
            (status == "running").then_some(())
        }),
    )
    .await;
    let shown = last_run(&s.h.app, &s.bot).await;
    assert_eq!(
        (&shown["status"], &shown["check"]),
        (&json!("checking"), &json!({ "outcome": "running" }))
    );
    (run.id, job)
}

async fn check_ends(s: &Setup, job: Uuid, probe: &str) {
    s.guest.report(probe);
    s.manager.job(s.bot.parse().unwrap(), job).await.unwrap();
    s.h.app.scheduler.wake();
}

async fn settled(app: &TestApp, run: Uuid) -> Run {
    common::until(
        "settled the run",
        common::poll(|| async {
            let row: Run = sqlx::query_as(
                "SELECT id, turn_id, skip_reason, check_job_id FROM routine_runs WHERE id = ?1",
            )
            .bind(run)
            .fetch_one(&app.db.pool)
            .await
            .unwrap();
            (row.turn_id.is_some() || row.skip_reason.is_some()).then_some(row)
        }),
    )
    .await
}

async fn last_run(app: &TestApp, bot: &str) -> Value {
    let reply = app
        .owner("GET", &format!("/v1/bots/{bot}/routines"), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body["routines"][0]["last_run"].clone()
}

/// The routine's runs as the owner reads them, newest first.
async fn recent_runs(s: &Setup) -> Vec<Value> {
    let reply =
        s.h.app
            .owner("GET", &runs_path(&s.bot, s.routine), None)
            .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body["runs"].as_array().unwrap().clone()
}

fn runs_path(bot: &str, routine: Uuid) -> String {
    format!("/v1/bots/{bot}/routines/{routine}/runs")
}

/// One run as the owner reads it.
async fn shown_run(s: &Setup, run: Uuid) -> Value {
    let due: DateTime<Utc> = sqlx::query_scalar("SELECT due_at FROM routine_runs WHERE id = ?1")
        .bind(run)
        .fetch_one(&s.h.app.db.pool)
        .await
        .unwrap();
    recent_runs(s)
        .await
        .into_iter()
        .find(|shown| shown["due_at"].as_str().and_then(|at| at.parse().ok()) == Some(due))
        .expect("the run is listed")
}

/// What a run cost: tokens in and out, and tool calls.
fn cost(run: &Value) -> (Option<i64>, Option<i64>, Option<i64>) {
    (
        run["input_tokens"].as_i64(),
        run["output_tokens"].as_i64(),
        run["tool_calls"].as_i64(),
    )
}

async fn task_text(app: &TestApp, turn: Uuid) -> String {
    sqlx::query_scalar("SELECT text FROM items WHERE turn_id = ?1 AND kind = 'routine'")
        .bind(turn)
        .fetch_one(&app.db.pool)
        .await
        .unwrap()
}

async fn bot_turns(app: &TestApp, bot: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM turns WHERE bot_id = ?1")
        .bind(bot.parse::<Uuid>().unwrap())
        .fetch_one(&app.db.pool)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_that_prints_nothing_skips_the_run_without_waking_the_model() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;
    let command: String = sqlx::query_scalar("SELECT command FROM guest_jobs WHERE id = ?1")
        .bind(job)
        .fetch_one(&s.h.app.db.pool)
        .await
        .unwrap();
    assert_eq!(command, "./new-leads.sh");

    check_ends(&s, job, "done 0\n").await;
    let run = settled(&s.h.app, run).await;
    assert_eq!(run.skip_reason.as_deref(), Some("nothing_new"));
    assert_eq!(run.turn_id, None, "no turn, so no provider call");
    assert_eq!(
        bot_turns(&s.h.app, &s.bot).await,
        1,
        "only the owner's turn"
    );
    let shown = last_run(&s.h.app, &s.bot).await;
    assert_eq!(
        (shown["status"].as_str(), shown["skip_reason"].as_str()),
        (Some("skipped"), Some("nothing_new"))
    );
    assert_eq!(shown["check"]["outcome"], "nothing_new");
    assert!(
        shown["check"]["duration_ms"]
            .as_i64()
            .is_some_and(|ms| ms >= 0),
        "{shown}"
    );
    let recent = recent_runs(&s).await;
    assert_eq!(recent.len(), 1, "{recent:?}");
    assert_eq!(
        (
            recent[0]["status"].as_str(),
            recent[0]["check"]["outcome"].as_str()
        ),
        (Some("skipped"), Some("nothing_new"))
    );
    assert_eq!(
        cost(&recent[0]),
        (Some(0), Some(0), Some(0)),
        "a skipped run costs nothing"
    );
    assert!(
        recent[0]["duration_ms"].as_i64().is_some(),
        "the check's time counts: {recent:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_update_carries_only_the_last_run_and_the_owner_reads_the_rest() {
    let s = setup("./new-leads.sh").await;
    let (first, job) = checking(&s).await;
    check_ends(&s, job, "done 0\n").await;
    settled(&s.h.app, first).await;
    make_due(&s.h.app, s.routine).await;
    let second = common::until(
        "admitted the second run",
        common::poll(|| async {
            let all = runs(&s.h.app, s.routine).await;
            (all.len() == 2).then(|| all[1].clone())
        }),
    )
    .await;
    check_ends(&s, second.check_job_id.unwrap(), "done 0\n").await;
    settled(&s.h.app, second.id).await;

    let due: Vec<DateTime<Utc>> =
        sqlx::query_scalar("SELECT due_at FROM routine_runs WHERE routine_id = ?1 ORDER BY due_at")
            .bind(s.routine)
            .fetch_all(&s.h.app.db.pool)
            .await
            .unwrap();
    let [first_due, second_due] = [0, 1].map(|i| json!(due[i]).to_string());
    let update: String = sqlx::query_scalar(
        "SELECT data FROM bot_events WHERE bot_id = ?1 AND kind = 'bot.updated'
         ORDER BY seq DESC LIMIT 1",
    )
    .bind(s.bot.parse::<Uuid>().unwrap())
    .fetch_one(&s.h.app.db.pool)
    .await
    .unwrap();
    assert!(update.contains(&second_due), "{update}");
    assert!(
        !update.contains(first_due.as_str()),
        "an earlier run: {update}"
    );
    assert_eq!(recent_runs(&s).await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_reads_a_current_routines_runs() {
    let s = setup("./new-leads.sh").await;
    let path = runs_path(&s.bot, s.routine);
    let (turn, token) = s.h.running(&s.bot, GATE).await;
    let bot = s.h.app.call("GET", &path, None, Some(&token)).await;
    assert_eq!(bot.status, StatusCode::FORBIDDEN, "the bot's own token");
    s.h.release(turn).await;
    let other = s.h.app.create_bot("Echo").await;
    let elsewhere =
        s.h.app
            .owner("GET", &runs_path(&other, s.routine), None)
            .await;
    assert_eq!(
        elsewhere.status,
        StatusCode::NOT_FOUND,
        "another bot's routine"
    );
    let deleted =
        s.h.app
            .owner(
                "DELETE",
                &format!("/v1/bots/{}/routines/{}", s.bot, s.routine),
                None,
            )
            .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    let gone = s.h.app.owner("GET", &path, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND, "a deleted routine");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_woken_run_records_its_check_tokens_tool_calls_and_duration() {
    let s = setup_full(
        "./new-leads.sh",
        &format!("{PROMPT} [synthetic:usage]"),
        None,
    )
    .await;
    let (run, job) = checking(&s).await;
    let recent = recent_runs(&s).await;
    assert_eq!(
        (
            recent[0]["check"]["outcome"].as_str(),
            recent[0]["duration_ms"].as_i64()
        ),
        (Some("running"), None),
        "a run still checking has no duration yet"
    );

    check_ends(&s, job, "done 0\n2 new leads\n").await;
    let turn = settled(&s.h.app, run).await.turn_id.unwrap();
    s.h.app.wait_turn(turn, &["completed"]).await;
    let recent = recent_runs(&s).await;
    assert_eq!(
        (
            recent[0]["status"].as_str(),
            recent[0]["check"]["outcome"].as_str()
        ),
        (Some("completed"), Some("found"))
    );
    assert_eq!(cost(&recent[0]), (Some(2000), Some(30), Some(2)));
    assert!(recent[0]["duration_ms"].as_i64().is_some(), "{recent:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_run_shows_its_failed_check_time_and_no_reported_tokens() {
    let s = setup_full(
        "./new-leads.sh",
        &format!("{PROMPT} [synthetic:fail]"),
        None,
    )
    .await;
    let (run, job) = checking(&s).await;

    check_ends(&s, job, "done 6\ncurl: (6) Could not resolve host\n").await;
    let turn = settled(&s.h.app, run).await.turn_id.unwrap();
    s.h.app.wait_turn(turn, &["failed"]).await;
    let shown = shown_run(&s, run).await;
    assert_eq!(
        (shown["status"].as_str(), shown["check"]["outcome"].as_str()),
        (Some("failed"), Some("failed"))
    );
    assert_eq!(
        cost(&shown),
        (None, None, Some(0)),
        "the provider reported no tokens and called no tool"
    );
    assert!(shown["duration_ms"].as_i64().is_some(), "{shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_with_output_starts_the_turn_with_it() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;

    check_ends(&s, job, "done 0\n2 new leads: ACME, Globex\n").await;
    let run = settled(&s.h.app, run).await;
    assert_eq!(run.skip_reason, None);
    let turn = run.turn_id.expect("the check's output wakes the model");
    let text = task_text(&s.h.app, turn).await;
    assert!(text.starts_with(PROMPT), "{text}");
    assert!(text.contains("2 new leads: ACME, Globex"), "{text}");
    let revision: Option<i64> =
        sqlx::query_scalar("SELECT prompt_revision FROM routine_runs WHERE id = ?1")
            .bind(run.id)
            .fetch_one(&s.h.app.db.pool)
            .await
            .unwrap();
    assert_eq!(revision, Some(1), "the turn runs the current prompt");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_check_wakes_the_run_with_its_failure_never_nothing_new() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;

    check_ends(&s, job, "done 6\ncurl: (6) Could not resolve host\n").await;
    let run = settled(&s.h.app, run).await;
    let turn = run.turn_id.expect("a failed check wakes the model");
    let text = task_text(&s.h.app, turn).await;
    assert!(text.contains("failed with exit code 6"), "{text}");
    assert!(text.contains("Could not resolve host"), "{text}");
    let shown = last_run(&s.h.app, &s.bot).await;
    assert_eq!(
        (&shown["check"]["outcome"], &shown["check"]["exit_code"]),
        (&json!("failed"), &json!(6)),
        "{shown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_check_wakes_the_run_and_a_due_occurrence_meanwhile_overlaps() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;

    make_due(&s.h.app, s.routine).await;
    let overlap = common::until(
        "skipped the next occurrence",
        common::poll(|| async {
            let all = runs(&s.h.app, s.routine).await;
            (all.len() == 2).then(|| all[1].clone())
        }),
    )
    .await;
    assert_eq!(
        (overlap.skip_reason.as_deref(), overlap.check_job_id),
        (Some("overlap"), None),
        "a second check never starts while one runs"
    );

    s.manager
        .cancel_job(s.bot.parse().unwrap(), job)
        .await
        .unwrap();
    s.h.app.scheduler.wake();
    let run = settled(&s.h.app, run).await;
    let turn = run
        .turn_id
        .expect("a check cancelled outside Stop wakes the run");
    let text = task_text(&s.h.app, turn).await;
    assert!(text.contains("stopped before it finished"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn below_the_host_disk_reserve_a_check_is_skipped_without_waking_the_run() {
    let s = setup("./new-leads.sh").await;
    s.guest.host(30, 400);
    make_due(&s.h.app, s.routine).await;
    let run = common::until(
        "admitted the run",
        common::poll(|| async { runs(&s.h.app, s.routine).await.into_iter().last() }),
    )
    .await;
    let run = settled(&s.h.app, run.id).await;
    assert_eq!(
        (run.skip_reason.as_deref(), run.turn_id),
        (Some("check_unavailable"), None)
    );
    let error: String = sqlx::query_scalar("SELECT error FROM guest_jobs WHERE id = ?1")
        .bind(run.check_job_id.unwrap())
        .fetch_one(&s.h.app.db.pool)
        .await
        .unwrap();
    assert!(error.starts_with("HOST_DISK_FULL: "), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_computers_a_check_is_skipped_as_unavailable_and_update_can_remove_it() {
    let s = setup("./new-leads.sh").await;
    let due: DateTime<Utc> = sqlx::query_scalar("SELECT next_due_at FROM routines WHERE id = ?1")
        .bind(s.routine)
        .fetch_one(&s.h.app.db.pool)
        .await
        .unwrap();
    let admitted =
        else_api::db::routines::admit_due(&s.h.app.db.pool, &s.h.app.state.registry, None, due, 8)
            .await
            .unwrap();
    assert_eq!((admitted.queued, admitted.checks.len()), (0, 0));
    let all = runs(&s.h.app, s.routine).await;
    assert_eq!(
        (all[0].skip_reason.as_deref(), all[0].turn_id),
        (Some("check_unavailable"), None)
    );

    let (_, token) =
        s.h.running(&s.bot, &format!("{GATE} Remove the lead check."))
            .await;
    let updated = tool(
        &s.h.app,
        &token,
        "routine_update",
        json!({ "routine_id": s.routine, "check": null }),
    )
    .await;
    updated.ok();
    assert_eq!(updated.result["routine"]["check"], Value::Null);
    assert_eq!(
        updated.result["routine"]["prompt_revision"], 2,
        "a new check is a new revision, so old grants end"
    );
    let refused = tool(
        &s.h.app,
        &token,
        "routine_update",
        json!({ "routine_id": s.routine, "check": "   " }),
    )
    .await;
    assert!(refused.error, "{}", refused.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_whose_exit_status_cannot_be_read_wakes_the_run_as_unknown() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;

    check_ends(&s, job, "done \nnew lead\n").await;
    let run = settled(&s.h.app, run).await;
    let turn = run
        .turn_id
        .expect("a check that ran with an unread exit status is unknown, not unstarted");
    let text = task_text(&s.h.app, turn).await;
    assert!(text.contains("unknown outcome"), "{text}");
    assert!(text.contains("new lead"), "{text}");
    assert_eq!(
        recent_runs(&s).await[0]["check"]["outcome"],
        "unknown",
        "neither a pass nor a failure"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_work_settles_a_checking_run_before_its_check_can_report() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;

    let stopped =
        s.h.app
            .owner(
                "POST",
                &format!("/v1/bots/{}/cancel", s.bot),
                Some(json!({ "request_id": Uuid::new_v4() })),
            )
            .await;
    assert!(stopped.status.is_success(), "{}", stopped.body);
    let row = runs(&s.h.app, s.routine).await.remove(0);
    assert_eq!(
        (row.id, row.skip_reason.as_deref(), row.turn_id),
        (run, Some("check_cancelled"), None),
        "Stop skips the run in its own transaction"
    );

    check_ends(&s, job, "done 0\n2 new leads\n").await;
    common::never_polled(
        "a check that reports after Stop changes the skipped run",
        Duration::from_secs(2),
        || async {
            let row = runs(&s.h.app, s.routine).await.remove(0);
            (row.skip_reason.as_deref() != Some("check_cancelled") || row.turn_id.is_some())
                .then_some(row)
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_routine_settles_its_checking_run_and_stops_the_check() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;

    let deleted =
        s.h.app
            .owner(
                "DELETE",
                &format!("/v1/bots/{}/routines/{}", s.bot, s.routine),
                None,
            )
            .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    let row = runs(&s.h.app, s.routine).await.remove(0);
    assert_eq!(
        (row.id, row.skip_reason.as_deref(), row.turn_id),
        (run, Some("check_cancelled"), None),
        "deletion skips the run in its own transaction"
    );
    let status: String = sqlx::query_scalar("SELECT status FROM guest_jobs WHERE id = ?1")
        .bind(job)
        .fetch_one(&s.h.app.db.pool)
        .await
        .unwrap();
    assert_ne!(status, "running", "the check job is asked to stop");

    let turns = bot_turns(&s.h.app, &s.bot).await;
    check_ends(&s, job, "done 0\n2 new leads\n").await;
    common::never_polled(
        "a deleted routine's check queues a turn",
        Duration::from_secs(2),
        || async {
            let count = bot_turns(&s.h.app, &s.bot).await;
            (count != turns).then_some(count)
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_gets_its_vault_entry_and_its_output_reaches_the_turn_masked() {
    use base64::Engine;
    let s = setup_with("./new-leads.sh", Some(json!(["crm"]))).await;
    assert_eq!(
        last_routine(&s.h.app, &s.bot).await["check_secrets"],
        json!(["crm"])
    );
    let (run, job) = checking(&s).await;
    let (args, input) = s.guest.launches().pop().expect("the check launched");
    let encoded = base64::engine::general_purpose::STANDARD.encode(TOKEN);
    assert!(
        String::from_utf8_lossy(&input).contains(&format!("CRM_TOKEN {encoded}")),
        "the check gets the entry's variable"
    );
    assert!(args.iter().all(|a| !a.contains(TOKEN)), "never an argument");

    check_ends(&s, job, &format!("done 0\nACME, fetched with {TOKEN}\n")).await;
    let run = settled(&s.h.app, run).await;
    let text = task_text(&s.h.app, run.turn_id.expect("the output wakes the run")).await;
    assert!(
        text.contains("ACME, fetched with [secret CRM_TOKEN]") && !text.contains(TOKEN),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_whose_vault_entry_was_deleted_wakes_the_run_with_why_instead_of_running() {
    let s = setup_with("./new-leads.sh", Some(json!(["crm"]))).await;
    let deleted = s.h.app.owner("DELETE", "/v1/task-secrets/crm", None).await;
    assert!(deleted.status.is_success(), "{}", deleted.body);

    make_due(&s.h.app, s.routine).await;
    let run = common::until(
        "admitted the run",
        common::poll(|| async { runs(&s.h.app, s.routine).await.into_iter().last() }),
    )
    .await;
    assert_eq!(run.check_job_id, None, "no check job starts");
    let text = task_text(&s.h.app, run.turn_id.expect("the run wakes")).await;
    assert!(text.starts_with(PROMPT), "{text}");
    assert!(
        text.contains("needs the Vault entry crm, which no longer exists"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn check_secrets_need_a_check_and_entries_that_exist() {
    let s = setup_with("./new-leads.sh", Some(json!(["crm"]))).await;
    let (_, token) =
        s.h.running(&s.bot, &format!("{GATE} Change the lead check."))
            .await;
    let update = |args: Value| {
        let mut args = args;
        args["routine_id"] = json!(s.routine);
        tool(&s.h.app, &token, "routine_update", args)
    };

    let changed = update(json!({ "check": "./leads-v2.sh" })).await;
    changed.ok();
    assert_eq!(
        (
            &changed.result["routine"]["check"],
            &changed.result["routine"]["check_secrets"]
        ),
        (&json!("./leads-v2.sh"), &json!(["crm"])),
        "a new command keeps the entries"
    );
    for (args, refusal) in [
        (
            json!({ "check_secrets": ["missing"] }),
            "names missing, which is not a Vault entry",
        ),
        (
            json!({ "check_secrets": ["provider-cursor"] }),
            "names provider-cursor, which is not a Vault entry",
        ),
        (
            json!({ "check": null, "check_secrets": ["crm"] }),
            "check_secrets needs a check",
        ),
    ] {
        let refused = update(args.clone()).await;
        assert!(
            refused.error && refused.body.to_string().contains(refusal),
            "{args}: {}",
            refused.body
        );
    }
    let removed = update(json!({ "check": null })).await;
    removed.ok();
    assert_eq!(
        (
            &removed.result["routine"]["check"],
            &removed.result["routine"].get("check_secrets")
        ),
        (&Value::Null, &None),
        "removing the check removes its entries"
    );
    let refused = update(json!({ "check_secrets": ["crm"] })).await;
    assert!(
        refused.error
            && refused
                .body
                .to_string()
                .contains("check_secrets needs a check"),
        "{}",
        refused.body
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_a_check_that_reads_new_vault_entries_tells_the_bot_to_mention_them() {
    let s = setup_with("./new-leads.sh", Some(json!(["crm"]))).await;
    let saved =
        s.h.app
            .owner(
                "PUT",
                "/v1/task-secrets/crm-backup",
                Some(json!({ "env": { "BACKUP_TOKEN": "other" } })),
            )
            .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    let (_, token) =
        s.h.running(&s.bot, &format!("{GATE} Watch deals and notes too."))
            .await;
    let create = |name: &str, secrets: Option<Value>| {
        let mut args = json!({ "name": name, "prompt": PROMPT, "check": "./scan.sh",
                               "cron": YEARLY, "timezone": "UTC", "active_hours": "always" });
        if let Some(secrets) = secrets {
            args["check_secrets"] = secrets;
        }
        tool(&s.h.app, &token, "routine_create", args)
    };
    let with = create("Deals", Some(json!(["crm"]))).await;
    with.ok();
    assert_eq!(
        with.result["next"],
        "Saved. Tell the owner the schedule and the next run time. Tell the owner that its \
         check reads the Vault entry crm each time the routine runs, and how often that is."
    );
    let without = create("Notes", None).await;
    without.ok();
    assert_eq!(
        without.result["next"],
        "Saved. Tell the owner the schedule and the next run time."
    );

    let update = |args: Value| {
        let mut args = args;
        args["routine_id"] = json!(s.routine);
        tool(&s.h.app, &token, "routine_update", args)
    };
    let added = update(json!({ "check_secrets": ["crm-backup", "crm"] })).await;
    added.ok();
    assert_eq!(
        added.result["next"],
        "Tell the owner that its check reads the Vault entries crm-backup, crm each time the \
         routine runs, and how often that is."
    );
    for args in [
        json!({ "check_secrets": ["crm", "crm-backup"] }),
        json!({ "check": "./leads-v2.sh" }),
    ] {
        let kept = update(args.clone()).await;
        kept.ok();
        assert_eq!(kept.result.get("next"), None, "{args}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retried_update_that_added_vault_entries_still_tells_the_bot_to_mention_them() {
    let s = setup_with("./new-leads.sh", Some(json!(["crm"]))).await;
    let saved =
        s.h.app
            .owner(
                "PUT",
                "/v1/task-secrets/crm-backup",
                Some(json!({ "env": { "BACKUP_TOKEN": "other" } })),
            )
            .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    let (_, token) =
        s.h.running(&s.bot, &format!("{GATE} Watch backups too."))
            .await;
    let update = |args: Value| tool(&s.h.app, &token, "routine_update", args);
    let added = json!({ "routine_id": s.routine, "check_secrets": ["crm", "crm-backup"] });
    let mention = "Tell the owner that its check reads the Vault entries crm, crm-backup each \
                   time the routine runs, and how often that is.";

    let first = update(added.clone()).await;
    first.ok();
    assert_eq!(first.result["next"], mention);
    let retried = update(added.clone()).await;
    retried.ok();
    assert_eq!(
        retried.result["next"], mention,
        "a retry returns the same result"
    );

    let reordered = update(json!({ "routine_id": s.routine,
                                   "check_secrets": ["crm-backup", "crm"] }))
    .await;
    reordered.ok();
    assert_eq!(
        reordered.result.get("next"),
        None,
        "other arguments are a new request that changed no entries"
    );

    let removed = update(json!({ "routine_id": s.routine, "check_secrets": ["crm"] })).await;
    removed.ok();
    assert_eq!(
        removed.result["next"],
        "Tell the owner that its check reads the Vault entry crm each time the routine runs, \
         and how often that is."
    );
    let again = update(added).await;
    again.ok();
    assert_eq!(again.result["next"], mention, "adding the entry back again");
}

async fn last_routine(app: &TestApp, bot: &str) -> Value {
    let reply = app
        .owner("GET", &format!("/v1/bots/{bot}/routines"), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body["routines"][0].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_whose_output_fills_its_share_points_the_turn_at_the_whole_output() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;

    let output = format!("{}LAST LEAD", "lead\n".repeat(14_000));
    check_ends(&s, job, &format!("done 0\n{output}")).await;
    let run = settled(&s.h.app, run).await;
    let text = task_text(&s.h.app, run.turn_id.expect("the output wakes the run")).await;
    assert!(
        text.contains(&format!(
            "(its end, up to 64000 bytes; the whole output is in /var/lib/elsebot/jobs/{job}/out"
        )),
        "{}",
        &text[..400]
    );
    assert!(text.ends_with("LAST LEAD"), "the turn gets the end");
    assert!(
        text.len() < PROMPT.len() + 64_400,
        "the turn gets at most the check's share: {}",
        text.len()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_may_make_mcp_calls_only_while_its_run_awaits_it() {
    use else_api::db::routines::{RunningCheck, running_checks};
    for ends in ["exit", "stop", "delete", "pause", "remove check"] {
        let s = setup("./new-leads.sh").await;
        let (run, job) = checking(&s).await;
        let listed = running_checks(&s.h.app.db.pool).await.unwrap();
        assert_eq!(
            listed,
            vec![RunningCheck {
                bot_id: s.bot.parse().unwrap(),
                conversation_id: listed[0].conversation_id,
                routine_id: s.routine,
                run_id: run,
                job_id: job,
            }]
        );
        let check = &listed[0];
        assert!(check.live(&s.h.app.db.pool).await.unwrap());

        let path = |route: &str| format!("/v1/bots/{}{route}", s.bot);
        let routine = path(&format!("/routines/{}", s.routine));
        let (method, path, body) = match ends {
            "exit" => {
                check_ends(&s, job, "done 0\n").await;
                ("", String::new(), None)
            }
            "remove check" => {
                edit_check(&s, json!({ "routine_id": s.routine, "check": null })).await;
                ("", String::new(), None)
            }
            "stop" => (
                "POST",
                path("/cancel"),
                Some(json!({ "request_id": Uuid::new_v4() })),
            ),
            "pause" => ("PATCH", routine, Some(json!({ "enabled": false }))),
            _ => ("DELETE", routine, None),
        };
        if !method.is_empty() {
            let ended = s.h.app.owner(method, &path, body).await;
            assert!(ended.status.is_success(), "{ends}: {}", ended.body);
        }
        assert!(
            !check.live(&s.h.app.db.pool).await.unwrap(),
            "after {ends}, its calls are refused"
        );
        assert_eq!(running_checks(&s.h.app.db.pool).await.unwrap(), vec![]);
        if matches!(ends, "pause" | "remove check") {
            let row = runs(&s.h.app, s.routine).await.remove(0);
            assert_eq!(
                (row.skip_reason.as_deref(), row.turn_id),
                (Some("check_cancelled"), None),
                "{ends} skips the run in its own transaction"
            );
            let status: String = sqlx::query_scalar("SELECT status FROM guest_jobs WHERE id = ?1")
                .bind(job)
                .fetch_one(&s.h.app.db.pool)
                .await
                .unwrap();
            assert_ne!(status, "running", "{ends} asks the check job to stop");
        }
    }
}

/// Change the routine's check through the bot's `routine_update` tool.
async fn edit_check(s: &Setup, args: Value) {
    let (turn, token) =
        s.h.running(&s.bot, &format!("{GATE} Edit the lead check."))
            .await;
    let updated = tool(&s.h.app, &token, "routine_update", args).await;
    updated.ok();
    s.h.release(turn).await;
    s.h.app.wait_turn(turn, &["completed"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn editing_a_routine_without_pausing_it_or_removing_its_check_keeps_its_check_running() {
    use else_api::db::routines::running_checks;
    let s = setup("./new-leads.sh").await;
    let (run, _) = checking(&s).await;

    let edited =
        s.h.app
            .owner(
                "PATCH",
                &format!("/v1/bots/{}/routines/{}", s.bot, s.routine),
                Some(json!({ "quiet": true, "enabled": true })),
            )
            .await;
    assert!(edited.status.is_success(), "{}", edited.body);
    edit_check(
        &s,
        json!({ "routine_id": s.routine, "check": "./new-leads.sh" }),
    )
    .await;
    edit_check(
        &s,
        json!({ "routine_id": s.routine, "check": "./other-leads.sh" }),
    )
    .await;
    let listed = running_checks(&s.h.app.db.pool).await.unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].run_id, run);
    assert!(listed[0].live(&s.h.app.db.pool).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_whose_vault_entries_cannot_be_read_wakes_the_run_with_why() {
    let s = setup_with("./new-leads.sh", Some(json!(["crm"]))).await;
    let saved =
        s.h.app
            .owner(
                "PUT",
                "/v1/task-secrets/crm-backup",
                Some(json!({ "env": { "CRM_TOKEN": "other" } })),
            )
            .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    let (_, token) =
        s.h.running(&s.bot, &format!("{GATE} Add the backup entry."))
            .await;
    tool(
        &s.h.app,
        &token,
        "routine_update",
        json!({ "routine_id": s.routine, "check_secrets": ["crm", "crm-backup"] }),
    )
    .await
    .ok();

    make_due(&s.h.app, s.routine).await;
    let run = common::until(
        "admitted the run",
        common::poll(|| async { runs(&s.h.app, s.routine).await.into_iter().last() }),
    )
    .await;
    let run = settled(&s.h.app, run.id).await;
    let text = task_text(&s.h.app, run.turn_id.expect("the run wakes")).await;
    assert!(
        text.contains("This routine's check did not run: its Vault entries could not be read")
            && text.contains("two secrets set CRM_TOKEN"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_run_on_request_is_told_its_check_did_not_run() {
    let s = setup("./new-leads.sh").await;
    let (turn, token) =
        s.h.running(&s.bot, &format!("{GATE} Run the lead routine now."))
            .await;
    let ran = tool(
        &s.h.app,
        &token,
        "routine_run",
        json!({ "routine_id": s.routine }),
    )
    .await;
    ran.ok();
    let run = runs(&s.h.app, s.routine).await.pop().unwrap();
    assert_eq!(run.check_job_id, None, "no check job starts");
    let text = task_text(&s.h.app, run.turn_id.expect("the run is queued")).await;
    assert_eq!(
        text,
        format!(
            "{PROMPT}\n\n---\n\nThis run started on request, without this routine's check. Run \
             the check yourself first if the task needs its output:\n\n./new-leads.sh"
        )
    );
    s.h.release(turn).await;
}

/// The check output saved for `job`'s run, unless pruned.
async fn saved_output(app: &TestApp, job: Uuid) -> Option<String> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT output FROM guest_job_outputs WHERE job_id = ?1",
    )
    .bind(job)
    .fetch_optional(&app.db.pool)
    .await
    .unwrap()
    .flatten()
}

/// Record `count` skipped runs of the routine, due after every run so far.
async fn later_runs(app: &TestApp, routine: Uuid, count: i64) {
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2)
         INSERT INTO routine_runs (id, routine_id, due_at, name, skip_reason)
         SELECT randomblob(16), ?1,
                strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '+1 day', printf('+%d seconds', i
                    + (SELECT count(*) FROM routine_runs WHERE routine_id = ?1))),
                'Leads', 'overlap'
         FROM n",
    )
    .bind(routine)
    .bind(count)
    .execute(&app.db.pool)
    .await
    .unwrap();
    app.scheduler.wake();
}

async fn reviewed(app: &TestApp, run: Uuid) {
    common::until(
        "reviewed the run",
        common::poll(|| async {
            let reviewed: bool =
                sqlx::query_scalar("SELECT reviewed FROM routine_runs WHERE id = ?1")
                    .bind(run)
                    .fetch_one(&app.db.pool)
                    .await
                    .unwrap();
            reviewed.then_some(())
        }),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_keeps_check_output_for_its_latest_20_runs() {
    let s = setup("./new-leads.sh").await;
    let (run, job) = checking(&s).await;
    check_ends(&s, job, "done 0\n2 new leads\n").await;
    let turn = settled(&s.h.app, run).await.turn_id.unwrap();
    s.h.app.wait_turn(turn, &["completed"]).await;
    reviewed(&s.h.app, run).await;

    later_runs(&s.h.app, s.routine, 19).await;
    common::never_polled(
        "the output of one of the latest 20 runs is pruned",
        Duration::from_secs(2),
        || async { saved_output(&s.h.app, job).await.is_none().then_some(()) },
    )
    .await;

    later_runs(&s.h.app, s.routine, 1).await;
    common::until(
        "pruned the output of a run past the latest 20",
        common::poll(|| async { saved_output(&s.h.app, job).await.is_none().then_some(()) }),
    )
    .await;
    let (turn_status, check_ended): (String, bool) = sqlx::query_as(
        "SELECT t.status, j.finished_at IS NOT NULL FROM routine_runs rr
         JOIN turns t ON t.id = rr.turn_id JOIN guest_jobs j ON j.id = rr.check_job_id
         WHERE rr.id = ?1",
    )
    .bind(run)
    .fetch_one(&s.h.app.db.pool)
    .await
    .unwrap();
    assert_eq!(
        (turn_status.as_str(), check_ended),
        ("completed", true),
        "the run keeps its history"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_routine_prunes_its_check_output_once_its_turn_is_reviewed() {
    let s = setup_full("./new-leads.sh", &format!("{GATE} {PROMPT}"), None).await;
    let (run, job) = checking(&s).await;
    check_ends(&s, job, "done 0\n2 new leads\n").await;
    let turn = settled(&s.h.app, run).await.turn_id.unwrap();
    s.h.app.wait_turn(turn, &["running"]).await;

    let deleted =
        s.h.app
            .owner(
                "DELETE",
                &format!("/v1/bots/{}/routines/{}", s.bot, s.routine),
                None,
            )
            .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    s.h.app.scheduler.wake();
    common::never_polled(
        "the output of a run whose turn still runs is pruned",
        Duration::from_secs(2),
        || async { saved_output(&s.h.app, job).await.is_none().then_some(()) },
    )
    .await;

    s.h.release(turn).await;
    common::until(
        "pruned the deleted routine's output",
        common::poll(|| async { saved_output(&s.h.app, job).await.is_none().then_some(()) }),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_still_stopping_when_its_routine_is_deleted_records_its_end_then_its_output_goes() {
    let stops = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let guest = Guest::new().on_exec({
        let stops = stops.clone();
        move |exec| {
            let alive = exec.script().contains("alive()") && !stops.load(Ordering::SeqCst);
            std::future::ready(alive.then(|| common::guest::ok("alive")))
        }
    });
    let s = setup_on(guest, "./new-leads.sh", PROMPT, None).await;
    let (_, job) = checking(&s).await;

    let deleted =
        s.h.app
            .owner(
                "DELETE",
                &format!("/v1/bots/{}/routines/{}", s.bot, s.routine),
                None,
            )
            .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    let status = || async {
        sqlx::query_scalar::<_, String>("SELECT status FROM guest_jobs WHERE id = ?1")
            .bind(job)
            .fetch_one(&s.h.app.db.pool)
            .await
            .unwrap()
    };
    assert_eq!(status().await, "cancelling");
    s.h.app.scheduler.wake();
    tokio::time::sleep(Duration::from_secs(2)).await;

    stops.store(true, Ordering::SeqCst);
    s.manager
        .cancel_job(s.bot.parse().unwrap(), job)
        .await
        .unwrap();
    assert_eq!(status().await, "cancelled", "the check's end is recorded");
    common::until(
        "pruned the deleted routine's output",
        common::poll(|| async { saved_output(&s.h.app, job).await.is_none().then_some(()) }),
    )
    .await;
}
