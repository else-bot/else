use crate::common;

use std::path::PathBuf;
use std::time::Duration;

use common::recorder::{GATE, Harness, harness, tool};
use common::{TestApp, until};
use else_api::host_jobs::{JobState, Start, Started};
use serde_json::{Value, json};
use uuid::Uuid;

async fn setup() -> Harness {
    harness(TestApp::builder()).await
}

fn bot_id(bot: &str) -> Uuid {
    bot.parse().unwrap()
}

fn project(app: &TestApp, bot: &str) -> PathBuf {
    let path = app.state.host_jobs.project_path(bot_id(bot));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn job_dir(app: &TestApp, job: Uuid) -> PathBuf {
    TestApp::config(&app.db)
        .data_dir
        .join("host-jobs")
        .join(job.to_string())
}

async fn start(app: &TestApp, token: &str, command: &str) -> Value {
    tool(
        app,
        token,
        "host_job_start",
        json!({ "command": command, "purpose": "Roll out the fleet" }),
    )
    .await
    .ok()
    .clone()
}

/// Record a job as else.bot would before any supervisor took it, in
/// `status`, `minutes_ago` minutes old; its directory is never written.
async fn recorded(app: &TestApp, bot: &str, turn: Uuid, status: &str, minutes_ago: i64) -> Uuid {
    let job = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO host_jobs (id, bot_id, turn_id, attempt, command, purpose, deadline,
                               status, started_at)
         VALUES (?1, ?2, ?3, 1, 'touch ' || lower(hex(?1)), 'Stale',
                 '2099-01-01T00:00:00.000+00:00', ?4,
                 strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', printf('-%d minutes', ?5)))",
    )
    .bind(job)
    .bind(bot_id(bot))
    .bind(turn)
    .bind(status)
    .bind(minutes_ago)
    .execute(&app.db.pool)
    .await
    .unwrap();
    job
}

/// The job after one reconcile of every active job.
async fn ticked(app: &TestApp, bot: &str, job: Uuid) -> JobState {
    app.state.host_jobs.tick().await.unwrap();
    app.state
        .host_jobs
        .job(bot_id(bot), job)
        .await
        .unwrap()
        .unwrap()
}

/// The job once a supervisor has taken it or it ended.
async fn taken(app: &TestApp, bot: &str, job: Uuid) -> JobState {
    until("a supervisor to take the host job", async {
        loop {
            let state = app.state.host_jobs.job(bot_id(bot), job).await.unwrap();
            if let Some(state) = state.filter(|s| s.status.as_str() != "starting") {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
}

fn id(value: &Value) -> Uuid {
    value["job_id"].as_str().unwrap().parse().unwrap()
}

/// The job once the loop has recorded its end.
async fn ended(app: &TestApp, bot: &str, job: Uuid) -> JobState {
    until("the host job to end", async {
        loop {
            let state = app.state.host_jobs.job(bot_id(bot), job).await.unwrap();
            if let Some(state) = state.filter(|s| s.status.is_ended()) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
}

fn alive(pid: i32) -> bool {
    rustix::process::Pid::from_raw(pid)
        .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
}

async fn pid_in(path: &std::path::Path) -> i32 {
    until("the command to write its pid", async {
        loop {
            if let Ok(text) = std::fs::read_to_string(path)
                && let Ok(pid) = text.trim().parse()
            {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
}

/// KILL the job's supervisor, so it is gone without a record.
fn kill_supervisor(app: &TestApp, job: Uuid) {
    let dir = job_dir(app, job);
    let supervisor = std::process::Command::new("pgrep")
        .args(["-f", &dir.to_string_lossy()])
        .output()
        .unwrap();
    let supervisor: i32 = String::from_utf8_lossy(&supervisor.stdout)
        .lines()
        .next()
        .expect("the job's supervisor runs")
        .trim()
        .parse()
        .unwrap();
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(supervisor).unwrap(),
        rustix::process::Signal::KILL,
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_parked_on_a_host_job_continues_with_its_exit_code_and_output() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, token) = h.running(&bot, GATE).await;
    let started = start(
        app,
        &token,
        "echo repo 1 merged; touch go; while [ ! -f release ]; do sleep 0.1; done; echo repo 2 rejected; exit 3",
    )
    .await;
    let job = id(&started);
    assert_eq!(taken(app, &bot, job).await.status.as_str(), "running");

    let parked = tool(
        app,
        &token,
        "host_job",
        json!({ "job_id": job, "wait": true }),
    )
    .await;
    assert!(
        else_api::app::tools::parks("host_job", &parked.body["result"]),
        "{}",
        parked.body
    );
    h.release(turn).await;
    app.wait_turn(turn, &["waiting"]).await;
    let shown = app
        .owner("GET", &format!("/v1/bots/{bot}/conversation"), None)
        .await
        .body["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == turn.to_string())
        .unwrap()["computer_job_waits"]
        .clone();
    assert_eq!(
        (
            &shown[0]["job_id"],
            &shown[0]["place"],
            &shown[0]["purpose"]
        ),
        (&json!(job), &json!("host"), &json!("Roll out the fleet")),
        "{shown}"
    );

    std::fs::write(project(app, &bot).join("release"), "").unwrap();
    app.wait_turn(turn, &["completed"]).await;
    let packet = h.packets().await.last().unwrap().clone();
    assert!(
        packet.contains(&format!(
            "<host_job id=\"{job}\" status=\"failed\" exit_code=\"3\">"
        )),
        "{packet}"
    );
    assert!(packet.contains("repo 2 rejected"), "{packet}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_host_job_ends_every_process_in_its_group() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (_turn, token) = h.running(&bot, GATE).await;
    let job = id(&start(app, &token, "sleep 600 & echo $! > child.pid; wait").await);
    let child = pid_in(&project(app, &bot).join("child.pid")).await;

    let cancelled = tool(app, &token, "host_job_cancel", json!({ "job_id": job }))
        .await
        .ok()
        .clone();
    assert_eq!(
        (&cancelled["status"], &cancelled["exit_code"]),
        (&json!("cancelled"), &json!(130)),
        "{cancelled}"
    );
    assert!(
        !alive(child),
        "the job's background child {child} was stopped"
    );

    let again = tool(app, &token, "host_job_cancel", json!({ "job_id": job }))
        .await
        .ok()
        .clone();
    assert_eq!(again["status"], "cancelled", "an ended job stays as it was");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_past_its_deadline_is_stopped_by_its_supervisor() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, _token) = h.running(&bot, GATE).await;
    let started = app
        .state
        .host_jobs
        .start(Start {
            bot_id: bot_id(&bot),
            turn_id: turn,
            command: "sleep 600",
            purpose: "Wait for the deploy",
            max_duration: Duration::from_secs(1),
        })
        .await
        .unwrap();
    let Started::Job(job) = started else {
        panic!("{started:?}");
    };
    let job = ended(app, &bot, job.id).await;
    assert_eq!(
        (job.status.as_str(), job.error.as_deref()),
        ("cancelled", Some("deadline exceeded"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_outlives_an_api_restart_and_its_end_is_read_after() {
    let h = setup().await;
    let bot = h.app.create_bot("Scout").await;
    let (turn, token) = h.running(&bot, GATE).await;
    let job = id(&start(
        &h.app,
        &token,
        "while [ ! -f release ]; do sleep 0.1; done; echo shipped",
    )
    .await);
    let release = project(&h.app, &bot).join("release");
    let config = TestApp::config(&h.app.db);
    let host = else_api::providers::host::Host::new(&config.data_dir, &config.bots_dir);
    host.sweep_turn(turn).unwrap();
    host.sweep_orphans().unwrap();
    let Harness { app, .. } = h;
    let db = app.stop().await;
    std::fs::write(release, "").unwrap();

    let app = TestApp::builder().db(db).start().await;
    let job = ended(&app, &bot, job).await;
    assert_eq!(
        (job.status.as_str(), job.exit_code),
        ("completed", Some(0)),
        "the job ran on while no API did"
    );
    assert!(job.output_tail.contains("shipped"), "{job:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_whose_supervisor_dies_without_a_record_is_lost() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (_turn, token) = h.running(&bot, GATE).await;
    let job = id(&start(app, &token, "echo $$ > command.pid; exec sleep 600").await);
    let command = pid_in(&project(app, &bot).join("command.pid")).await;
    kill_supervisor(app, job);

    let job = ended(app, &bot, job).await;
    let _ = rustix::process::kill_process(
        rustix::process::Pid::from_raw(command).unwrap(),
        rustix::process::Signal::KILL,
    );
    assert_eq!(job.status.as_str(), "lost");
    assert!(
        job.error
            .as_deref()
            .unwrap_or_default()
            .contains("may still run"),
        "{job:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_no_supervisor_took_fails() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, _token) = h.running(&bot, GATE).await;
    let young = recorded(app, &bot, turn, "starting", 0).await;
    let stale = recorded(app, &bot, turn, "starting", 10).await;

    let young = ticked(app, &bot, young).await;
    assert_eq!(young.status.as_str(), "starting", "it may still be taken");
    let stale = ticked(app, &bot, stale).await;
    assert_eq!(
        (stale.status.as_str(), stale.error.as_deref()),
        ("failed", Some("it never started"))
    );
    // `cancel` is the stop request a late supervisor reads before it runs
    // anything: the cross-process contract in `host_jobs/files.rs`.
    assert!(
        job_dir(app, stale.id).join("cancel").exists(),
        "a supervisor that takes the job late must not run it"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_cancelled_before_any_supervisor_took_it_is_cancelled() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, _token) = h.running(&bot, GATE).await;
    let job = recorded(app, &bot, turn, "cancelling", 0).await;

    let job = ticked(app, &bot, job).await;
    assert_eq!(
        (job.status.as_str(), job.exit_code, job.error),
        ("cancelled", Some(130), None)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_job_no_supervisor_holds_is_lost() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, _token) = h.running(&bot, GATE).await;
    let job = recorded(app, &bot, turn, "running", 0).await;

    let job = ticked(app, &bot, job).await;
    assert_eq!((job.status.as_str(), job.exit_code), ("lost", None));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fifth_host_job_is_refused_at_the_limit() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (_turn, token) = h.running(&bot, GATE).await;
    for n in 1..=4 {
        start(
            app,
            &token,
            &format!("while [ ! -f release ]; do sleep 0.1; done; echo {n}"),
        )
        .await;
    }

    let fifth = tool(
        app,
        &token,
        "host_job_start",
        json!({ "command": "echo 5", "purpose": "One too many" }),
    )
    .await;
    std::fs::write(project(app, &bot).join("release"), "").unwrap();
    assert!(fifth.error, "{}", fifth.body);
    assert_eq!(
        fifth.result,
        json!("JOB_LIMIT: 4 host jobs already run; wait on or cancel one."),
        "{}",
        fifth.body
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_whose_supervisor_cannot_be_set_up_fails_the_job() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (_turn, token) = h.running(&bot, GATE).await;
    let root = TestApp::config(&app.db).data_dir.join("host-jobs");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.parent().unwrap()).unwrap();
    std::fs::write(&root, "").unwrap();

    let refused = tool(
        app,
        &token,
        "host_job_start",
        json!({ "command": "touch ran", "purpose": "Deploy" }),
    )
    .await;
    assert!(refused.error, "{}", refused.body);
    let text = refused.result.as_str().unwrap_or_default();
    assert!(
        text.starts_with(
            "HOST_JOB_UNAVAILABLE: else.bot could not start a supervised process (its \
             directory could not be written: "
        ) && text.ends_with("). No job was started."),
        "{text}"
    );
    let jobs: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT status, error FROM host_jobs WHERE bot_id = ?1")
            .bind(bot_id(&bot))
            .fetch_all(&app.db.pool)
            .await
            .unwrap();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0].0, "failed");
    assert!(
        jobs[0]
            .1
            .as_deref()
            .unwrap_or_default()
            .starts_with("its directory could not be written: "),
        "{jobs:?}"
    );
    assert!(!project(app, &bot).join("ran").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_whose_project_cannot_be_prepared_holds_no_slot() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (_turn, token) = h.running(&bot, GATE).await;
    let path = app.state.host_jobs.project_path(bot_id(&bot));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "").unwrap();

    for _ in 0..2 {
        let refused = tool(
            app,
            &token,
            "host_job_start",
            json!({ "command": "touch ran", "purpose": "Deploy" }),
        )
        .await;
        assert!(refused.error, "{}", refused.body);
        let text = refused.result.as_str().unwrap_or_default();
        assert!(
            text.starts_with(
                "HOST_JOB_UNAVAILABLE: else.bot could not start a supervised process (its \
                 project directory could not be prepared: "
            ),
            "a retry is refused the same way, not as already started: {text}"
        );
    }
    let statuses: Vec<String> =
        sqlx::query_scalar("SELECT status FROM host_jobs WHERE bot_id = ?1")
            .bind(bot_id(&bot))
            .fetch_all(&app.db.pool)
            .await
            .unwrap();
    assert_eq!(statuses, ["failed", "failed"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_is_not_running_starts_no_host_job() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, _token) = h.running(&bot, GATE).await;
    h.release(turn).await;
    app.wait_turn(turn, &["completed"]).await;

    let started = app
        .state
        .host_jobs
        .start(Start {
            bot_id: bot_id(&bot),
            turn_id: turn,
            command: "touch ran",
            purpose: "Deploy",
            max_duration: Duration::from_secs(60),
        })
        .await
        .unwrap();
    assert_eq!(started, Started::Stopped);
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM host_jobs WHERE bot_id = ?1")
        .bind(bot_id(&bot))
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
    assert_eq!(jobs, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_start_returns_the_first_job_and_a_flagged_command_needs_approval() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (_turn, token) = h.running(&bot, GATE).await;
    let command = "while [ ! -f release ]; do sleep 0.1; done";
    let first = start(app, &token, command).await;
    let again = start(app, &token, command).await;
    assert_eq!(
        (&again["job_id"], &again["already_started"]),
        (&first["job_id"], &json!(true)),
        "{again}"
    );

    let wipe = tool(
        app,
        &token,
        "host_job_start",
        json!({ "command": "rm -rf /var/tmp/fleet-cache", "purpose": "Clean up" }),
    )
    .await;
    assert!(wipe.error, "{}", wipe.body);
    assert!(
        wipe.result
            .as_str()
            .unwrap_or_default()
            .contains("Call ask_permission"),
        "{}",
        wipe.body
    );
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM host_jobs WHERE bot_id = ?1")
        .bind(bot_id(&bot))
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
    assert_eq!(jobs, 1, "the refused command started nothing");
    std::fs::write(project(app, &bot).join("release"), "").unwrap();
    ended(app, &bot, id(&first)).await;

    let rerun = start(app, &token, command).await;
    assert_ne!(rerun["job_id"], first["job_id"], "{rerun}");
    assert_eq!(rerun["already_started"], Value::Null, "{rerun}");
    std::fs::write(project(app, &bot).join("release"), "").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_whose_output_ends_in_binary_still_ends() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (_turn, token) = h.running(&bot, GATE).await;
    let job = id(&start(
        app,
        &token,
        "head -c 6000 /dev/zero | LC_ALL=C tr '\\0' '\\377'",
    )
    .await);
    let state = ended(app, &bot, job).await;
    assert_eq!(state.status.as_str(), "completed");
    assert!(
        state.output_tail.contains('\u{FFFD}'),
        "{:?}",
        state.output_tail
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_stop_leaves_host_jobs_running_and_deleting_the_bot_cancels_them() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (_turn, token) = h.running(&bot, GATE).await;
    let job = id(&start(app, &token, "echo $$ > job.pid; sleep 600").await);
    let pid = pid_in(&project(app, &bot).join("job.pid")).await;

    else_api::db::stop::stop_work(&app.db.pool, bot_id(&bot), Uuid::new_v4())
        .await
        .unwrap();
    app.state.host_jobs.tick().await.unwrap();
    let state = app
        .state
        .host_jobs
        .job(bot_id(&bot), job)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.status.as_str(), "running");
    assert!(alive(pid));

    let mut tx = app.db.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    else_api::db::stop::halt_accepted(
        &mut tx,
        bot_id(&bot),
        i64::MAX,
        else_api::db::stop::Halt::Delete,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(ended(app, &bot, job).await.status.as_str(), "cancelled");
    assert!(!alive(pid));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_stopping_the_wait_cancels_the_host_job() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, token) = h.running(&bot, GATE).await;
    let job = id(&start(app, &token, "sleep 600").await);
    let parked = tool(
        app,
        &token,
        "host_job",
        json!({ "job_id": job, "wait": true }),
    )
    .await
    .ok()
    .clone();
    h.release(turn).await;
    app.wait_turn(turn, &["waiting"]).await;

    let wait = parked["wait_id"].as_str().unwrap();
    let stopped = app
        .owner("POST", &format!("/v1/bots/{bot}/waits/{wait}/cancel"), None)
        .await;
    assert_eq!(stopped.body["kind"], "computer_job", "{}", stopped.body);
    app.wait_turn(turn, &["completed"]).await;
    let packet = h.packets().await.last().unwrap().clone();
    assert!(packet.contains("status=\"stopped\""), "{packet}");
    assert_eq!(ended(app, &bot, job).await.status.as_str(), "cancelled");
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_on_a_lost_job_returns_it_with_the_check_its_effects_hint() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, token) = h.running(&bot, GATE).await;
    let job = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO host_jobs (id, bot_id, turn_id, attempt, command, purpose, deadline,
                               status, finished_at)
         VALUES (?1, ?2, ?3, 1, 'make deploy', 'Deploy', '2099-01-01T00:00:00.000+00:00',
                 'lost', strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'))",
    )
    .bind(job)
    .bind(bot_id(&bot))
    .bind(turn)
    .execute(&app.db.pool)
    .await
    .unwrap();

    let waited = tool(
        app,
        &token,
        "host_job",
        json!({ "job_id": job, "wait": true }),
    )
    .await
    .ok()
    .clone();
    assert_eq!(
        (&waited["status"], &waited["next"]),
        (
            &json!("lost"),
            &json!(
                "Its supervisor is gone without a record; the command may have finished or may \
                 still run. Check its effects before you run it again. The job already ended; \
                 nothing waits. Continue with this result."
            )
        ),
        "{waited}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_message_while_parked_on_a_ci_host_job_answers_without_waiting_for_ci() {
    let h = setup().await;
    let app = &h.app;
    let bot = app.create_bot("Scout").await;
    let (turn, token) = h
        .running(&bot, &format!("{GATE} Wait for CI on PR 919"))
        .await;
    let job = id(&start(
        app,
        &token,
        "while [ ! -f ci_done ]; do sleep 0.1; done; echo ci passed",
    )
    .await);
    assert_eq!(taken(app, &bot, job).await.status.as_str(), "running");

    let parked = tool(
        app,
        &token,
        "host_job",
        json!({ "job_id": job, "wait": true }),
    )
    .await;
    assert!(
        else_api::app::tools::parks("host_job", &parked.body["result"]),
        "{}",
        parked.body
    );
    h.release(turn).await;
    app.wait_turn(turn, &["waiting"]).await;

    let follow = app
        .send(&bot, Uuid::new_v4(), "Also check the deploy logs.", None)
        .await;
    assert!(follow.status.is_success(), "{:?}", follow.body);
    assert_eq!(follow.body["turn"]["steered_into"], turn.to_string());

    until(
        "attempt 2 to answer the owner message while CI still runs",
        async {
            loop {
                let (status, attempt): (String, i32) =
                    sqlx::query_as("SELECT status, attempt FROM turns WHERE id = ?1")
                        .bind(turn)
                        .fetch_one(&app.db.pool)
                        .await
                        .unwrap();
                if attempt >= 2 && status == "waiting" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        },
    )
    .await;
    let packet = h.packets().await.last().unwrap().clone();
    assert!(
        packet.contains("Also check the deploy logs."),
        "the continuation answered the owner message immediately: {packet}"
    );
    assert_eq!(
        app.state
            .host_jobs
            .job(bot_id(&bot), job)
            .await
            .unwrap()
            .unwrap()
            .status
            .as_str(),
        "running",
        "the CI host job is still running untouched"
    );

    std::fs::write(project(app, &bot).join("ci_done"), "").unwrap();
    assert_eq!(ended(app, &bot, job).await.status.as_str(), "completed");
    app.wait_turn(turn, &["completed"]).await;
    let final_packet = h.packets().await.last().unwrap().clone();
    assert!(final_packet.contains("ci passed"), "{final_packet}");
}
