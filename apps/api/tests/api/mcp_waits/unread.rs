//! The owner's unread state for replies of a turn parked on its waits.

use super::*;

async fn read_state(app: &TestApp, bot: &str) -> Value {
    let reply = app.owner("GET", &format!("/v1/bots/{bot}"), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body["bot"]["read_state"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_reply_before_the_turn_parks_again_is_unread() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("job");
    std::fs::write(&state, "working").unwrap();
    let main = app.main_bot().await;
    let (turn, token) = h.running(&main, GATE_EVERY_ATTEMPT).await;
    tool(app, &token, "mcp_install", install(&state)).await.ok();
    let parked = tool(app, &token, "mcp_wait", wait_args()).await;
    assert_eq!(parked.result["status"], "waiting", "{}", parked.body);
    h.release(turn).await;
    app.wait_turn(turn, &["waiting"]).await;

    let first = read_state(app, &main).await;
    assert_eq!(first["latest"]["turn_id"], turn.to_string(), "{first}");
    assert_eq!(first["unread"], true, "{first}");
    assert_eq!(first["unread_replies"], 1, "{first}");
    let read = app
        .owner(
            "POST",
            &format!("/v1/bots/{main}/read"),
            Some(json!({"action": "through", "position": first["latest"]["position"]})),
        )
        .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);

    std::fs::write(dir.path().join("job.WEB-286"), "working").unwrap();
    std::fs::write(&state, "result_available").unwrap();
    check_now(app).await;
    let token = h.continued(turn, &token).await;
    let mut deploy = wait_args();
    deploy["arguments"]["taskId"] = json!("WEB-286");
    let parked = tool(app, &token, "mcp_wait", deploy).await;
    assert_eq!(parked.result["status"], "waiting", "{}", parked.body);
    h.release(turn).await;
    rests_after(app, turn, 2, "waiting", "the reply parks on a new wait").await;

    let second = read_state(app, &main).await;
    assert_ne!(
        second["latest"]["item_id"], first["latest"]["item_id"],
        "{second}"
    );
    assert_eq!(second["unread"], true, "{second}");
    assert_eq!(second["unread_replies"], 1, "{second}");
}
