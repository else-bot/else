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
    let project = antigravity_hook(app, Some(&token), "rm -rf /srv/bots/dev/project/build").await;
    assert_eq!(
        project, allow,
        "the project comes from the hook URL, not the workspace"
    );
}
