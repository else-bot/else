use crate::common;

use axum::http::StatusCode;
use common::TestApp;
use common::recorder::{GATE, GATE_EVERY_ATTEMPT, harness, tool};
use else_api::grants::Tool;
use serde_json::{Value, json};
use uuid::Uuid;

const OLD_RULE: &str = "When: a new issue lands in Linear project ELSE\n\
    Do: start a T3 Code thread in `else` that describes the issue";
const NEW_RULE: &str = "When: a new issue lands in Linear project ELSE\n\
    Do: start a T3 Code thread in `else` with exactly `fix issue {ISSUE_ID}`\n\
    Never: add words, a title, or context to that message.";

async fn rules(app: &TestApp, bot: &str) -> Value {
    let reply = app
        .owner("GET", &format!("/v1/bots/{bot}/rules"), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body
}

async fn cards(app: &TestApp, turn: Uuid) -> Vec<Value> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT rules_update FROM items WHERE turn_id = ?1 AND rules_update IS NOT NULL
         ORDER BY seq",
    )
    .bind(turn)
    .fetch_all(&app.db.pool)
    .await
    .unwrap();
    rows.iter()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

fn update(section: &str, content: &str, words: &str) -> Value {
    json!({ "section": section, "content": content, "owner_words": words })
}

#[tokio::test]
async fn a_bot_saves_a_rule_from_the_owner_and_reads_it_verbatim_next_turn() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let main = h.app.main_bot().await;
    let (turn, token) = h.running(&main, GATE).await;

    let added = tool(
        &h.app,
        &token,
        "rules_update",
        update(
            "New Linear issue",
            OLD_RULE,
            "When a new issue comes in, start a thread.",
        ),
    )
    .await;
    added.ok();
    assert_eq!(added.result["version"], 1);
    assert_eq!(added.result["change"], "added");

    let retry = tool(
        &h.app,
        &token,
        "rules_update",
        update("new linear issue", OLD_RULE, "again"),
    )
    .await;
    assert_eq!(retry.result, json!({ "version": 1, "changed": false }));

    let words = "Just send fix issue ELSE-142, nothing else.";
    let changed = tool(
        &h.app,
        &token,
        "rules_update",
        update("New Linear issue", NEW_RULE, words),
    )
    .await;
    changed.ok();
    assert_eq!(changed.result["version"], 2);
    assert_eq!(changed.result["change"], "changed");

    let shown = cards(&h.app, turn).await;
    assert_eq!(
        shown.len(),
        2,
        "one card per saved version, none for the retry"
    );
    assert_eq!(shown[1]["owner_words"], words);
    assert_eq!(shown[1]["section"], "New Linear issue");
    let diff = shown[1]["diff"].as_array().unwrap();
    assert!(diff.contains(&json!({ "op": "remove",
        "text": "Do: start a T3 Code thread in `else` that describes the issue" })));
    assert!(diff.contains(&json!({ "op": "add",
        "text": "Do: start a T3 Code thread in `else` with exactly `fix issue {ISSUE_ID}`" })));
    assert!(diff.contains(&json!({ "op": "same",
        "text": "When: a new issue lands in Linear project ELSE" })));

    let file = rules(&h.app, &main).await;
    assert_eq!(file["version"], 2);
    assert_eq!(file["sections"][0]["title"], "New Linear issue");
    assert_eq!(file["sections"][0]["body"], NEW_RULE);
    assert_eq!(file["history"].as_array().unwrap().len(), 2);
    let snapshot = h
        .app
        .owner("GET", &format!("/v1/bots/{main}/conversation"), None)
        .await;
    assert_eq!(snapshot.body["rules_version"], 2, "{}", snapshot.body);
    let event: String = sqlx::query_scalar(
        "SELECT data FROM bot_events WHERE kind = 'bot.updated' ORDER BY seq DESC LIMIT 1",
    )
    .fetch_one(&h.app.db.pool)
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&event).unwrap()["rules_version"],
        2
    );
    h.release(turn).await;
    h.app.wait_turn(turn, &["completed"]).await;

    let (next, _) = h.running(&main, GATE).await;
    let input = &h.inputs(next).await[0];
    assert!(
        input.rules.as_deref().unwrap().contains(NEW_RULE),
        "{:?}",
        input.rules
    );
    let packets = h.packets().await;
    let packet = packets.last().unwrap();
    assert!(packet.contains("[else.bot rules]"), "{packet}");
    assert!(packet.contains("`fix issue {ISSUE_ID}`"), "{packet}");
    h.release(next).await;
}

#[tokio::test]
async fn a_saved_rule_points_the_bot_at_its_enabled_routines() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let main = h.app.main_bot().await;
    let (turn, token) = h.running(&main, GATE).await;
    let without = tool(
        &h.app,
        &token,
        "rules_update",
        update("Tone", "Do: write plainly.", "Write plainly."),
    )
    .await;
    assert!(
        without.result.get("next").is_none(),
        "no routines, no next: {}",
        without.body
    );

    let mut ids = Vec::new();
    for name in ["Growth digest", "Old digest"] {
        let created = tool(
            &h.app,
            &token,
            "routine_create",
            json!({ "name": name, "prompt": "Post detailed sections.", "cron": "0 9 * * *" }),
        )
        .await;
        created.ok();
        ids.push(created.result["routine"]["id"].as_str().unwrap().to_owned());
    }
    let paused = tool(
        &h.app,
        &token,
        "routine_update",
        json!({ "routine_id": ids[1], "enabled": false }),
    )
    .await;
    paused.ok();

    let saved = tool(
        &h.app,
        &token,
        "rules_update",
        update(
            "Digests",
            "Do: keep chat text brief; put details in a report.",
            "I'm not able to read it.",
        ),
    )
    .await;
    saved.ok();
    let next = saved.result["next"].as_str().unwrap();
    assert!(
        next.contains(&format!("\"Growth digest\" ({})", ids[0])),
        "{next}"
    );
    assert!(next.contains("routine_update"), "{next}");
    assert!(
        !next.contains("Old digest"),
        "paused routines are left out: {next}"
    );

    let removed = tool(
        &h.app,
        &token,
        "rules_update",
        update("Digests", "", "Forget the digest rule."),
    )
    .await;
    assert_eq!(removed.result["change"], "removed", "{}", removed.body);
    assert!(
        removed.result.get("next").is_none(),
        "a removed rule contradicts nothing: {}",
        removed.body
    );
    h.release(turn).await;
}

#[tokio::test]
async fn the_owner_restores_an_earlier_version_or_the_empty_file() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let main = h.app.main_bot().await;
    let (turn, token) = h.running(&main, GATE).await;
    for (content, words) in [(OLD_RULE, "first"), (NEW_RULE, "second")] {
        let saved = tool(
            &h.app,
            &token,
            "rules_update",
            update("New Linear issue", content, words),
        )
        .await;
        saved.ok();
    }
    h.release(turn).await;
    h.app.wait_turn(turn, &["completed"]).await;

    let path = format!("/v1/bots/{main}/rules/restore");
    let restored = h
        .app
        .owner("POST", &path, Some(json!({ "version": 1 })))
        .await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["version"], 3);
    let file = rules(&h.app, &main).await;
    assert_eq!(file["sections"][0]["body"], OLD_RULE);
    assert_eq!(file["history"][0]["change"], "restored");
    assert_eq!(file["history"][0]["restored_from"], 1);
    assert_eq!(file["history"][0]["author"], "owner");

    let again = h
        .app
        .owner("POST", &path, Some(json!({ "version": 1 })))
        .await;
    assert_eq!(
        again.body["version"], 3,
        "restoring the current text saves nothing"
    );

    let cleared = h
        .app
        .owner("POST", &path, Some(json!({ "version": 0 })))
        .await;
    assert_eq!(cleared.body["version"], 4);
    assert_eq!(rules(&h.app, &main).await["sections"], json!([]));

    let missing = h
        .app
        .owner("POST", &path, Some(json!({ "version": 99 })))
        .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);

    let stale = h
        .app
        .owner(
            "POST",
            &path,
            Some(json!({ "version": 1, "expected_version": 3 })),
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(rules(&h.app, &main).await["version"], 4);
    let current = h
        .app
        .owner(
            "POST",
            &path,
            Some(json!({ "version": 1, "expected_version": 4 })),
        )
        .await;
    assert_eq!(current.body["version"], 5);
}

async fn rule_rows(app: &TestApp, bot: &str) -> (Vec<Value>, Vec<Value>) {
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT data FROM bot_events WHERE bot_id = ?1 AND kind = 'item.upsert' ORDER BY seq",
    )
    .bind(bot.parse::<Uuid>().unwrap())
    .fetch_all(&app.db.pool)
    .await
    .unwrap();
    let live = events
        .iter()
        .map(|data| serde_json::from_str::<Value>(data).unwrap()["item"].clone())
        .filter(|item| item["rules_update"].is_object())
        .collect();
    let snapshot = app
        .owner("GET", &format!("/v1/bots/{bot}/conversation"), None)
        .await;
    assert_eq!(snapshot.status, StatusCode::OK, "{}", snapshot.body);
    let shown = snapshot.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["rules_update"].is_object())
        .cloned()
        .collect();
    (live, shown)
}

fn undone(row: &Value) -> Option<&Value> {
    row["rules_update"].get("undone_at")
}

#[tokio::test]
async fn undoing_a_rule_change_marks_its_row_undone_live_and_after_reload() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let main = h.app.main_bot().await;
    let (turn, token) = h.running(&main, GATE).await;
    for (section, content) in [
        ("New Linear issue", OLD_RULE),
        ("New Linear issue", NEW_RULE),
        ("Tone", "Short."),
    ] {
        let saved = tool(
            &h.app,
            &token,
            "rules_update",
            update(section, content, "remember this"),
        )
        .await;
        saved.ok();
    }
    h.release(turn).await;
    h.app.wait_turn(turn, &["completed"]).await;
    let path = format!("/v1/bots/{main}/rules/restore");
    let restore = |version: i64, expected: i64| {
        h.app.owner(
            "POST",
            &path,
            Some(json!({ "version": version, "expected_version": expected })),
        )
    };

    let stale = restore(1, 2).await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    let skipped = restore(1, 3).await;
    assert_eq!(skipped.status, StatusCode::OK, "{}", skipped.body);
    let (live, shown) = rule_rows(&h.app, &main).await;
    assert_eq!(
        live.len(),
        3,
        "neither a stale undo nor a skip back undoes a row"
    );
    assert!(shown.iter().all(|row| undone(row).is_none()), "{shown:?}");

    let (turn, token) = h.running(&main, GATE).await;
    let saved = tool(
        &h.app,
        &token,
        "rules_update",
        update(
            "Weekends",
            "Never: message me on weekends.",
            "not on weekends",
        ),
    )
    .await;
    assert_eq!(saved.result["version"], 5, "{}", saved.body);
    h.release(turn).await;
    h.app.wait_turn(turn, &["completed"]).await;
    let undo = restore(4, 5).await;
    assert_eq!(undo.status, StatusCode::OK, "{}", undo.body);

    let file = rules(&h.app, &main).await;
    assert_eq!(file["history"][0].get("undone_at"), Some(&Value::Null));
    let versions: Vec<(i64, bool)> = file["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v["version"].as_i64().unwrap(), v["undone_at"].is_string()))
        .collect();
    assert_eq!(
        versions,
        [
            (6, false),
            (5, true),
            (4, false),
            (3, false),
            (2, false),
            (1, false)
        ]
    );
    let undone_at = file["history"][1]["undone_at"].clone();
    assert_eq!(undone_at, file["history"][0]["created_at"]);

    let (live, shown) = rule_rows(&h.app, &main).await;
    let last = live.last().unwrap();
    assert_eq!(last["rules_update"]["version"], 5);
    assert_eq!(undone(last), Some(&undone_at));
    assert_eq!(shown.len(), 4);
    assert_eq!(&shown[3], last, "the reload shows what the live event did");
    assert!(shown[..3].iter().all(|row| undone(row).is_none()));

    sqlx::query("UPDATE items SET rules_update = json_remove(rules_update, '$.undone_at')")
        .execute(&h.app.db.pool)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../../migrations/0081_undone_rule_changes.sql"
    ))
    .execute(&h.app.db.pool)
    .await
    .unwrap();
    let (_, backfilled) = rule_rows(&h.app, &main).await;
    assert_eq!(
        backfilled, shown,
        "an undo saved before the stamp is backfilled"
    );
}

#[tokio::test]
async fn a_cleared_file_still_tells_the_next_turn_that_no_rules_apply() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let main = h.app.main_bot().await;
    let (turn, token) = h.running(&main, GATE).await;
    let saved = tool(
        &h.app,
        &token,
        "rules_update",
        update("New Linear issue", NEW_RULE, "send it"),
    )
    .await;
    saved.ok();
    h.release(turn).await;
    h.app.wait_turn(turn, &["completed"]).await;
    let cleared = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{main}/rules/restore"),
            Some(json!({ "version": 0 })),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.body);

    let (next, _) = h.running(&main, GATE).await;
    let packets = h.packets().await;
    let packet = packets.last().unwrap();
    assert!(packet.contains("You have no saved rules now"), "{packet}");
    assert!(!packet.contains("fix issue {ISSUE_ID}`\nNever"), "{packet}");
    h.release(next).await;
}

async fn pending_questions(app: &TestApp, bot: &str) -> Vec<Value> {
    let snapshot = app
        .owner("GET", &format!("/v1/bots/{bot}/conversation"), None)
        .await;
    assert_eq!(snapshot.status, StatusCode::OK, "{}", snapshot.body);
    snapshot.body["turns"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|turn| turn["questions"].as_array().unwrap())
        .filter(|q| q["status"] == "pending")
        .cloned()
        .collect()
}

async fn stop_task(app: &TestApp, parent: &str, root: Uuid) {
    let delegation: Uuid = sqlx::query_scalar(
        "SELECT id FROM delegations WHERE root_turn_id = ?1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(root)
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    let stopped = app
        .owner(
            "POST",
            &format!("/v1/bots/{parent}/waits/{delegation}/cancel"),
            None,
        )
        .await;
    assert_eq!(stopped.status, StatusCode::OK, "{}", stopped.body);
}

async fn delegate_task(
    h: &common::recorder::Harness,
    from: &str,
    to: &str,
    task: &str,
) -> (Uuid, Uuid, String) {
    let (root, token) = h.running(from, GATE).await;
    let pending = tool(
        &h.app,
        &token,
        "delegate",
        json!({ "target_bot_id": to, "task": task }),
    )
    .await;
    pending.ok();
    let child: Uuid = sqlx::query_scalar(
        "SELECT child_turn_id FROM delegations WHERE root_turn_id = ?1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(root)
    .fetch_one(&h.app.db.pool)
    .await
    .unwrap();
    h.release(root).await;
    let (_, child_token) = h.started(child).await;
    (root, child, child_token)
}

#[tokio::test]
async fn delegated_rule_update_opens_approval_card_and_saves_once_on_approve() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Scout").await;
    let (root, child, child_token) = delegate_task(
        &h,
        &main,
        &worker,
        &format!("{GATE_EVERY_ATTEMPT} Save the DM cap rule."),
    )
    .await;

    let instructions = else_api::providers::prompt::instructions(&h.inputs(child).await[0], "/p");
    assert!(
        instructions.contains("call rules_update") && instructions.contains("notify_owner"),
        "{instructions}"
    );

    let relayed = "Keep DMs to 3 per run.";
    let parked = tool(
        &h.app,
        &child_token,
        "rules_update",
        update("DM cap", "Do: send at most 3 DMs per run.", relayed),
    )
    .await;
    assert!(!parked.error, "{}", parked.body);
    assert_eq!(parked.result["status"], "pending");
    assert_eq!(parked.result["parked"], true);
    let question_id = parked.result["question_id"].as_str().unwrap().to_owned();
    assert_eq!(
        rules(&h.app, &worker).await["version"],
        0,
        "nothing is saved before approval"
    );

    let open = pending_questions(&h.app, &worker).await;
    assert_eq!(open.len(), 1);
    let card = &open[0];
    assert_eq!(card["id"], question_id);
    assert!(card["title"].as_str().unwrap().contains("Scout"), "{card}");
    assert!(card["title"].as_str().unwrap().contains("DM cap"), "{card}");
    assert!(
        card["context"]
            .as_str()
            .unwrap()
            .contains("not verified as your words"),
        "{card}"
    );
    assert_eq!(card["action"]["rule_update"]["bot_name"], "Scout");
    assert_eq!(card["action"]["rule_update"]["section"], "DM cap");
    assert_eq!(card["action"]["rule_update"]["relayed_words"], relayed);
    assert!(
        card["action"]["rule_update"]["diff"]
            .as_array()
            .unwrap()
            .contains(&json!({ "op": "add", "text": "Do: send at most 3 DMs per run." }))
    );

    h.release(child).await;
    h.app.wait_turn(root, &["waiting"]).await;
    h.app.wait_turn(child, &["waiting"]).await;

    else_api::db::turns::lifecycle::recover_after_restart(&h.app.db.pool)
        .await
        .unwrap();
    assert_eq!(
        rules(&h.app, &worker).await["version"],
        0,
        "restart alone saves nothing"
    );

    let answer_path = format!("/v1/bots/{worker}/questions/{question_id}/answer");
    let approved = h
        .app
        .owner("POST", &answer_path, Some(json!({ "choice": "approve" })))
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(approved.body["requeued"], true);
    assert_eq!(
        approved.body["question"]["action"]["rule_update"]["saved_version"],
        1
    );

    let again = h
        .app
        .owner("POST", &answer_path, Some(json!({ "choice": "approve" })))
        .await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert_eq!(again.body["requeued"], false);

    let saved = rules(&h.app, &worker).await;
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["sections"][0]["title"], "DM cap");
    assert_eq!(
        saved["sections"][0]["body"],
        "Do: send at most 3 DMs per run."
    );
    assert_eq!(saved["history"][0]["author"], "owner");
    assert!(
        saved["history"][0]["owner_words"]
            .as_str()
            .unwrap()
            .contains("Approved by owner")
    );
    assert_eq!(cards(&h.app, child).await.len(), 1);

    let _next_token = h.continued(child, &child_token).await;
    let continuation_input = h.inputs(child).await.pop().unwrap();
    let outcomes = else_api::providers::prompt::outcomes_block(&continuation_input);
    assert!(
        outcomes.contains("Approved and saved as version 1"),
        "{outcomes}"
    );

    h.release(child).await;
    h.app.wait_turn(child, &["completed"]).await;
    h.app.wait_turn(root, &["completed"]).await;
}

async fn grant_always_approve_rules(h: &common::recorder::Harness, from: &str, to: &str) -> String {
    let (root, child, token) = delegate_task(
        h,
        from,
        to,
        &format!("{GATE_EVERY_ATTEMPT} Save first rule."),
    )
    .await;
    let parked = tool(
        &h.app,
        &token,
        "rules_update",
        update("Tone", "Do: keep replies short.", "Keep replies short."),
    )
    .await;
    let q1 = parked.result["question_id"].as_str().unwrap().to_owned();
    h.release(child).await;
    h.app.wait_turn(root, &["waiting"]).await;
    h.app.wait_turn(child, &["waiting"]).await;

    let approved = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{to}/questions/{q1}/answer"),
            Some(json!({ "choice": "approve_rules" })),
        )
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let _ = h.continued(child, &token).await;
    h.release(child).await;
    h.app.wait_turn(child, &["completed"]).await;
    h.app.wait_turn(root, &["completed"]).await;
    format!("rules:{from}")
}

#[tokio::test]
async fn always_approve_delegated_rules_skips_next_card_and_is_revocable() {
    let h = harness(common::TestApp::builder().max_active(3)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Scout").await;
    let scope = grant_always_approve_rules(&h, &main, &worker).await;
    assert_eq!(rules(&h.app, &worker).await["version"], 1);

    let perms = h
        .app
        .owner("GET", &format!("/v1/bots/{worker}/permissions"), None)
        .await;
    assert_eq!(perms.status, StatusCode::OK, "{}", perms.body);
    let listed = perms.body["permissions"].as_array().unwrap();
    assert!(
        listed.iter().any(|p| p["scope"] == scope
            && p["target"]["scope"] == "delegated_rules"
            && p["target"]["from_bot_id"] == main),
        "{listed:?}"
    );

    let (own_turn, _) = h.running(&worker, GATE).await;
    let own_input = &h.inputs(own_turn).await[0];
    assert!(
        own_input.standing_permissions.is_empty(),
        "owner chat does not list delegated_rules as applicable: {:?}",
        own_input.standing_permissions
    );
    h.release(own_turn).await;
    h.app.wait_turn(own_turn, &["completed"]).await;

    let (root2, child2, token2) =
        delegate_task(&h, &main, &worker, &format!("{GATE} Save second rule.")).await;
    let saved = tool(
        &h.app,
        &token2,
        "rules_update",
        update("Formatting", "Do: use plain bullets.", "Use plain bullets."),
    )
    .await;
    saved.ok();
    assert_eq!(saved.result["version"], 2);
    assert_eq!(saved.result["standing_permission"], true);
    assert!(pending_questions(&h.app, &worker).await.is_empty());
    assert_eq!(cards(&h.app, child2).await.len(), 1);
    h.release(child2).await;
    h.app.wait_turn(child2, &["completed"]).await;
    h.app.wait_turn(root2, &["completed"]).await;

    let revoked = h
        .app
        .owner(
            "DELETE",
            &format!("/v1/bots/{worker}/permissions/{scope}"),
            None,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT, "{}", revoked.body);

    let (root3, child3, token3) = delegate_task(
        &h,
        &main,
        &worker,
        &format!("{GATE} Save rule after revoke."),
    )
    .await;
    let after_revoke = tool(
        &h.app,
        &token3,
        "rules_update",
        update("Links", "Do: include URLs.", "Include URLs."),
    )
    .await;
    assert_eq!(
        after_revoke.result["status"], "pending",
        "{}",
        after_revoke.body
    );
    assert_eq!(rules(&h.app, &worker).await["version"], 2);
    h.release(child3).await;
    h.app.wait_turn(root3, &["waiting"]).await;
    h.app.wait_turn(child3, &["waiting"]).await;
    stop_task(&h.app, &main, root3).await;
    h.app.wait_turn(child3, &["interrupted"]).await;
    h.app.wait_turn(root3, &["completed"]).await;
}

#[tokio::test]
async fn always_approve_delegated_rules_does_not_cover_other_bots_or_other_tools() {
    let h = harness(common::TestApp::builder().max_active(3)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Scout").await;
    let other_sender = h.app.create_bot("Marketing").await;
    let other_target = h.app.create_bot("Writer").await;
    let _ = grant_always_approve_rules(&h, &main, &worker).await;

    let (root1, child1, token1) =
        delegate_task(&h, &main, &worker, &format!("{GATE} Check other tools.")).await;
    let host_ask = tool(
        &h.app,
        &token1,
        "ask_permission",
        json!({ "kind": "destructive", "action": "rm -rf /tmp/demo" }),
    )
    .await;
    assert_eq!(host_ask.result["status"], "pending", "{}", host_ask.body);
    h.release(child1).await;
    h.app.wait_turn(root1, &["waiting"]).await;
    h.app.wait_turn(child1, &["waiting"]).await;
    stop_task(&h.app, &main, root1).await;
    h.app.wait_turn(child1, &["interrupted"]).await;
    h.app.wait_turn(root1, &["completed"]).await;

    let (root2, child2, token2) = delegate_task(
        &h,
        &other_sender,
        &worker,
        &format!("{GATE} Save marketing rule."),
    )
    .await;
    let from_other = tool(
        &h.app,
        &token2,
        "rules_update",
        update("Sign-off", "Do: sign as Scout.", "Sign as Scout."),
    )
    .await;
    assert_eq!(
        from_other.result["status"], "pending",
        "{}",
        from_other.body
    );
    assert_eq!(rules(&h.app, &worker).await["version"], 1);
    h.release(child2).await;
    h.app.wait_turn(root2, &["waiting"]).await;
    h.app.wait_turn(child2, &["waiting"]).await;
    stop_task(&h.app, &other_sender, root2).await;
    h.app.wait_turn(child2, &["interrupted"]).await;
    h.app.wait_turn(root2, &["completed"]).await;

    let (root3, child3, token3) = delegate_task(
        &h,
        &main,
        &other_target,
        &format!("{GATE} Save writer rule."),
    )
    .await;
    let to_other = tool(
        &h.app,
        &token3,
        "rules_update",
        update("Style", "Do: be concise.", "Be concise."),
    )
    .await;
    assert_eq!(to_other.result["status"], "pending", "{}", to_other.body);
    assert_eq!(rules(&h.app, &other_target).await["version"], 0);
    h.release(child3).await;
    h.app.wait_turn(root3, &["waiting"]).await;
    h.app.wait_turn(child3, &["waiting"]).await;
    stop_task(&h.app, &main, root3).await;
    h.app.wait_turn(child3, &["interrupted"]).await;
    h.app.wait_turn(root3, &["completed"]).await;
}

#[tokio::test]
async fn declining_or_stopping_a_delegated_rule_card_saves_nothing() {
    let h = harness(common::TestApp::builder().max_active(3)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Scout").await;

    let (root1, child1, token1) = delegate_task(
        &h,
        &main,
        &worker,
        &format!("{GATE_EVERY_ATTEMPT} Change tone."),
    )
    .await;
    let parked = tool(
        &h.app,
        &token1,
        "rules_update",
        update("Tone", "Do: write poems.", "Write poems."),
    )
    .await;
    let q1 = parked.result["question_id"].as_str().unwrap().to_owned();
    h.release(child1).await;
    h.app.wait_turn(root1, &["waiting"]).await;
    h.app.wait_turn(child1, &["waiting"]).await;

    let denied = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{worker}/questions/{q1}/answer"),
            Some(json!({ "choice": "deny" })),
        )
        .await;
    assert_eq!(denied.status, StatusCode::OK, "{}", denied.body);
    assert_eq!(rules(&h.app, &worker).await["version"], 0);
    let cont1 = h.continued(child1, &token1).await;
    let retry_denied = tool(
        &h.app,
        &cont1,
        "rules_update",
        update("Tone", "Do: write poems.", "Write poems."),
    )
    .await;
    assert_eq!(
        retry_denied.result["status"], "denied",
        "{}",
        retry_denied.body
    );
    assert_eq!(rules(&h.app, &worker).await["version"], 0);
    h.release(child1).await;
    h.app.wait_turn(child1, &["completed"]).await;
    h.app.wait_turn(root1, &["completed"]).await;

    let (root2, child2, token2) =
        delegate_task(&h, &main, &worker, &format!("{GATE} Stop test.")).await;
    let parked2 = tool(
        &h.app,
        &token2,
        "rules_update",
        update("Tone", "Do: yell.", "Yell."),
    )
    .await;
    assert_eq!(parked2.result["status"], "pending");
    h.release(child2).await;
    h.app.wait_turn(root2, &["waiting"]).await;
    h.app.wait_turn(child2, &["waiting"]).await;
    stop_task(&h.app, &main, root2).await;
    h.app.wait_turn(child2, &["interrupted"]).await;
    h.app.wait_turn(root2, &["completed"]).await;
    assert_eq!(rules(&h.app, &worker).await["version"], 0);
    assert!(pending_questions(&h.app, &worker).await.is_empty());
}

#[tokio::test]
async fn stale_section_refreshes_diff_without_overwriting_or_contradictory_outcomes() {
    let h = harness(common::TestApp::builder().max_active(3)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Scout").await;

    let (seed, seed_token) = h.running(&worker, GATE).await;
    tool(
        &h.app,
        &seed_token,
        "rules_update",
        update("Tone", "Do: keep replies short.", "Keep replies short."),
    )
    .await
    .ok();
    h.release(seed).await;
    h.app.wait_turn(seed, &["completed"]).await;
    assert_eq!(rules(&h.app, &worker).await["version"], 1);

    let (root, child, token) = delegate_task(
        &h,
        &main,
        &worker,
        &format!("{GATE_EVERY_ATTEMPT} Update tone."),
    )
    .await;
    let parked = tool(
        &h.app,
        &token,
        "rules_update",
        update("Tone", "Do: be ultra-brief.", "Be ultra-brief."),
    )
    .await;
    let q_stale = parked.result["question_id"].as_str().unwrap().to_owned();
    h.release(child).await;
    h.app.wait_turn(root, &["waiting"]).await;
    h.app.wait_turn(child, &["waiting"]).await;

    let cleared = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{worker}/rules/restore"),
            Some(json!({ "version": 0, "expected_version": 1 })),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.body);
    assert_eq!(rules(&h.app, &worker).await["version"], 2);

    let stale_resp = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{worker}/questions/{q_stale}/answer"),
            Some(json!({ "choice": "approve_rules" })),
        )
        .await;
    assert_eq!(
        stale_resp.status,
        StatusCode::CONFLICT,
        "{}",
        stale_resp.body
    );
    assert_eq!(stale_resp.body["error"]["code"], "rule_changed");
    assert_eq!(rules(&h.app, &worker).await["version"], 2);
    let perms = h
        .app
        .owner("GET", &format!("/v1/bots/{worker}/permissions"), None)
        .await;
    assert!(perms.body["permissions"].as_array().unwrap().is_empty());

    let open = pending_questions(&h.app, &worker).await;
    assert_eq!(open.len(), 1);
    let q_fresh = open[0]["id"].as_str().unwrap().to_owned();
    assert_ne!(q_fresh, q_stale);
    assert_eq!(open[0]["action"]["rule_update"]["change"], "added");
    assert_eq!(
        open[0]["action"]["rule_update"]["diff"],
        json!([
            { "op": "add", "text": "## Tone" },
            { "op": "add", "text": "Do: be ultra-brief." }
        ])
    );

    let approved = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{worker}/questions/{q_fresh}/answer"),
            Some(json!({ "choice": "approve" })),
        )
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(rules(&h.app, &worker).await["version"], 3);
    assert_eq!(
        rules(&h.app, &worker).await["sections"][0]["body"],
        "Do: be ultra-brief."
    );
    let _ = h.continued(child, &token).await;
    let continuation_input = h.inputs(child).await.pop().unwrap();
    let outcomes = else_api::providers::prompt::outcomes_block(&continuation_input);
    assert!(
        outcomes.contains("Approved and saved as version 3"),
        "{outcomes}"
    );
    assert!(
        !outcomes.contains("Not approved"),
        "superseded stale card must not emit a contradictory outcome: {outcomes}"
    );
    h.release(child).await;
    h.app.wait_turn(child, &["completed"]).await;
    h.app.wait_turn(root, &["completed"]).await;
}

#[tokio::test]
async fn approving_after_a_different_section_changed_keeps_both_changes() {
    let h = harness(common::TestApp::builder().max_active(3)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Scout").await;

    let (root, child, token) = delegate_task(
        &h,
        &main,
        &worker,
        &format!("{GATE_EVERY_ATTEMPT} Add DM cap."),
    )
    .await;
    let parked = tool(
        &h.app,
        &token,
        "rules_update",
        update("DM cap", "Do: at most 3 DMs per run.", "3 DMs per run."),
    )
    .await;
    let question_id = parked.result["question_id"].as_str().unwrap().to_owned();
    h.release(child).await;
    h.app.wait_turn(root, &["waiting"]).await;
    h.app.wait_turn(child, &["waiting"]).await;

    let worker_id: Uuid = worker.parse().unwrap();
    sqlx::query(
        "INSERT INTO bot_rules (bot_id, version, markdown, section, change, owner_words, author, diff)
         VALUES (?1, 1, '## Tone\nShort.\n', 'Tone', 'added', 'Be short.', 'bot', '[]')",
    )
    .bind(worker_id)
    .execute(&h.app.db.pool)
    .await
    .unwrap();

    let approved = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{worker}/questions/{question_id}/answer"),
            Some(json!({ "choice": "approve" })),
        )
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let saved = rules(&h.app, &worker).await;
    assert_eq!(saved["version"], 2);
    let titles: Vec<&str> = saved["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Tone", "DM cap"]);
    let _ = h.continued(child, &token).await;
    h.release(child).await;
    h.app.wait_turn(child, &["completed"]).await;
    h.app.wait_turn(root, &["completed"]).await;
}

#[tokio::test]
async fn typed_always_allow_answers_a_fresh_rule_card_and_ignores_a_stale_one() {
    let h = harness(common::TestApp::builder().max_active(3)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Scout").await;

    let (root1, child1, token1) = delegate_task(
        &h,
        &main,
        &worker,
        &format!("{GATE_EVERY_ATTEMPT} Save tone rule."),
    )
    .await;
    let parked1 = tool(
        &h.app,
        &token1,
        "rules_update",
        update("Tone", "Do: be direct.", "Be direct."),
    )
    .await;
    assert_eq!(parked1.result["status"], "pending");
    h.release(child1).await;
    h.app.wait_turn(root1, &["waiting"]).await;
    h.app.wait_turn(child1, &["waiting"]).await;

    let _ = h.send(&worker, "Always allow.").await;
    assert_eq!(rules(&h.app, &worker).await["version"], 1);
    let perms = h
        .app
        .owner("GET", &format!("/v1/bots/{worker}/permissions"), None)
        .await;
    let scope = format!("rules:{main}");
    assert!(
        perms.body["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["scope"] == scope),
        "{}",
        perms.body
    );
    let _ = h.continued(child1, &token1).await;
    h.release(child1).await;
    h.app.wait_turn(child1, &["completed"]).await;
    h.app.wait_turn(root1, &["completed"]).await;

    let revoked = h
        .app
        .owner(
            "DELETE",
            &format!("/v1/bots/{worker}/permissions/{scope}"),
            None,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);

    let (root2, child2, token2) = delegate_task(
        &h,
        &main,
        &worker,
        &format!("{GATE_EVERY_ATTEMPT} Update tone rule."),
    )
    .await;
    let parked2 = tool(
        &h.app,
        &token2,
        "rules_update",
        update("Tone", "Do: be super brief.", "Be super brief."),
    )
    .await;
    assert_eq!(parked2.result["status"], "pending");
    h.release(child2).await;
    h.app.wait_turn(root2, &["waiting"]).await;
    h.app.wait_turn(child2, &["waiting"]).await;

    let cleared = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{worker}/rules/restore"),
            Some(json!({ "version": 0, "expected_version": 1 })),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.body);
    assert_eq!(rules(&h.app, &worker).await["version"], 2);

    let _ = h.send(&worker, "Always allow.").await;
    assert_eq!(
        rules(&h.app, &worker).await["version"],
        2,
        "typed Always allow must not save a stale rule card"
    );
    let perms = h
        .app
        .owner("GET", &format!("/v1/bots/{worker}/permissions"), None)
        .await;
    assert!(perms.body["permissions"].as_array().unwrap().is_empty());
    let _ = h.continued(child2, &token2).await;
    h.release(child2).await;
    h.app.wait_turn(child2, &["completed"]).await;
    h.app.wait_turn(root2, &["completed"]).await;
}

#[tokio::test]
async fn stale_section_at_question_budget_withdraws_without_saving_and_requeues() {
    let h = harness(common::TestApp::builder().max_active(3)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Scout").await;
    let worker_id: Uuid = worker.parse().unwrap();

    let (seed, seed_token) = h.running(&worker, GATE).await;
    tool(
        &h.app,
        &seed_token,
        "rules_update",
        update("Tone", "Do: be concise.", "Be concise."),
    )
    .await
    .ok();
    h.release(seed).await;
    h.app.wait_turn(seed, &["completed"]).await;

    let (root, child, token) = delegate_task(
        &h,
        &main,
        &worker,
        &format!("{GATE_EVERY_ATTEMPT} Update tone."),
    )
    .await;
    let parked = tool(
        &h.app,
        &token,
        "rules_update",
        update("Tone", "Do: use bullets.", "Use bullets."),
    )
    .await;
    let q_stale = parked.result["question_id"].as_str().unwrap().to_owned();
    h.release(child).await;
    h.app.wait_turn(root, &["waiting"]).await;
    h.app.wait_turn(child, &["waiting"]).await;

    for i in 1..else_api::app::questions::MAX_PER_TURN {
        sqlx::query(
            "INSERT INTO owner_questions (id, bot_id, turn_id, attempt, kind, title, choices, status, answer, settled_at, delivered_attempt)
             VALUES (?1, ?2, ?3, 1, 'choice', ?4, '[{\"id\":\"a\",\"label\":\"Yes\"}]', 'answered', 'a', strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), 1)",
        )
        .bind(Uuid::new_v4())
        .bind(worker_id)
        .bind(child)
        .bind(format!("Prior question {i}"))
        .execute(&h.app.db.pool)
        .await
        .unwrap();
    }

    let cleared = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{worker}/rules/restore"),
            Some(json!({ "version": 0, "expected_version": 1 })),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.body);

    let stale_resp = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{worker}/questions/{q_stale}/answer"),
            Some(json!({ "choice": "approve" })),
        )
        .await;
    assert_eq!(
        stale_resp.status,
        StatusCode::CONFLICT,
        "{}",
        stale_resp.body
    );
    assert_eq!(stale_resp.body["error"]["code"], "rule_changed");
    assert_eq!(rules(&h.app, &worker).await["version"], 2);
    assert!(pending_questions(&h.app, &worker).await.is_empty());

    let _ = h.continued(child, &token).await;
    h.release(child).await;
    h.app.wait_turn(child, &["completed"]).await;
    h.app.wait_turn(root, &["completed"]).await;
}

#[tokio::test]
async fn routine_webhook_mail_and_social_origins_and_their_tasks_cannot_edit_rules() {
    let h = harness(common::TestApp::builder().max_active(3)).await;
    let main = h.app.main_bot().await;
    let worker = h.app.create_bot("Work").await;
    let main_id: Uuid = main.parse().unwrap();

    let (setup, token) = h.running(&main, GATE).await;
    let created = tool(
        &h.app,
        &token,
        "routine_create",
        json!({ "name": "Check", "prompt": format!("{GATE} Run check."), "cron": "0 9 * * *" }),
    )
    .await;
    created.ok();
    let routine_id = created.result["routine"]["id"].as_str().unwrap().to_owned();
    h.release(setup).await;
    h.app.wait_turn(setup, &["completed"]).await;

    let due: chrono::DateTime<chrono::Utc> = created.result["routine"]["next_run_at"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let admitted =
        else_api::db::routines::admit_due(&h.app.db.pool, &h.app.state.registry, None, due, 8)
            .await
            .unwrap();
    assert_eq!(admitted.queued, 1);
    h.app.scheduler.wake();
    let run_turn: Uuid =
        sqlx::query_scalar("SELECT turn_id FROM routine_runs WHERE routine_id = ?1")
            .bind(routine_id.parse::<Uuid>().unwrap())
            .fetch_one(&h.app.db.pool)
            .await
            .unwrap();
    let (_, run_token) = h.started(run_turn).await;

    let args = update("Tone", "Short.", "Be short.");
    assert_eq!(
        tool(&h.app, &run_token, "rules_update", args.clone())
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let forged_run = h.grant_with(run_turn, vec![Tool::Rules]).await;
    assert_eq!(
        tool(&h.app, &forged_run, "rules_update", args.clone())
            .await
            .code(),
        "NOT_ALLOWED"
    );

    let delegated = tool(
        &h.app,
        &run_token,
        "delegate",
        json!({ "target_bot_id": worker, "task": format!("{GATE} Save a rule.") }),
    )
    .await;
    delegated.ok();
    let routine_child: Uuid =
        sqlx::query_scalar("SELECT child_turn_id FROM delegations WHERE root_turn_id = ?1")
            .bind(run_turn)
            .fetch_one(&h.app.db.pool)
            .await
            .unwrap();
    h.release(run_turn).await;
    let (_, child_token) = h.started(routine_child).await;
    assert_eq!(
        tool(&h.app, &child_token, "rules_update", args.clone())
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let forged_child = h.grant_with(routine_child, vec![Tool::Rules]).await;
    assert_eq!(
        tool(&h.app, &forged_child, "rules_update", args.clone())
            .await
            .code(),
        "NOT_ALLOWED"
    );
    assert!(pending_questions(&h.app, &worker).await.is_empty());
    h.release(routine_child).await;
    h.app.wait_turn(routine_child, &["completed"]).await;
    h.app.wait_turn(run_turn, &["completed"]).await;

    for (label, item_kind, with_social) in [
        ("webhook", "routine", false),
        ("mail", "connector", false),
        ("social", "connector", true),
    ] {
        let (root, _) = h.running(&main, GATE).await;
        sqlx::query(
            "UPDATE items SET kind = ?2 WHERE id = (SELECT owner_item_id FROM turns WHERE id = ?1)",
        )
        .bind(root)
        .bind(item_kind)
        .execute(&h.app.db.pool)
        .await
        .unwrap();
        if with_social {
            let conn_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO social_connections (id, provider, remote_id, display_name, state,
                     credential_salt, credential)
                 VALUES (?1, 'telegram', ?2, 'Test', 'active', X'01', X'02')",
            )
            .bind(conn_id)
            .bind(format!("remote-{label}"))
            .execute(&h.app.db.pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO social_deliveries (connection_id, event_id, bot_id, trigger_id,
                     destination, message_id, turn_id)
                 VALUES (?1, ?2, ?3, ?4, 'c1', ?2, ?5)",
            )
            .bind(conn_id)
            .bind(format!("msg-{label}"))
            .bind(main_id)
            .bind(Uuid::new_v4())
            .bind(root)
            .execute(&h.app.db.pool)
            .await
            .unwrap();
        }
        let forged_root = h.grant_with(root, vec![Tool::Rules]).await;
        assert_eq!(
            tool(&h.app, &forged_root, "rules_update", args.clone())
                .await
                .code(),
            "NOT_ALLOWED",
            "direct {label}"
        );
        if !with_social {
            let forged_del = h.grant_with(root, vec![Tool::Delegate]).await;
            let del = tool(
                &h.app,
                &forged_del,
                "delegate",
                json!({ "target_bot_id": worker, "task": format!("{GATE} {label} rule") }),
            )
            .await;
            del.ok();
            let child: Uuid =
                sqlx::query_scalar("SELECT child_turn_id FROM delegations WHERE root_turn_id = ?1")
                    .bind(root)
                    .fetch_one(&h.app.db.pool)
                    .await
                    .unwrap();
            h.release(root).await;
            let (_, ctok) = h.started(child).await;
            assert_eq!(
                tool(&h.app, &ctok, "rules_update", args.clone())
                    .await
                    .status,
                StatusCode::FORBIDDEN,
                "delegated {label}"
            );
            let forged_c = h.grant_with(child, vec![Tool::Rules]).await;
            assert_eq!(
                tool(&h.app, &forged_c, "rules_update", args.clone())
                    .await
                    .code(),
                "NOT_ALLOWED",
                "forged delegated {label}"
            );
            h.release(child).await;
            h.app.wait_turn(child, &["completed"]).await;
            h.app.wait_turn(root, &["completed"]).await;
        } else {
            h.release(root).await;
            h.app.wait_turn(root, &["completed"]).await;
        }
    }
    assert_eq!(rules(&h.app, &main).await["version"], 0);
    assert_eq!(rules(&h.app, &worker).await["version"], 0);
    assert!(pending_questions(&h.app, &worker).await.is_empty());
}

#[tokio::test]
async fn a_turn_filed_under_another_bots_chat_cannot_edit_rules() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let main = h.app.main_bot().await;
    let other = h.app.create_bot("Other").await;
    let (turn, _) = h.running(&main, GATE).await;
    let own: Uuid = sqlx::query_scalar("SELECT conversation_id FROM turns WHERE id = ?1")
        .bind(turn)
        .fetch_one(&h.app.db.pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE turns SET conversation_id =
             (SELECT id FROM conversations WHERE bot_id = ?2 AND kind = 'owner')
         WHERE id = ?1",
    )
    .bind(turn)
    .bind(other.parse::<Uuid>().unwrap())
    .execute(&h.app.db.pool)
    .await
    .unwrap();
    let forged = h.grant_with(turn, vec![Tool::Rules]).await;

    let refused = tool(
        &h.app,
        &forged,
        "rules_update",
        update("Tone", "Short.", "Be short."),
    )
    .await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{}", refused.body);
    assert_eq!(rules(&h.app, &main).await["version"], 0);
    assert_eq!(rules(&h.app, &other).await["version"], 0);

    sqlx::query("UPDATE turns SET conversation_id = ?2 WHERE id = ?1")
        .bind(turn)
        .bind(own)
        .execute(&h.app.db.pool)
        .await
        .unwrap();
    h.release(turn).await;
}

#[tokio::test]
async fn an_owner_answer_lets_the_delegated_bot_save_its_rule_in_the_owners_words() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let manager = h.app.main_bot().await;
    let scout = h.app.create_bot("Scout").await;
    let (root, token) = h.running(&manager, GATE_EVERY_ATTEMPT).await;
    let asked = tool(
        &h.app,
        &token,
        "ask_owner",
        json!({ "question": "Scout's DM cap?", "choices": ["Keep 1 per run", "3 per run, 20 per 24h"] }),
    )
    .await;
    let question = asked.result["question_id"].as_str().unwrap().to_owned();
    h.release(root).await;
    h.app.wait_turn(root, &["waiting"]).await;
    let chosen = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{manager}/questions/{question}/answer"),
            Some(json!({ "choice": "b" })),
        )
        .await;
    assert_eq!(chosen.status, StatusCode::OK, "{}", chosen.body);
    let token = h.continued(root, &token).await;
    let pending = tool(
        &h.app,
        &token,
        "delegate",
        json!({
            "target_bot_id": scout,
            "task": format!("{GATE} Replace your DM cap rule with 3 per run, 20 per 24h."),
            "owner_answer": question,
        }),
    )
    .await;
    pending.ok();
    let child: Uuid =
        sqlx::query_scalar("SELECT child_turn_id FROM delegations WHERE root_turn_id = ?1")
            .bind(root)
            .fetch_one(&h.app.db.pool)
            .await
            .unwrap();
    h.release(root).await;

    let (_, child_token) = h.started(child).await;
    let instructions = else_api::providers::prompt::instructions(&h.inputs(child).await[0], "/p");
    assert!(
        instructions.contains("your own routines and rules"),
        "{instructions}"
    );
    let saved = tool(
        &h.app,
        &child_token,
        "rules_update",
        update(
            "DM cap",
            "Do: send at most 3 DMs per run and 20 per rolling 24h.",
            "Marketing Manager said the owner wants 3 per run.",
        ),
    )
    .await;
    saved.ok();
    assert_eq!(saved.result["version"], 1, "{}", saved.body);
    assert_eq!(cards(&h.app, child).await.len(), 1);
    let chat = h
        .app
        .owner("GET", &format!("/v1/bots/{scout}/conversation"), None)
        .await;
    let card = chat.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["rules_update"].is_object())
        .unwrap_or_else(|| panic!("no rules card in Scout's chat: {}", chat.body));
    assert_eq!(card["rules_update"]["section"], "DM cap");
    h.release(child).await;
    h.app.wait_turn(child, &["completed"]).await;

    let saved = rules(&h.app, &scout).await;
    assert_eq!(saved["sections"][0]["title"], "DM cap");
    assert_eq!(
        saved["history"][0]["owner_words"], "3 per run, 20 per 24h",
        "the owner's verified pick, not the words the task relayed"
    );
    assert_eq!(rules(&h.app, &manager).await["version"], 0);
}

#[tokio::test]
async fn invalid_rules_are_refused_without_a_version() {
    let h = harness(common::TestApp::builder().max_active(2)).await;
    let main = h.app.main_bot().await;
    let (turn, token) = h.running(&main, GATE).await;
    for args in [
        json!({ "section": "Tone", "content": "Short." }),
        update("", "Short.", "x"),
        update("# Tone", "Short.", "x"),
        update("Tone", "Short.\n## Other\nx", "x"),
        update("Tone", "Short.", "   "),
        update("Tone", &"a".repeat(4_001), "x"),
        update("Tone", &"a".repeat(801), "x"),
        update("Missing", "", "remove it"),
    ] {
        let called = tool(&h.app, &token, "rules_update", args.clone()).await;
        assert!(called.error, "{args}: {}", called.body);
    }
    assert_eq!(rules(&h.app, &main).await["version"], 0);
    assert!(cards(&h.app, turn).await.is_empty());
    h.release(turn).await;
}
