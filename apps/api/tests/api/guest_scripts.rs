#![cfg(target_os = "linux")]

use crate::common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use common::TestApp;
use else_api::computers::jobs::{JobStatus, Started};
use else_api::computers::{
    Acquire, ComputerConfig, ComputerManager, ComputerRuntime, ExecOutput, RuntimeError,
    RuntimeState, Spec,
};
use else_api::db::task_secrets::Env;
use uuid::Uuid;
use zeroize::Zeroizing;

struct Local {
    root: PathBuf,
}

impl Local {
    fn map(&self, arg: &str) -> String {
        arg.replace(
            "/var/lib/elsebot",
            &self.root.join("var-lib-elsebot").display().to_string(),
        )
    }
}

#[async_trait]
impl ComputerRuntime for Local {
    async fn list(&self) -> Result<Vec<(String, RuntimeState)>, RuntimeError> {
        Ok(Vec::new())
    }
    async fn create(&self, _: &Spec) -> Result<(), RuntimeError> {
        Ok(())
    }
    async fn start(&self, _: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    async fn stop(&self, _: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    async fn pause(&self, _: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    async fn resume(&self, _: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    async fn copy_out(
        &self,
        _: &str,
        guest: &str,
        host: &std::path::Path,
    ) -> Result<(), RuntimeError> {
        std::fs::copy(guest, host).unwrap();
        Ok(())
    }
    async fn exec(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        self.exec_input(name, program, args, &[], timeout).await
    }
    async fn exec_input(
        &self,
        _: &str,
        program: &str,
        args: &[&str],
        input: &[u8],
        timeout: Duration,
    ) -> Result<ExecOutput, RuntimeError> {
        use tokio::io::AsyncWriteExt;
        let home = self.root.join("home");
        std::fs::create_dir_all(home.join("work")).unwrap();
        let mut command = tokio::process::Command::new(program);
        command
            .args(args.iter().map(|a| self.map(a)))
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command.spawn().unwrap();
        let pgid = child.id().unwrap() as i32;
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input).await.unwrap();
        drop(stdin);
        match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Ok(out) => {
                let out = out.unwrap();
                Ok(ExecOutput {
                    status: out.status.code(),
                    stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                    truncated: false,
                })
            }
            Err(_) => {
                // SAFETY: signalling the group this call created.
                unsafe { libc::kill(-pgid, libc::SIGKILL) };
                Err(RuntimeError::Failed {
                    operation: "exec".into(),
                    message: "timed out".into(),
                })
            }
        }
    }
}

struct Setup {
    app: TestApp,
    manager: Arc<ComputerManager>,
    root: tempfile::TempDir,
    bot: Uuid,
}

async fn setup() -> Setup {
    let app = TestApp::installed().await;
    let root = tempfile::tempdir().unwrap();
    let manager = Arc::new(ComputerManager::new(
        app.db.pool.clone(),
        Arc::new(Local {
            root: root.path().to_owned(),
        }),
        ComputerConfig {
            idle_after: Duration::from_secs(3600),
            state_dir: root.path().join("state"),
            ..ComputerConfig::default()
        },
    ));
    manager.reconcile_startup().await.unwrap();
    let bot: Uuid = app.create_bot("Local").await.parse().unwrap();
    assert!(matches!(
        manager.acquire(bot, "test:hold").await.unwrap(),
        Acquire::Ready { .. }
    ));
    Setup {
        app,
        manager,
        root,
        bot,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn guest_file_arguments_survive_shell_quoting_and_exact_byte_reads() {
    let setup = setup().await;
    let Acquire::Ready { lease_id, .. } = setup
        .manager
        .acquire(setup.bot, "test:files")
        .await
        .unwrap()
    else {
        panic!("local computer unavailable")
    };
    let path = "nested/file with ' quotes.txt";
    let written = setup
        .manager
        .write_file(lease_id, path, "éABC")
        .await
        .unwrap();
    assert_eq!(written.status, Some(0), "{}", written.stderr);
    let (size, bytes) = setup
        .manager
        .read_file(lease_id, path, 1, 3)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((size, bytes), (5, vec![0xA9, b'A', b'B']));
    let absolute = setup.root.path().join("home/work").join(path);
    let (artifact, size, _, preview) = setup
        .manager
        .fetch_artifact(lease_id, setup.bot, None, absolute.to_str().unwrap(), 100)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((size, preview.as_str()), (5, "éABC"));
    for bot_path in [path.to_owned(), format!("~/work/{path}")] {
        let fetched = setup
            .manager
            .fetch_artifact(lease_id, setup.bot, None, &bot_path, 100)
            .await
            .unwrap();
        assert_eq!(
            fetched.as_ref().map(|(_, size, _, _)| *size),
            Ok(5),
            "{bot_path}: {fetched:?}"
        );
    }
    assert_eq!(
        std::fs::read(
            setup
                .root
                .path()
                .join("state/artifacts")
                .join(setup.bot.to_string())
                .join(artifact.to_string())
        )
        .unwrap(),
        "éABC".as_bytes()
    );
}

fn env(vars: &[(&str, &str)]) -> Env {
    Env {
        vars: vars
            .iter()
            .map(|(n, v)| ((*n).to_owned(), Zeroizing::new((*v).to_owned())))
            .collect(),
    }
}

fn processes(pattern: &str) -> usize {
    let out = std::process::Command::new("pgrep")
        .args([
            "-f",
            "-u",
            &else_api::credentials::current_uid().to_string(),
            pattern,
        ])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).lines().count()
}

async fn gone(pattern: &str) {
    let started = Instant::now();
    while processes(pattern) > 0 {
        if started.elapsed() > common::SETTLE {
            let _ = std::process::Command::new("pkill")
                .args(["-f", pattern])
                .status();
            panic!("{pattern} still runs");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn secret_values_arrive_exactly_and_never_reach_output() {
    let Setup {
        app: _app,
        manager,
        bot,
        ..
    } = setup().await;
    let value = "pa55 word\nwith a trailing newline\n";
    let big: String = (0..5000).map(|i| (b'a' + (i % 26) as u8) as char).collect();
    let secrets = env(&[("SMTP_PASSWORD", value), ("BIG_TOKEN", &big)]);
    let out = manager
        .run_command_with(
            bot,
            "test:hold",
            "printf %s \"$SMTP_PASSWORD\" | wc -c; echo \"pw=$SMTP_PASSWORD\"; \
             echo \"to stderr $SMTP_PASSWORD\" >&2",
            common::SETTLE,
            &secrets,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out.exit_code, Some(0), "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(
        lines[0],
        value.len().to_string(),
        "the value arrived byte for byte"
    );
    assert!(
        out.stdout.contains("pw=[secret SMTP_PASSWORD]"),
        "{}",
        out.stdout
    );
    assert!(
        out.stderr.contains("to stderr [secret SMTP_PASSWORD]"),
        "{}",
        out.stderr
    );
    let out = manager
        .run_command_with(
            bot,
            "test:hold",
            "head -c 3000 /dev/zero | tr '\\0' x; printf %s \"$BIG_TOKEN\"",
            common::SETTLE,
            &secrets,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(
        out.stdout.ends_with("xxx[secret BIG_TOKEN]"),
        "the tail is redacted whole"
    );
    assert!(!out.stdout.contains(&big[..64]) && !out.stdout.contains(&big[big.len() - 64..]));
    assert!(!out.stdout.contains("pa55") && !out.stderr.contains("pa55"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jobs_output_file_never_holds_a_secret() {
    let Setup {
        app: _app,
        manager,
        root,
        bot,
    } = setup().await;
    let secrets = env(&[("API_TOKEN", "tok-0123456789")]);
    let Started::Job(job) = manager
        .start_job_with(
            bot,
            None,
            "echo \"token is $API_TOKEN\"; printf 'split %s' \"$API_TOKEN\"; exit 3",
            None,
            Duration::from_secs(60),
            &secrets,
            &["api".to_owned()],
            None,
        )
        .await
        .unwrap()
    else {
        panic!("not started")
    };
    let dir = root.path().join(format!("var-lib-elsebot/jobs/{job}"));
    common::until(
        "the job exit file",
        common::poll(|| std::future::ready(dir.join("exit").exists().then_some(()))),
    )
    .await;
    let file = std::fs::read_to_string(dir.join("out")).unwrap();
    assert_eq!(
        file,
        "token is [secret API_TOKEN]\nsplit [secret API_TOKEN]"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("exit")).unwrap().trim(),
        "3"
    );
    let state = manager.job(bot, job).await.unwrap().unwrap();
    assert_eq!(
        (state.status, state.exit_code),
        (JobStatus::Failed, Some(3))
    );
    assert!(!state.output_tail.contains("0123456789"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_masks_a_secret_in_the_guest_without_a_host_pass() {
    let Setup {
        app: _app,
        manager,
        root,
        bot,
    } = setup().await;
    let token = "gho_dummy0123456789abcdefDUMMY";
    let secrets = env(&[("ELSE_GITHUB_TOKEN", token)]);
    let Started::Job(job) = manager
        .start_job_with(
            bot,
            None,
            r#"printf 'out %s\n' "$ELSE_GITHUB_TOKEN"
t="$ELSE_GITHUB_TOKEN"; printf 'err %s' "${t%????????????}" >&2; sleep 0.3
printf '%s\n' "${t#"${t%????????????}"}" >&2; exit 3"#,
            None,
            Duration::from_secs(60),
            &secrets,
            &[],
            None,
        )
        .await
        .unwrap()
    else {
        panic!("not started")
    };
    let dir = root.path().join(format!("var-lib-elsebot/jobs/{job}"));
    common::until(
        "the job exit file",
        common::poll(|| std::future::ready(dir.join("exit").exists().then_some(()))),
    )
    .await;
    let file = std::fs::read_to_string(dir.join("out")).unwrap();
    assert_eq!(
        file,
        "out [secret ELSE_GITHUB_TOKEN]\nerr [secret ELSE_GITHUB_TOKEN]\n"
    );
    let state = manager.job(bot, job).await.unwrap().unwrap();
    assert_eq!(
        (state.status, state.exit_code),
        (JobStatus::Failed, Some(3))
    );
    assert_eq!(state.output_tail, file, "stored as the guest masked it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timed_out_command_and_its_descendants_end_and_are_recorded() {
    let Setup {
        app, manager, bot, ..
    } = setup().await;
    // pgrep sees every suite on this machine; a per-run fraction keeps
    // another run of this test from looking like a survivor.
    let tag = Uuid::new_v4().as_u128() % 1_000_000_000;
    let out = common::until(
        "the runtime to time out the long command",
        manager.run_command(
            bot,
            "test:hold",
            &format!("sleep 601.{tag:09} & sleep 602.{tag:09}; echo late"),
            Duration::from_secs(2),
        ),
    )
    .await;
    assert!(out.is_err(), "the runtime call timed out: {out:?}");
    gone(&format!("sleep 60[12].{tag:09}")).await;
    let ended: (Option<String>, bool) =
        sqlx::query_as("SELECT end_reason, ended_at IS NOT NULL FROM guest_runs WHERE bot_id = ?1")
            .bind(bot)
            .fetch_one(&app.db.pool)
            .await
            .unwrap();
    assert_eq!(ended, (Some("killed after timeout".into()), true));

    let out = manager
        .run_command(
            bot,
            "test:hold",
            &format!("sleep 603.{tag:09} & echo started"),
            common::SETTLE,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out.stdout.trim(), "started");
    gone(&format!("sleep 603.{tag:09}")).await;
}

/// A computer whose work directory is the bot's project directory, as the
/// project mount makes it, with `else-mcp` from this checkout.
async fn mcp_setup() -> (common::recorder::Harness, tempfile::TempDir, String, String) {
    use common::recorder::harness;
    let db = Arc::new(common::TestDb::migrated().await);
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let projects = root.path().join("projects");
    let manager = Arc::new(ComputerManager::new(
        db.pool.clone(),
        Arc::new(Local {
            root: root.path().to_owned(),
        }),
        ComputerConfig {
            idle_after: Duration::from_secs(3600),
            state_dir: root.path().join("state"),
            projects_dir: Some(projects.clone()),
            ..ComputerConfig::default()
        },
    ));
    manager.reconcile_startup().await.unwrap();
    let h = harness(
        TestApp::builder()
            .db(db)
            .projects(&projects)
            .computers(manager),
    )
    .await;
    let bot = h.app.create_bot("Pager").await;
    let project = else_api::providers::host::project_dir(&projects, bot.parse().unwrap()).unwrap();
    std::fs::create_dir_all(root.path().join("home")).unwrap();
    std::os::unix::fs::symlink(&project, root.path().join("home/work")).unwrap();
    let cli = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../infra/guest/else-mcp")
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    (h, root, bot, cli)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_pages_through_local_mcp_calls_in_one_command_and_each_is_logged() {
    use common::recorder::{GATE, tool};
    use serde_json::{Value, json};
    let (h, root, bot, cli) = mcp_setup().await;
    let (turn, token) = h.running(&bot, GATE).await;
    tool(
        &h.app,
        &token,
        "mcp_install",
        crate::shared_mcp::installation(),
    )
    .await
    .ok();
    let script = format!(
        "for n in $(seq 1 60); do python3 {cli} --effect local t3-code echo \"{{\\\"page\\\":$n}}\" \
         || exit 9; done > pages.jsonl; \
         python3 {cli} --effect destructive t3-code echo '{{}}'; echo \"refused=$?\"; \
         python3 {cli} --effect local t3-code echo '{{}}' > after.json"
    );
    let ran = tool(
        &h.app,
        &token,
        "computer_run",
        json!({"command": script, "mcp": true, "effect": "local", "timeout_secs": 120}),
    )
    .await;
    let out = ran.ok();
    assert_eq!(out["exit_code"], 0, "{out}");
    assert!(
        out["stdout"].as_str().unwrap().contains("refused=1"),
        "{out}"
    );
    assert!(
        out["stderr"].as_str().unwrap().contains("not_local"),
        "{out}"
    );
    let pages: Vec<Value> = std::fs::read_to_string(root.path().join("home/work/pages.jsonl"))
        .unwrap()
        .lines()
        .map(|line| {
            serde_json::from_str(
                serde_json::from_str::<Value>(line).unwrap()["content"][0]["text"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap()
        })
        .collect();
    assert_eq!(pages.len(), 60);
    for (i, page) in pages.iter().enumerate() {
        assert_eq!(page["arguments"]["page"], i + 1, "results arrive in order");
    }
    let after: Value = serde_json::from_str(
        serde_json::from_str::<Value>(
            &std::fs::read_to_string(root.path().join("home/work/after.json")).unwrap(),
        )
        .unwrap()["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(after["calls"], 61, "the refused call never reached the MCP");
    let spools = std::fs::read_dir(root.path().join("home/work/.else/mcp"))
        .unwrap()
        .count();
    assert_eq!(spools, 0, "the command's spool is gone after it ends");
    let logged: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM memory_entry
         WHERE kind = 'tool_activity' AND body LIKE 'mcp_request %else-mcp%'",
    )
    .fetch_all(&h.app.db.pool)
    .await
    .unwrap();
    assert_eq!(logged.len(), 62, "every call is logged");
    assert_eq!(
        logged
            .iter()
            .filter(|body| body.contains("\"effect\":\"destructive\"")
                && body.contains("refused: not local"))
            .count(),
        1
    );
    h.release(turn).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_without_shared_mcp_access_cannot_open_a_spool() {
    use common::recorder::{GATE, tool};
    use else_api::grants::Tool;
    use serde_json::json;
    let (h, root, bot, _) = mcp_setup().await;
    let (turn, _) = h.running(&bot, GATE).await;
    let token = h.grant_with(turn, vec![Tool::Computer]).await;
    let ran = tool(
        &h.app,
        &token,
        "computer_run",
        json!({"command": "touch ran", "mcp": true, "effect": "local"}),
    )
    .await;
    assert!(ran.error, "{}", ran.body);
    assert!(
        ran.body.to_string().contains("MCP_UNAVAILABLE"),
        "{}",
        ran.body
    );
    assert!(!root.path().join("home/work/ran").exists(), "nothing ran");
    h.release(turn).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ended_job_keeps_the_end_of_its_output_it_was_reserved_for() {
    let Setup {
        app,
        manager,
        root,
        bot,
    } = setup().await;
    let command = "head -c 70000 /dev/zero | tr '\\0' a; printf END";
    for (kept, expected) in [
        (64_000, 64_000),
        (else_api::computers::jobs::JOB_TAIL, 4_000),
    ] {
        let mut conn = app.db.pool.acquire().await.unwrap();
        let job = manager
            .reserve_job(
                &mut conn,
                bot,
                None,
                command,
                None,
                Duration::from_secs(60),
                &[],
                None,
                kept,
            )
            .await
            .unwrap()
            .expect("reserved");
        drop(conn);
        manager.launch_check(bot, job, command, &[]).await.unwrap();
        let dir = root.path().join(format!("var-lib-elsebot/jobs/{job}"));
        common::until(
            "the job exit file",
            common::poll(|| std::future::ready(dir.join("exit").exists().then_some(()))),
        )
        .await;
        let state = manager.job(bot, job).await.unwrap().unwrap();
        assert_eq!(state.status, JobStatus::Completed);
        assert_eq!(
            state.output_tail.len(),
            4_000,
            "the job's own row keeps its usual tail"
        );
        let output: String = sqlx::query_scalar(
            "SELECT coalesce(o.output, j.output_tail) FROM guest_jobs j
             LEFT JOIN guest_job_outputs o ON o.job_id = j.id WHERE j.id = ?1",
        )
        .bind(job)
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
        assert_eq!(
            (output.len(), output.ends_with("aaEND")),
            (expected, true),
            "a job reserved to keep {kept} bytes"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_job_launch_removes_the_directory_of_a_pruned_output() {
    let Setup {
        app,
        manager,
        root,
        bot,
    } = setup().await;
    let mut conn = app.db.pool.acquire().await.unwrap();
    let job = manager
        .reserve_job(
            &mut conn,
            bot,
            None,
            "echo found",
            None,
            Duration::from_secs(60),
            &[],
            None,
            64_000,
        )
        .await
        .unwrap()
        .expect("reserved");
    drop(conn);
    manager
        .launch_check(bot, job, "echo found", &[])
        .await
        .unwrap();
    let dir = root.path().join(format!("var-lib-elsebot/jobs/{job}"));
    common::until(
        "the job exit file",
        common::poll(|| std::future::ready(dir.join("exit").exists().then_some(()))),
    )
    .await;
    let state = manager.job(bot, job).await.unwrap().unwrap();
    assert_eq!(state.status, JobStatus::Completed);
    let mut conn = app.db.pool.acquire().await.unwrap();
    let pruned = else_api::computers::jobs::prune_outputs(&mut conn, &[job])
        .await
        .unwrap();
    drop(conn);
    assert_eq!(pruned, 1);
    assert!(
        dir.join("out").exists(),
        "pruning alone leaves the computer's file"
    );

    let Ok(Started::Job(next)) = manager
        .start_job(bot, None, "true", Duration::from_secs(60))
        .await
    else {
        panic!("the next job starts");
    };
    assert!(
        !dir.exists(),
        "the next launch removes the pruned job's directory"
    );
    assert!(
        root.path()
            .join(format!("var-lib-elsebot/jobs/{next}"))
            .exists()
    );
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM guest_job_outputs WHERE job_id = ?1")
        .bind(job)
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0, "a removed directory is forgotten");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_check_makes_local_mcp_calls_before_its_turn_and_each_is_logged() {
    use common::recorder::{GATE, tool};
    use serde_json::json;
    let (h, root, bot, cli) = mcp_setup().await;
    let (turn, token) = h.running(&bot, GATE).await;
    tool(
        &h.app,
        &token,
        "mcp_install",
        crate::shared_mcp::installation(),
    )
    .await
    .ok();
    let check = format!(
        "python3 {cli} --effect local t3-code echo '{{\"lead\":\"ACME\"}}'; \
         python3 {cli} --effect external t3-code echo '{{}}' 2>&1; echo \"refused=$?\""
    );
    let created = tool(
        &h.app,
        &token,
        "routine_create",
        json!({ "name": "Leads", "prompt": "Report new leads.", "check": check,
                "cron": "0 9 1 1 *", "timezone": "UTC", "active_hours": "always" }),
    )
    .await;
    let routine: Uuid = created.ok()["routine"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    h.release(turn).await;
    h.app.wait_turn(turn, &["completed"]).await;

    sqlx::query(
        "UPDATE routines SET next_due_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '-1 second')
         WHERE id = ?1",
    )
    .bind(routine)
    .execute(&h.app.db.pool)
    .await
    .unwrap();
    h.app.scheduler.wake();
    let text: String = common::until(
        "the check's output reached the run's turn",
        common::poll(|| async {
            sqlx::query_scalar(
                "SELECT i.text FROM routine_runs rr JOIN items i ON i.turn_id = rr.turn_id
                 WHERE rr.routine_id = ?1 AND i.kind = 'routine'",
            )
            .bind(routine)
            .fetch_optional(&h.app.db.pool)
            .await
            .unwrap()
        }),
    )
    .await;
    assert!(
        text.contains(r#"\"arguments\": {\"lead\": \"ACME\"}"#),
        "{text}"
    );
    assert!(
        text.contains("not_local") && text.contains("refused=1"),
        "{text}"
    );

    let logged: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT body, json_extract(source, '$.routine_id') FROM memory_entry
         WHERE kind = 'tool_activity' AND body LIKE 'mcp_request %else-mcp%' ORDER BY seq",
    )
    .fetch_all(&h.app.db.pool)
    .await
    .unwrap();
    assert_eq!(logged.len(), 2, "every call is logged: {logged:?}");
    assert!(
        logged
            .iter()
            .all(|(_, source)| source.as_deref() == Some(&routine.to_string()[..])),
        "{logged:?}"
    );
    assert!(
        logged[1].0.contains("\"effect\":\"external\"") && logged[1].0.contains("not local"),
        "{logged:?}"
    );
    common::until(
        "the check's spool is gone",
        common::poll(|| async {
            let left = std::fs::read_dir(root.path().join("home/work/.else/mcp"))
                .map_or(0, Iterator::count);
            (left == 0).then_some(())
        }),
    )
    .await;
}
