//! The host shell hook, and how ask_permission approves the commands it
//! checks.

use super::*;

const FORMAT: &str = "ssh pc 'sudo mkfs.vfat -F 32 -n MSI_BIOS /dev/sdb1'";

async fn hook(app: &TestApp, token: Option<&str>, command: &str) -> Value {
    let reply = app
        .call(
            "POST",
            "/hooks/v1/pre-tool-use",
            Some(
                json!({ "hook_event_name": "PreToolUse", "tool_name": "Bash",
                         "cwd": "/srv/bots/dev/project",
                         "tool_input": { "command": command } }),
            ),
            token,
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body
}

#[track_caller]
fn assert_denied(decision: &Value) {
    let output = &decision["hookSpecificOutput"];
    assert_eq!(output["permissionDecision"], "deny", "{decision}");
    assert!(
        output["permissionDecisionReason"]
            .as_str()
            .is_some_and(|reason| reason.contains("ask_permission")),
        "{decision}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_command_runs_only_after_the_owner_approves_it_on_a_card() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let main = app.main_bot().await;
    let (turn, token) = h
        .running(
            &main,
            &format!("{GATE_EVERY_ATTEMPT} Prepare a BIOS USB stick on pc"),
        )
        .await;

    assert_denied(&hook(app, Some(&token), FORMAT).await);
    assert_denied(&hook(app, None, FORMAT).await);
    assert_eq!(hook(app, Some(&token), "ssh pc lsblk -f").await, json!({}));

    let mislabeled = tool(
        app,
        &token,
        "ask_permission",
        json!({
        "kind": "external", "action": format!("```\n{FORMAT}\n```") }),
    )
    .await;
    assert!(
        mislabeled.code() == "INVALID_REQUEST",
        "{}",
        mislabeled.body
    );
    let ask = json!({ "kind": "destructive", "action": format!("```\n{FORMAT}\n```"),
                      "reason": "Format the USB stick",
                      "authorization": "Prepare a BIOS USB stick on pc" });
    let pending = tool(app, &token, "ask_permission", ask).await.result;
    assert_eq!(
        pending["status"], "pending",
        "the request's words do not cover a format"
    );
    let question: Uuid = pending["question_id"].as_str().unwrap().parse().unwrap();
    h.release(turn).await;
    app.wait_turn(turn, &["waiting"]).await;
    let approved = answer(app, &main, question, "approve").await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let token = h.continued(turn, &token).await;
    common::until("the approval to reach the attempt", async {
        loop {
            let delivered: Option<i32> =
                sqlx::query_scalar("SELECT consumed_attempt FROM owner_questions WHERE id = ?1")
                    .bind(question)
                    .fetch_one(&app.db.pool)
                    .await
                    .unwrap();
            if delivered.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    assert_denied(&hook(app, Some(&token), "ssh pc 'sudo mkfs.vfat /dev/sda1'").await);
    assert_eq!(hook(app, Some(&token), FORMAT).await, json!({}));
    assert_denied(&hook(app, Some(&token), FORMAT).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quoted_request_approves_a_delete_without_a_card_and_says_so() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let main = app.main_bot().await;
    let (_, token) = h
        .running(&main, &format!("{GATE} Delete ~/old-site for me"))
        .await;
    assert_denied(&hook(app, Some(&token), "rm -rf ~/old-site").await);

    let ran = tool(app, &token, "ask_permission", json!({
        "kind": "destructive", "action": "rm -rf ~/old-site", "authorization": "Delete ~/old-site"
    }))
    .await
    .result;
    assert_eq!(ran["status"], "approved", "{ran}");
    assert_eq!(ran["approved_by"], "owner_message");
    assert!(
        ran["next"].as_str().unwrap().contains("No card was shown"),
        "{ran}"
    );
    assert_eq!(
        hook(app, Some(&token), "rm -rf ~/old-site").await,
        json!({})
    );
    assert_denied(&hook(app, Some(&token), "rm -rf ~/old-site").await);
}

async fn antigravity_hook(app: &TestApp, token: Option<&str>, command: &str) -> Value {
    antigravity_hook_in(app, token, command, None).await
}

async fn antigravity_hook_in(
    app: &TestApp,
    token: Option<&str>,
    command: &str,
    cwd: Option<&str>,
) -> Value {
    let mut args = json!({ "CommandLine": command });
    if let Some(cwd) = cwd {
        args["Cwd"] = json!(cwd);
    }
    let reply = app
        .call(
            "POST",
            "/hooks/v1/antigravity/pre-tool-use?project=/srv/bots/dev/project",
            Some(
                json!({ "hookEventName": "PreToolUse", "cwd": "/srv/data/bots/dev/workspace",
                         "toolCall": { "id": "toolu_01", "name": "run_command", "args": args } }),
            ),
            token,
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_runs_a_disk_command_once_per_approval_in_its_own_hook_format() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let main = app.main_bot().await;
    let (_, token) = h
        .running(&main, &format!("{GATE} Delete ~/old-site for me"))
        .await;
    let denied = antigravity_hook(app, Some(&token), "rm -rf ~/old-site").await;
    assert_eq!(denied["decision"], "deny", "{denied}");
    assert!(
        denied["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("ask_permission")),
        "{denied}"
    );
    assert_eq!(
        antigravity_hook(app, Some(&token), "ls ~/old-site").await,
        json!({ "decision": "allow" })
    );

    let ran = tool(app, &token, "ask_permission", json!({
        "kind": "destructive", "action": "rm -rf ~/old-site", "authorization": "Delete ~/old-site"
    }))
    .await
    .result;
    assert_eq!(ran["status"], "approved", "{ran}");
    assert_eq!(
        antigravity_hook(app, Some(&token), "rm -rf ~/old-site").await,
        json!({ "decision": "allow" })
    );
    assert_eq!(
        antigravity_hook(app, Some(&token), "rm -rf ~/old-site").await["decision"],
        "deny",
        "one approval runs the command once"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_checks_a_relative_delete_where_the_tool_runs_it() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let main = app.main_bot().await;
    let (_, token) = h.running(&main, GATE).await;
    let allow = json!({ "decision": "allow" });
    assert_eq!(
        antigravity_hook_in(app, Some(&token), "rm -rf build", None).await,
        allow,
        "the private directory is the bot's own scratch space"
    );
    assert_eq!(
        antigravity_hook_in(
            app,
            Some(&token),
            "rm -rf build",
            Some("/srv/bots/dev/project/app")
        )
        .await,
        allow
    );
    let outside = antigravity_hook_in(app, Some(&token), "rm -rf build", Some("/home/me")).await;
    assert_eq!(outside["decision"], "deny", "{outside}");
    assert!(
        outside["reason"]
            .as_str()
            .unwrap()
            .contains("```\ncd /home/me && rm -rf build\n```"),
        "the card must name the directory: {outside}"
    );
    let project = antigravity_hook(app, Some(&token), "rm -rf /srv/bots/dev/project/build").await;
    assert_eq!(
        project, allow,
        "the project comes from the hook URL, not the workspace"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_approves_a_delete_only_in_the_directory_it_named() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let main = app.main_bot().await;
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let project = root.join("project");
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let request = format!("Delete build in {}", elsewhere.display());
    let (_, token) = h.running(&main, &format!("{GATE} {request}")).await;
    std::os::unix::fs::symlink(&elsewhere, project.join("link")).unwrap();
    let ask = |cwd: std::path::PathBuf| {
        let token = token.clone();
        let project = project.clone();
        async move {
            app.call(
                "POST",
                &format!(
                    "/hooks/v1/antigravity/pre-tool-use?project={}",
                    project.display()
                ),
                Some(
                    json!({ "cwd": "/srv/data/workspace", "toolCall": { "name": "run_command",
                    "args": { "CommandLine": "rm -rf build", "Cwd": cwd } } }),
                ),
                Some(&token),
            )
            .await
            .body
        }
    };
    let through_link = ask(project.join("link")).await;
    assert_eq!(
        through_link["decision"], "deny",
        "a link out of the project is outside it"
    );
    let named = format!("cd {} && rm -rf build", elsewhere.display());
    assert!(
        through_link["reason"].as_str().unwrap().contains(&named),
        "{through_link}"
    );

    let approved = tool(
        app,
        &token,
        "ask_permission",
        json!({
            "kind": "destructive", "action": format!("```\n{named}\n```"),
            "authorization": request
        }),
    )
    .await
    .result;
    assert_eq!(approved["status"], "approved", "{approved}");
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert_eq!(
        ask(other).await["decision"],
        "deny",
        "the approval names one directory"
    );
    assert_eq!(ask(elsewhere.clone()).await["decision"], "allow");
}

async fn opencode_hook(app: &TestApp, token: Option<&str>, command: &str, workdir: &str) -> Value {
    let reply = app
        .call(
            "POST",
            "/hooks/v1/opencode/pre-tool-use?project=/srv/bots/dev/project",
            Some(json!({ "command": command, "workdir": workdir })),
            token,
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_approves_a_delete_in_the_workdir_it_names() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let main = app.main_bot().await;
    let (_, token) = h
        .running(&main, &format!("{GATE} Delete build in /home/me"))
        .await;
    let outside = opencode_hook(app, Some(&token), "rm -rf build", "/home/me").await;
    assert_eq!(outside["decision"], "deny", "{outside}");
    assert!(
        outside["reason"]
            .as_str()
            .unwrap()
            .contains("```\ncd /home/me && rm -rf build\n```"),
        "the card must name the directory: {outside}"
    );
    let ran = tool(
        app,
        &token,
        "ask_permission",
        json!({
            "kind": "destructive", "action": "cd /home/me && rm -rf build",
            "authorization": "Delete build in /home/me"
        }),
    )
    .await
    .result;
    assert_eq!(ran["status"], "approved", "{ran}");
    assert_eq!(
        opencode_hook(app, Some(&token), "rm -rf build", "/home/me").await,
        json!({ "decision": "allow" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn foreground_wait_commands_are_refused_naming_host_job_while_mutations_and_host_jobs_run() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let main = app.main_bot().await;
    let (_, token) = h
        .running(&main, &format!("{GATE} Watch CI on PR 919"))
        .await;

    let claude = hook(app, Some(&token), "timeout 420 gh pr checks 919 --watch").await;
    let output = &claude["hookSpecificOutput"];
    assert_eq!(output["permissionDecision"], "deny", "{claude}");
    let reason = output["permissionDecisionReason"].as_str().unwrap();
    assert!(
        reason.contains("host_job_start") && reason.contains("host_job"),
        "{reason}"
    );

    let agy = antigravity_hook_in(
        app,
        Some(&token),
        "while true; do gh pr checks 919; sleep 10; done",
        Some("/home/me/repo"),
    )
    .await;
    assert_eq!(agy["decision"], "deny", "{agy}");
    let agy_reason = agy["reason"].as_str().unwrap();
    assert!(agy_reason.contains("host_job_start"), "{agy_reason}");
    assert!(
        !agy_reason.contains("Name its directory"),
        "wait refusals do not ask for ask_permission: {agy_reason}"
    );

    let oc = opencode_hook(app, Some(&token), "sleep 60", "/home/me/repo").await;
    assert_eq!(oc["decision"], "deny", "{oc}");
    assert!(
        oc["reason"].as_str().unwrap().contains("host_job_start"),
        "{oc}"
    );

    for allowed in [
        "cargo build",
        "git push origin main",
        "sleep 2",
        "gh pr checks 919",
    ] {
        assert_eq!(
            hook(app, Some(&token), allowed).await,
            json!({}),
            "{allowed}"
        );
    }

    let started = tool(
        app,
        &token,
        "host_job_start",
        json!({ "command": "sleep 60", "purpose": "Wait for CI on PR 919" }),
    )
    .await;
    let job_id = started.ok()["job_id"].as_str().unwrap().to_owned();
    let _ = tool(app, &token, "host_job_cancel", json!({ "job_id": job_id })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_refusal_does_not_spend_a_destructive_approval() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let main = app.main_bot().await;
    let command = "rm -rf ~/old-site && sleep 45";
    let (_, token) = h
        .running(&main, &format!("{GATE} Delete ~/old-site and wait"))
        .await;

    let ran = tool(
        app,
        &token,
        "ask_permission",
        json!({
            "kind": "destructive",
            "action": command,
            "authorization": "Delete ~/old-site and wait"
        }),
    )
    .await
    .result;
    assert_eq!(ran["status"], "approved", "{ran}");

    let refused = hook(app, Some(&token), command).await;
    let reason = refused["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap_or_default();
    assert!(reason.contains("host_job_start"), "{refused}");

    let started = tool(
        app,
        &token,
        "host_job_start",
        json!({ "command": command, "purpose": "Delete old-site and wait" }),
    )
    .await;
    let job_id = started.ok()["job_id"].as_str().unwrap().to_owned();
    let _ = tool(app, &token, "host_job_cancel", json!({ "job_id": job_id })).await;
}
