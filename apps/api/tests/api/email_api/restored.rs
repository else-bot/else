//! An inbox a restore paused, and the owner resuming it.

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_resumes_an_inbox_a_restore_paused() {
    let h =
        recorder::harness(common::TestApp::builder().mail(Arc::new(QuietInbox::default()))).await;
    let app = &h.app;
    let bot = app.main_bot().await;
    let bot_id: Uuid = bot.parse().unwrap();
    let account = account(app).await;
    store::set_permissions(&app.db.pool, account.id, bot_id, &permissions())
        .await
        .unwrap();
    store::restore_passive(&mut app.db.pool.acquire().await.unwrap())
        .await
        .unwrap();
    let (_, token) = h
        .running(&bot, &format!("{GATE_EVERY_ATTEMPT} Check my inbox."))
        .await;
    let folders = json!({"account_id":account.id,"command":{"operation":"folders"}});

    let refused = tool(app, &token, "mail_action", folders.clone()).await;
    assert!(refused.error, "{}", refused.body);
    let refusal = refused.body.to_string();
    assert!(refusal.contains("mail_account_paused"), "{refusal}");
    assert!(
        refusal.contains("resumes it in Settings, Email"),
        "{refusal}"
    );

    let listed = tool(app, &token, "mail_accounts", json!({})).await;
    assert!(
        listed.result["accounts"][0]["next"]
            .as_str()
            .is_some_and(|next| next.contains("resumes it in Settings, Email")),
        "{}",
        listed.body
    );
    assert_eq!(
        (
            &listed.result["accounts"][0]["state"],
            &listed.result["accounts"][0]["health"]
        ),
        (&json!("paused"), &json!("restored")),
        "{}",
        listed.body
    );

    let connect = tool(
        app,
        &token,
        "mail_connect",
        json!({"provider":"gmail","address":"bot@example.com"}),
    )
    .await;
    assert_eq!(connect.result["status"], "paused", "{}", connect.body);

    let path = format!("/v1/connectors/email/accounts/{}", account.id);
    let as_bot = app
        .call("PATCH", &path, Some(json!({"active":true})), Some(&token))
        .await;
    assert_eq!(as_bot.status, StatusCode::FORBIDDEN, "{}", as_bot.body);
    assert_eq!(
        store::account(&app.db.pool, account.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AccountState::Paused,
        "a bot cannot resume an inbox"
    );

    let resumed = app
        .owner("PATCH", &path, Some(json!({"active":true})))
        .await;
    assert_eq!(resumed.status, StatusCode::OK, "{}", resumed.body);
    assert_eq!(resumed.body["account"]["state"], "active");
    assert_eq!(resumed.body["account"]["health"], "unknown");

    let done = tool(app, &token, "mail_action", folders).await;
    assert!(!done.error, "{}", done.body);
    let kept = store::permissions(&app.db.pool, account.id, bot_id)
        .await
        .unwrap()
        .expect("the bot keeps its access");
    assert!(
        kept.read && kept.write && kept.send && kept.wake,
        "the bot's access and wake survive the resume: {kept:?}"
    );
}

#[tokio::test]
async fn resuming_keeps_a_rejected_sign_in_so_the_owner_is_asked_again() {
    let app = common::TestApp::builder()
        .mail(Arc::new(QuietInbox::default()))
        .start()
        .await;
    let account = account(&app).await;
    assert!(
        store::set_health(
            &app.db.pool,
            account.id,
            account.generation,
            &Health::ReauthenticationRequired
        )
        .await
        .unwrap()
    );
    store::set_active(&app.db.pool, account.id, false)
        .await
        .unwrap();
    let resumed = store::set_active(&app.db.pool, account.id, true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (resumed.state, resumed.health),
        (AccountState::Active, Health::ReauthenticationRequired)
    );
}
