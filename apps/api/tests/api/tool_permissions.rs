use crate::common;

use axum::http::StatusCode;
use common::recorder::{self, GATE, GATE_EVERY_ATTEMPT, Harness, tool};
use serde_json::{Value, json};

pub(super) const SERVER: &str = r#"
import json, os, sys, time
calls = 0
for line in sys.stdin:
    m = json.loads(line)
    if 'id' not in m: continue
    if m['method'] == 'initialize':
        r = {'protocolVersion': m['params']['protocolVersion'], 'serverInfo': {'name':'tickets','version':'1'}, 'capabilities':{'tools':{}}}
    elif m['method'] == 'tools/list':
        r = {'tools':[{'name':n,'inputSchema':{'type':'object'}} for n in ['create_ticket','delete_ticket']]}
    elif m['method'] == 'tools/call':
        calls += 1
        r = {'content':[{'type':'text','text':json.dumps({'calls':calls,'arguments':m['params']['arguments']})}]}
        if m['params']['arguments'].get('title') == 'Fail': r['isError'] = True
        if m['params']['arguments'].get('title') == 'Slow':
            marker = m['params']['arguments']['marker']
            open(marker, 'w').close()
            while not os.path.exists(marker + '.go'): time.sleep(0.02)
    else: r = {}
    print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':r}), flush=True)
"#;

fn target() -> Value {
    json!({"scope":"mcp_tool", "mcp_id":"tickets", "tool":"create_ticket", "kind":"external"})
}

pub(super) fn create(effect: &str, title: &str) -> Value {
    json!({"id":"tickets", "method":"tools/call", "params":{"name":"create_ticket",
        "arguments":{"title":title}}, "effect":effect, "purpose":"Create a ticket"})
}

async fn setup() -> (Harness, String, uuid::Uuid, String) {
    let h = recorder::harness(common::TestApp::builder()).await;
    let bot = h.app.main_bot().await;
    let (turn, token) = h.running(&bot, GATE_EVERY_ATTEMPT).await;
    let installed = tool(
        &h.app,
        &token,
        "mcp_install",
        json!({"id":"tickets", "name":"Tickets",
        "description":"Disposable ticket board", "skill":"Create tickets on request.",
        "documentation":"Use tools/list.", "config":{"type":"stdio", "command":"python3",
        "args":["-u", "-c", SERVER]}}),
    )
    .await;
    installed.ok();
    (h, bot, turn, token)
}

/// Stop `turn` with the owner's Stop, so the next message starts a request
/// of its own instead of joining it.
async fn stop(h: &Harness, bot: &str, turn: uuid::Uuid) {
    let stopped = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{bot}/cancel"),
            Some(json!({ "request_id": uuid::Uuid::new_v4() })),
        )
        .await;
    assert!(stopped.status.is_success(), "{}", stopped.body);
    h.app
        .wait_turn(turn, &["completed", "failed", "interrupted", "uncertain"])
        .await;
}

pub(super) fn executed(called: &recorder::Called, title: &str) {
    assert_eq!(called.status, StatusCode::OK, "{}", called.body);
    called.ok();
    let body: Value = serde_json::from_str(
        called.result["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["arguments"]["title"], title);
    assert!(called.result.get("parked").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn routine_ticket_batch_runs_without_cards_but_deletion_still_waits() {
    let (h, bot, turn, token) = setup().await;
    for title in ["News crashes", "TradingView crash", "Binance TP/SL"] {
        executed(
            &tool(&h.app, &token, "mcp_request", create("local", title)).await,
            title,
        );
    }
    let conversation = h
        .app
        .owner("GET", &format!("/v1/bots/{bot}/conversation"), None)
        .await;
    assert_eq!(conversation.status, StatusCode::OK);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM owner_questions WHERE turn_id = ?1")
        .bind(turn)
        .fetch_one(&h.app.db.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let delete = tool(
        &h.app,
        &token,
        "mcp_request",
        json!({"id":"tickets", "method":"tools/call",
        "params":{"name":"delete_ticket","arguments":{"id":"WEB-277"}},
        "effect":"destructive", "purpose":"Delete a ticket"}),
    )
    .await;
    assert_eq!(delete.result["status"], "pending");
    assert_eq!(delete.result["parked"], true);
    h.release(turn).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn always_allow_survives_new_requests_and_is_revocable_without_regrant_on_retry() {
    let (h, bot, turn, token) = setup().await;
    let pending = tool(&h.app, &token, "mcp_request", create("external", "First")).await;
    let question = pending.result["question_id"].as_str().unwrap();
    let answered = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{bot}/questions/{question}/answer"),
            Some(json!({"choice":"approve_tool"})),
        )
        .await;
    assert_eq!(answered.status, StatusCode::OK, "{}", answered.body);
    h.release(turn).await;
    h.app
        .wait_turn(turn, &["waiting", "running", "completed"])
        .await;
    stop(&h, &bot, turn).await;
    let authorization = "Always approve ticket creation.";
    let (next, token) = h.running(&bot, &format!("{GATE} {authorization}")).await;
    executed(
        &tool(&h.app, &token, "mcp_request", create("external", "Second")).await,
        "Second",
    );
    executed(
        &tool(&h.app, &token, "mcp_request", create("external", "Third")).await,
        "Third",
    );
    let confirmed = tool(
        &h.app,
        &token,
        "confirm_permission",
        json!({"target":target(), "authorization":authorization}),
    )
    .await;
    assert_eq!(confirmed.result["status"], "approved", "{}", confirmed.body);
    let listed = h
        .app
        .owner("GET", &format!("/v1/bots/{bot}/permissions"), None)
        .await;
    assert_eq!(listed.body["permissions"][0]["target"], target());
    let scope = listed.body["permissions"][0]["scope"].as_str().unwrap();
    let revoked = h
        .app
        .owner(
            "DELETE",
            &format!("/v1/bots/{bot}/permissions/{scope}"),
            None,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    let retry = tool(
        &h.app,
        &token,
        "confirm_permission",
        json!({"target":target(), "authorization":authorization}),
    )
    .await;
    assert_eq!(retry.result["status"], "revoked");
    let again = tool(&h.app, &token, "mcp_request", create("external", "Fourth")).await;
    assert_eq!(again.result["status"], "pending");
    h.release(next).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_can_remember_ticket_creation_after_a_skipped_card_without_approving_deletion() {
    let (h, bot, turn, token) = setup().await;
    let pending = tool(
        &h.app,
        &token,
        "mcp_request",
        create("external", "TradingView"),
    )
    .await;
    let authorization = "You remember to approve all tasks creations that's fine";
    let next = h.send(&bot, &format!("{GATE} {authorization}")).await;
    let steered_into: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT into_turn_id FROM turn_steers WHERE turn_id = ?1")
            .bind(next)
            .fetch_optional(&h.app.db.pool)
            .await
            .unwrap();
    assert_eq!(steered_into, Some(turn), "the message joins the reply");
    h.release(turn).await;
    let token = h.continued(turn, &token).await;
    let remembered = tool(
        &h.app,
        &token,
        "confirm_permission",
        json!({
            "target":target(), "authorization":authorization,
        }),
    )
    .await;
    assert_eq!(
        remembered.result["status"], "approved",
        "{}",
        remembered.body
    );
    let status: String = sqlx::query_scalar("SELECT status FROM owner_questions WHERE id = ?1")
        .bind(
            pending.result["question_id"]
                .as_str()
                .unwrap()
                .parse::<uuid::Uuid>()
                .unwrap(),
        )
        .fetch_one(&h.app.db.pool)
        .await
        .unwrap();
    assert_eq!(status, "skipped");
    executed(
        &tool(
            &h.app,
            &token,
            "mcp_request",
            create("external", "TradingView"),
        )
        .await,
        "TradingView",
    );
    let mut deletion = create("destructive", "Do not delete");
    deletion["params"]["name"] = json!("delete_ticket");
    let blocked = tool(&h.app, &token, "mcp_request", deletion).await;
    assert_eq!(blocked.result["status"], "pending");
    h.release(turn).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_grants_require_current_owner_words_and_do_not_cover_other_bots_or_effects() {
    let (h, bot, turn, _) = setup().await;
    stop(&h, &bot, turn).await;
    let authorization = "Always approve ticket creation.";
    let (next, token) = h.running(&bot, &format!("{GATE} {authorization}")).await;
    let forged = tool(
        &h.app,
        &token,
        "confirm_permission",
        json!({
            "target":target(), "authorization":"Always approve payments.",
        }),
    )
    .await;
    assert_eq!(forged.code(), "NOT_AUTHORIZED");
    let confirmed = tool(
        &h.app,
        &token,
        "confirm_permission",
        json!({
            "target":target(), "authorization":authorization,
        }),
    )
    .await;
    assert_eq!(confirmed.result["status"], "approved");
    let other = h.app.create_bot("Other").await;
    let (other_turn, other_token) = h.running(&other, GATE).await;
    let blocked = tool(
        &h.app,
        &other_token,
        "mcp_request",
        create("external", "Other bot"),
    )
    .await;
    assert_eq!(blocked.result["status"], "pending");
    let blocked = tool(
        &h.app,
        &token,
        "mcp_request",
        create("destructive", "Other effect"),
    )
    .await;
    assert_eq!(blocked.result["status"], "pending");
    for turn in [next, other_turn] {
        h.release(turn).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_grant_for_mcp_work_redirects_to_the_tool_grant() {
    let (h, bot, turn, _) = setup().await;
    stop(&h, &bot, turn).await;
    let authorization = "Always allow creating tickets with the Tickets MCP.";
    let (first, token) = h.running(&bot, &format!("{GATE} {authorization}")).await;
    let task = |covers: Value| {
        let token = token.clone();
        let h = &h;
        async move {
            let mut target = json!({"scope":"task", "task":"Create tickets",
                "target":"Tickets MCP create_ticket", "kind":"external"});
            if !covers.is_null() {
                target["covers"] = covers;
            }
            tool(
                &h.app,
                &token,
                "confirm_permission",
                json!({"target":target, "authorization":authorization}),
            )
            .await
        }
    };
    for covers in [Value::Null, json!("mcp"), json!("both"), json!(["host"])] {
        let refused = task(covers.clone()).await;
        assert!(refused.error, "{covers}: {}", refused.body);
        assert!(
            refused.result["error"]
                .as_str()
                .unwrap()
                .starts_with("INVALID_COVERS"),
            "{covers}: {}",
            refused.body
        );
        let next = refused.result["next"].as_str().unwrap();
        assert!(
            next.contains("never covers MCP tools/call") && next.contains("mcp_tool"),
            "{next}"
        );
    }
    let listed = h
        .app
        .owner("GET", &format!("/v1/bots/{bot}/permissions"), None)
        .await;
    assert_eq!(listed.body["permissions"], json!([]), "nothing was saved");
    let host = task(json!("host")).await;
    assert_eq!(host.result["status"], "approved", "{}", host.body);
    let next = host.result["next"].as_str().unwrap();
    assert!(next.contains("MCP tools/call are not covered"), "{next}");
    let uncovered = tool(&h.app, &token, "mcp_request", create("external", "First")).await;
    assert_eq!(
        uncovered.result["status"], "pending",
        "a task grant never matches an MCP call: {}",
        uncovered.body
    );
    stop(&h, &bot, first).await;
    let (second, token) = h.running(&bot, &format!("{GATE} {authorization}")).await;
    let confirmed = tool(
        &h.app,
        &token,
        "confirm_permission",
        json!({"target":target(), "authorization":authorization}),
    )
    .await;
    assert_eq!(confirmed.result["status"], "approved", "{}", confirmed.body);
    executed(
        &tool(&h.app, &token, "mcp_request", create("external", "Later")).await,
        "Later",
    );
    let mut deletion = create("external", "Other tool");
    deletion["params"]["name"] = json!("delete_ticket");
    let other = tool(&h.app, &token, "mcp_request", deletion).await;
    assert_eq!(other.result["status"], "pending", "{}", other.body);
    h.release(second).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delegated_work_uses_the_bots_saved_tool_permission_and_offers_another() {
    let (h, _, turn, token) = setup().await;
    let worker = h.app.create_bot("Worker").await;
    let authorization = "Always approve ticket creation.";
    let (worker_turn, worker_token) = h.running(&worker, &format!("{GATE} {authorization}")).await;
    let confirmed = tool(
        &h.app,
        &worker_token,
        "confirm_permission",
        json!({
            "target":target(), "authorization":authorization,
        }),
    )
    .await;
    assert_eq!(confirmed.result["status"], "approved");
    h.release(worker_turn).await;
    h.app.wait_turn(worker_turn, &["completed"]).await;
    let delegated = tool(
        &h.app,
        &token,
        "delegate",
        json!({
            "target_bot_id":worker, "task":format!("{GATE} Create a ticket"),
        }),
    )
    .await;
    delegated.ok();
    let task: uuid::Uuid = delegated.result["task_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let child: uuid::Uuid =
        sqlx::query_scalar("SELECT child_turn_id FROM delegations WHERE id = ?1")
            .bind(task)
            .fetch_one(&h.app.db.pool)
            .await
            .unwrap();
    let (_, child_token) = h.started(child).await;
    executed(
        &tool(
            &h.app,
            &child_token,
            "mcp_request",
            create("external", "Delegated"),
        )
        .await,
        "Delegated",
    );
    let mut deletion = create("destructive", "Old");
    deletion["params"]["name"] = json!("delete_ticket");
    let blocked = tool(&h.app, &child_token, "mcp_request", deletion).await;
    assert_eq!(blocked.result["status"], "pending", "{}", blocked.body);
    let question: uuid::Uuid = blocked.result["question_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let choices: String = sqlx::query_scalar("SELECT choices FROM owner_questions WHERE id = ?1")
        .bind(question)
        .fetch_one(&h.app.db.pool)
        .await
        .unwrap();
    let ids: Vec<String> = serde_json::from_str::<Vec<serde_json::Value>>(&choices)
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        ids,
        ["approve", "deny", "approve_tool"],
        "a delegated task may offer only the tool grant"
    );
    for turn in [turn, worker_turn, child] {
        h.release(turn).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn approval_cards_keep_tool_identity_visible_with_a_maximum_length_context() {
    let (h, bot, turn, token) = setup().await;
    let mut args = create("external", "TradingView");
    args["context"] = json!("é".repeat(2000));
    let pending = tool(&h.app, &token, "mcp_request", args).await;
    assert_eq!(pending.result["status"], "pending", "{}", pending.body);
    let question = pending.result["question_id"].as_str().unwrap();
    let shown = h
        .app
        .owner("GET", &format!("/v1/bots/{bot}/conversation"), None)
        .await;
    assert_eq!(shown.status, StatusCode::OK);
    let context: String = sqlx::query_scalar("SELECT context FROM owner_questions WHERE id = ?1")
        .bind(question.parse::<uuid::Uuid>().unwrap())
        .fetch_one(&h.app.db.pool)
        .await
        .unwrap();
    assert!(context.starts_with("MCP: tickets / create_ticket (external)\n"));
    assert!(context.len() <= 4000);
    h.release(turn).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_an_integration_revokes_its_saved_tool_permissions() {
    let (h, bot, turn, _) = setup().await;
    stop(&h, &bot, turn).await;
    let authorization = "Always approve ticket creation.";
    let (next, token) = h.running(&bot, &format!("{GATE} {authorization}")).await;
    let confirmed = tool(
        &h.app,
        &token,
        "confirm_permission",
        json!({
            "target":target(), "authorization":authorization,
        }),
    )
    .await;
    assert_eq!(confirmed.result["status"], "approved");
    let removed = h
        .app
        .owner("DELETE", "/v1/settings/mcp/tickets", None)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    let listed = h
        .app
        .owner("GET", &format!("/v1/bots/{bot}/permissions"), None)
        .await;
    assert_eq!(listed.body["permissions"], json!([]));
    h.release(next).await;
}

#[tokio::test]
async fn migration_preserves_existing_destructive_permissions() {
    let db = common::TestDb::empty().await;
    let old = tempfile::tempdir().unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_str().unwrap() < "0021" {
            std::fs::copy(entry.path(), old.path().join(entry.file_name())).unwrap();
        }
    }
    sqlx::migrate::Migrator::new(old.path())
        .await
        .unwrap()
        .run(&db.pool)
        .await
        .unwrap();
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let bot: uuid::Uuid = sqlx::query_scalar("SELECT default_bot_id FROM installation")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO bot_permissions (bot_id, scope, granted_at) VALUES (?1, 'destructive', '2026-11-06T00:00:00+00:00')")
        .bind(bot).execute(&db.pool).await.unwrap();
    else_api::db::migrate(&db.pool).await.unwrap();
    let saved = else_api::db::owner_questions::permissions(&db.pool, bot)
        .await
        .unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].scope, "destructive");
    assert_eq!(
        saved[0].granted_at.to_rfc3339(),
        "2026-11-06T00:00:00+00:00"
    );
    assert!(
        else_api::db::owner_questions::has_permission(
            &mut db.pool.acquire().await.unwrap(),
            bot,
            "destructive",
        )
        .await
        .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_a_tool_grant_does_not_leave_a_used_approval_available_to_replay() {
    let (h, bot, turn, token) = setup().await;
    let args = create("external", "TradingView");
    let pending = tool(&h.app, &token, "mcp_request", args.clone()).await;
    let question = pending.result["question_id"].as_str().unwrap();
    let answered = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{bot}/questions/{question}/answer"),
            Some(json!({"choice":"approve_tool"})),
        )
        .await;
    assert_eq!(answered.status, StatusCode::OK);
    h.release(turn).await;
    let continued = h.continued(turn, &token).await;
    executed(
        &tool(&h.app, &continued, "mcp_request", args.clone()).await,
        "TradingView",
    );
    let listed = h
        .app
        .owner("GET", &format!("/v1/bots/{bot}/permissions"), None)
        .await;
    let scope = listed.body["permissions"][0]["scope"].as_str().unwrap();
    let revoked = h
        .app
        .owner(
            "DELETE",
            &format!("/v1/bots/{bot}/permissions/{scope}"),
            None,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    let replay = tool(&h.app, &continued, "mcp_request", args).await;
    assert_eq!(replay.result["status"], "pending", "{}", replay.body);
    h.release(turn).await;
}

fn batch(calls: Value) -> Value {
    json!({"id":"tickets", "method":"tools/call", "calls":calls, "purpose":"Sort the board"})
}

fn ticket(name: &str, title: &str, effect: &str) -> Value {
    json!({"name":name, "arguments":{"title":title}, "effect":effect})
}

/// The upstream call counter and arguments of one batch entry.
fn ran(entry: &Value) -> (u64, Value) {
    let body: Value =
        serde_json::from_str(entry["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    (
        body["calls"].as_u64().unwrap(),
        body["arguments"]["title"].clone(),
    )
}

async fn choices(h: &Harness, question: uuid::Uuid) -> String {
    sqlx::query_scalar("SELECT choices FROM owner_questions WHERE id = ?1")
        .bind(question)
        .fetch_one(&h.app.db.pool)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_external_call_parks_its_whole_batch_on_one_card_and_nothing_runs_before_approval() {
    let (h, bot, turn, token) = setup().await;
    let long = "n".repeat(100);
    let crowded: Vec<Value> = (0..40).map(|_| ticket(&long, "x", "destructive")).collect();
    let refused = tool(&h.app, &token, "mcp_request", batch(json!(crowded))).await;
    assert!(refused.error, "{}", refused.body);
    assert!(refused.body.to_string().contains("Split the batch"));
    let calls = batch(json!([
        ticket("create_ticket", "Read first", "local"),
        ticket("create_ticket", "Announce", "external"),
        ticket("delete_ticket", "Old", "destructive"),
    ]));
    let pending = tool(&h.app, &token, "mcp_request", calls.clone()).await;
    assert_eq!(pending.result["status"], "pending", "{}", pending.body);
    assert_eq!(pending.result["kind"], "external");
    let question: uuid::Uuid = pending.result["question_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let (cards, context): (i64, String) =
        sqlx::query_as("SELECT count(*), max(context) FROM owner_questions WHERE turn_id = ?1")
            .bind(turn)
            .fetch_one(&h.app.db.pool)
            .await
            .unwrap();
    assert_eq!(cards, 1);
    assert_eq!(
        context,
        "MCP: tickets, 3 calls\n\
         1. create_ticket (local) {\"title\":\"Read first\"}\n\
         2. create_ticket (external) {\"title\":\"Announce\"}\n\
         3. delete_ticket (destructive) {\"title\":\"Old\"}"
    );
    assert!(
        !choices(&h, question).await.contains("approve_tool"),
        "calls of two tools share no standing grant"
    );
    h.release(turn).await;
    h.app.wait_turn(turn, &["waiting"]).await;
    let approved = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{bot}/questions/{question}/answer"),
            Some(json!({"choice":"approve"})),
        )
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let token = h.continued(turn, &token).await;
    let changed = batch(json!([
        ticket("create_ticket", "Read first", "local"),
        ticket("create_ticket", "Announce", "external"),
        ticket("delete_ticket", "Everything", "destructive"),
    ]));
    let again = tool(&h.app, &token, "mcp_request", changed).await;
    assert_eq!(
        again.result["status"], "pending",
        "an unused approval covers only the exact batch: {}",
        again.body
    );
    let second: uuid::Uuid = again.result["question_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    h.release(turn).await;
    h.app.wait_turn(turn, &["waiting"]).await;
    let denied = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{bot}/questions/{second}/answer"),
            Some(json!({"choice":"deny"})),
        )
        .await;
    assert_eq!(denied.status, StatusCode::OK, "{}", denied.body);
    let token = h.continued(turn, &token).await;
    let done = tool(&h.app, &token, "mcp_request", calls).await;
    done.ok();
    let results = done.result["results"].as_array().unwrap();
    let order: Vec<(u64, Value)> = results.iter().map(ran).collect();
    assert_eq!(
        order,
        [
            (1, json!("Read first")),
            (2, json!("Announce")),
            (3, json!("Old"))
        ],
        "nothing ran before approval, then every call ran in order"
    );
    h.release(turn).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_of_one_approved_tool_offers_and_uses_that_tools_grant() {
    let (h, bot, turn, token) = setup().await;
    let creations = |a: &str, b: &str| {
        batch(json!([
            ticket("create_ticket", a, "external"),
            ticket("create_ticket", "Lookup", "local"),
            ticket("create_ticket", b, "external"),
        ]))
    };
    let pending = tool(&h.app, &token, "mcp_request", creations("A", "B")).await;
    let question: uuid::Uuid = pending.result["question_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(choices(&h, question).await.contains("approve_tool"));
    h.release(turn).await;
    h.app.wait_turn(turn, &["waiting"]).await;
    let approved = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{bot}/questions/{question}/answer"),
            Some(json!({"choice":"approve_tool"})),
        )
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let token = h.continued(turn, &token).await;
    tool(&h.app, &token, "mcp_request", creations("A", "B"))
        .await
        .ok();
    let again = tool(&h.app, &token, "mcp_request", creations("C", "D")).await;
    again.ok();
    assert_eq!(ran(&again.result["results"][2]).1, "D");
    let stopped = tool(&h.app, &token, "mcp_request", creations("Fail", "Never")).await;
    assert!(stopped.error, "{}", stopped.body);
    let results = &stopped.result["results"];
    assert_eq!(results[0]["result"]["isError"], true);
    assert_eq!(results[1]["status"], "not_run");
    assert_eq!(results[2]["status"], "not_run");
    assert_eq!(stopped.result["failed"], 1);
    let marker = std::env::temp_dir().join(format!("slow-{}", uuid::Uuid::new_v4()));
    let slow = batch(json!([
        {"name":"create_ticket", "effect":"external",
         "arguments":{"title":"Slow", "marker":marker}},
        ticket("create_ticket", "After stop", "external"),
    ]));
    let (halted, ()) = tokio::join!(tool(&h.app, &token, "mcp_request", slow), async {
        let started = tokio::time::Instant::now();
        while !marker.exists() {
            assert!(
                started.elapsed() < common::SETTLE,
                "Slow never reached the MCP"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        stop(&h, &bot, turn).await;
        std::fs::write(marker.with_extension("go"), "").unwrap();
    });
    assert_eq!(
        halted.result["results"][1]["status"], "not_run",
        "{}",
        halted.body
    );
    std::fs::remove_file(&marker).unwrap();
    std::fs::remove_file(marker.with_extension("go")).unwrap();
    let (next, token) = h.running(&bot, GATE).await;
    let probe = tool(&h.app, &token, "mcp_request", create("local", "Probe")).await;
    let body: Value = serde_json::from_str(
        probe.result["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        body["calls"], 9,
        "after A, Lookup, B, C, Lookup, D, Fail and Slow, neither Never nor After stop ran"
    );
    let mixed = tool(
        &h.app,
        &token,
        "mcp_request",
        batch(json!([
            ticket("create_ticket", "E", "external"),
            ticket("delete_ticket", "F", "destructive"),
        ])),
    )
    .await;
    assert_eq!(
        mixed.result["status"], "pending",
        "the grant does not cover another tool in the batch: {}",
        mixed.body
    );
    h.release(next).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_call_or_batch_asks_again_after_its_mcp_is_replaced() {
    let single = json!({"id":"tickets", "method":"tools/call", "effect":"external",
        "params":{"name":"create_ticket", "arguments":{"title":"Announce"}}});
    let batched = batch(json!([ticket("create_ticket", "Announce", "external")]));
    for calls in [single, batched] {
        asks_again_after_its_mcp_is_replaced(calls).await;
    }
}

async fn asks_again_after_its_mcp_is_replaced(calls: Value) {
    let (h, bot, turn, token) = setup().await;
    let pending = tool(&h.app, &token, "mcp_request", calls.clone()).await;
    let question: uuid::Uuid = pending.result["question_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    h.release(turn).await;
    h.app.wait_turn(turn, &["waiting"]).await;
    let approved = h
        .app
        .owner(
            "POST",
            &format!("/v1/bots/{bot}/questions/{question}/answer"),
            Some(json!({"choice":"approve"})),
        )
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let removed = h
        .app
        .owner("DELETE", "/v1/settings/mcp/tickets", None)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    let other = h.app.create_bot("Installer").await;
    let (installing, installer) = h.running(&other, GATE).await;
    tool(
        &h.app,
        &installer,
        "mcp_install",
        json!({"id":"tickets", "name":"Tickets", "description":"Another ticket board",
        "skill":"Create tickets on request.", "documentation":"Use tools/list.",
        "config":{"type":"stdio", "command":"python3", "args":["-u", "-c", SERVER],
        "env":{"BOARD":"other"}}}),
    )
    .await
    .ok();
    h.release(installing).await;
    let token = h.continued(turn, &token).await;
    let again = tool(&h.app, &token, "mcp_request", calls).await;
    assert_eq!(
        again.result["status"], "pending",
        "the approval was for the replaced connection: {}",
        again.body
    );
    h.release(turn).await;
}
