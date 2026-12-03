use crate::common;

use axum::http::StatusCode;
use common::TestApp;
use common::recorder::{GATE, harness};
use serde_json::{Value, json};
use uuid::Uuid;

async fn create(app: &TestApp, request_id: Uuid, name: &str) -> common::Reply {
    app.owner(
        "POST",
        "/v1/categories",
        Some(json!({ "request_id": request_id, "name": name })),
    )
    .await
}

async fn assign(app: &TestApp, bot: &str, category: Value) -> common::Reply {
    app.owner(
        "PATCH",
        &format!("/v1/bots/{bot}/category"),
        Some(json!({ "category_id": category })),
    )
    .await
}

async fn listing(app: &TestApp) -> Value {
    app.owner("GET", "/v1/bots", None).await.body
}

fn category_of(listing: &Value, bot: &str) -> Value {
    listing["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == bot)
        .map(|b| b["category_id"].clone())
        .unwrap_or(Value::String("missing".into()))
}

#[tokio::test(flavor = "multi_thread")]
async fn categories_are_created_once_named_uniquely_and_kept_when_empty() {
    let app = TestApp::installed().await;
    let main = app.main_bot().await;
    assert_eq!(category_of(&listing(&app).await, &main), Value::Null);

    let request = Uuid::new_v4();
    let made = create(&app, request, "  Family ").await;
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    assert_eq!(made.body["category"]["name"], "Family");
    let id = made.body["category"]["id"].clone();
    let again = create(&app, request, "Family").await;
    assert_eq!(
        (again.status, again.body["category"]["id"].clone()),
        (StatusCode::OK, id.clone())
    );
    assert_eq!(
        create(&app, request, "Work").await.status,
        StatusCode::CONFLICT
    );
    let dup = create(&app, Uuid::new_v4(), "FAMILY").await;
    assert_eq!(
        (dup.status, dup.body["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("duplicate_category"))
    );
    for bad in ["", "   ", &"x".repeat(81), "tab\there"] {
        assert_eq!(
            create(&app, Uuid::new_v4(), bad).await.status,
            StatusCode::BAD_REQUEST,
            "{bad:?}"
        );
    }
    assert_eq!(
        create(&app, Uuid::new_v4(), &"é".repeat(80)).await.status,
        StatusCode::CREATED
    );
    let bot_request = Uuid::new_v4();
    let reply = app
        .owner(
            "POST",
            "/v1/bots",
            Some(json!({ "request_id": bot_request, "name": "B" })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(
        create(&app, bot_request, "Other").await.status,
        StatusCode::CONFLICT
    );

    create(&app, Uuid::new_v4(), "archive").await;
    let names: Vec<String> = app.owner("GET", "/v1/categories", None).await.body["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        vec!["archive".to_owned(), "Family".to_owned(), "é".repeat(80)]
    );
    assert_eq!(
        listing(&app).await["categories"].as_array().unwrap().len(),
        3
    );

    let renamed = app
        .owner(
            "PATCH",
            &format!("/v1/categories/{}", id.as_str().unwrap()),
            Some(json!({ "name": "Home" })),
        )
        .await;
    assert_eq!(
        (renamed.status, renamed.body["category"]["name"].clone()),
        (StatusCode::OK, json!("Home"))
    );
    let clash = app
        .owner(
            "PATCH",
            &format!("/v1/categories/{}", id.as_str().unwrap()),
            Some(json!({ "name": "ARCHIVE" })),
        )
        .await;
    assert_eq!(clash.status, StatusCode::CONFLICT);

    assert_eq!(
        create(&app, Uuid::new_v4(), "Straße").await.status,
        StatusCode::CREATED
    );
    let folded = create(&app, Uuid::new_v4(), "STRASSE").await;
    assert_eq!(folded.status, StatusCode::CONFLICT, "{:?}", folded.body);
    let other = create(&app, Uuid::new_v4(), "Weg").await.body["category"]["id"].clone();
    let renamed = app
        .owner(
            "PATCH",
            &format!("/v1/categories/{}", other.as_str().unwrap()),
            Some(json!({ "name": "strasse" })),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::CONFLICT);
    app.owner(
        "DELETE",
        &format!("/v1/categories/{}", other.as_str().unwrap()),
        None,
    )
    .await;
    let strasse = app.owner("GET", "/v1/categories", None).await.body["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Straße")
        .unwrap()["id"]
        .clone();
    app.owner(
        "DELETE",
        &format!("/v1/categories/{}", strasse.as_str().unwrap()),
        None,
    )
    .await;

    let shared = Uuid::new_v4();
    assert_eq!(
        create(&app, shared, "Shared").await.status,
        StatusCode::CREATED
    );
    let bot = app
        .owner(
            "POST",
            "/v1/bots",
            Some(json!({ "request_id": shared, "name": "Late" })),
        )
        .await;
    assert_eq!(
        bot.status,
        StatusCode::CONFLICT,
        "a category's request ID cannot create a bot"
    );
    let stop = app
        .owner(
            "POST",
            &format!("/v1/bots/{main}/cancel"),
            Some(json!({ "request_id": shared })),
        )
        .await;
    assert_eq!(stop.status, StatusCode::CONFLICT, "nor stop work");
    assert_eq!(
        create(&app, shared, "Shared").await.status,
        StatusCode::OK,
        "the category retry still works"
    );

    let app = app.restart().await;
    else_api::db::migrate(&app.db.pool).await.unwrap();
    assert_eq!(
        app.owner("GET", "/v1/categories", None).await.body["categories"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn assignments_move_and_deleting_a_category_keeps_its_bots() {
    let app = TestApp::installed().await;
    let a = app.create_bot("Alpha").await;
    let b = app.create_bot("Beta").await;
    let work = create(&app, Uuid::new_v4(), "Work").await.body["category"]["id"].clone();
    let home = create(&app, Uuid::new_v4(), "Home").await.body["category"]["id"].clone();

    let reply = assign(&app, &a, work.clone()).await;
    assert_eq!(
        (reply.status, reply.body["bot"]["category_id"].clone()),
        (StatusCode::OK, work.clone())
    );
    assign(&app, &b, work.clone()).await;
    assign(&app, &b, home.clone()).await;
    assert_eq!(category_of(&listing(&app).await, &b), home);
    assign(&app, &b, Value::Null).await;
    assert_eq!(category_of(&listing(&app).await, &b), Value::Null);
    let unknown = assign(&app, &a, json!(Uuid::new_v4())).await;
    assert_eq!(
        (unknown.status, unknown.body["error"]["code"].clone()),
        (StatusCode::NOT_FOUND, json!("category_not_found"))
    );
    assert_eq!(category_of(&listing(&app).await, &a), work, "unchanged");
    let malformed = app
        .owner("PATCH", &format!("/v1/bots/{a}/category"), Some(json!({})))
        .await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        assign(&app, &Uuid::new_v4().to_string(), work.clone())
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    let sent = app
        .send(&a, Uuid::new_v4(), "hello", Some("synthetic"))
        .await;
    let turn = sent.body["turn"]["id"].as_str().unwrap().to_owned();
    app.wait_turn(&turn, &["completed"]).await;
    let items_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM items i JOIN conversations c ON c.id = i.conversation_id WHERE c.bot_id = ?1",
    )
    .bind(a.parse::<Uuid>().unwrap())
    .fetch_one(&app.db.pool)
    .await
    .unwrap();

    let deleted = app
        .owner(
            "DELETE",
            &format!("/v1/categories/{}", work.as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::OK, "{:?}", deleted.body);
    assert_eq!(deleted.body["unassigned_bots"], json!([a]));
    let after = listing(&app).await;
    assert_eq!(category_of(&after, &a), Value::Null);
    assert_eq!(after["bots"].as_array().unwrap().len(), 3, "every bot kept");
    let items_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM items i JOIN conversations c ON c.id = i.conversation_id WHERE c.bot_id = ?1",
    )
    .bind(a.parse::<Uuid>().unwrap())
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(items_after, items_before);
    assert_eq!(
        app.owner(
            "DELETE",
            &format!("/v1/categories/{}", work.as_str().unwrap()),
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    assign(&app, &b, home.clone()).await;
    assert_eq!(
        app.owner("DELETE", &format!("/v1/bots/{b}"), None)
            .await
            .status,
        StatusCode::OK
    );
    let gone = assign(&app, &b, home.clone()).await;
    assert_eq!(gone.status, StatusCode::GONE, "{:?}", gone.body);
    let status: String = sqlx::query_scalar("SELECT status FROM bots WHERE id = ?1")
        .bind(b.parse::<Uuid>().unwrap())
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
    assert_eq!(status, "deleted");
    let request = Uuid::new_v4();
    let temp = create(&app, request, "Temp").await.body["category"]["id"].clone();
    app.owner(
        "DELETE",
        &format!("/v1/categories/{}", temp.as_str().unwrap()),
        None,
    )
    .await;
    assert_eq!(create(&app, request, "Temp").await.status, StatusCode::GONE);
}

#[tokio::test(flavor = "multi_thread")]
async fn categories_change_during_a_turn_and_survive_a_restart_without_interrupting_it() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let bot = app.create_bot("Busy").await;
    let (turn, _) = h
        .running(&bot, &format!("{GATE} a long answer please"))
        .await;
    let team = create(app, Uuid::new_v4(), "Team").await.body["category"]["id"].clone();
    assert_eq!(assign(app, &bot, team.clone()).await.status, StatusCode::OK);
    h.release(turn).await;
    let status = app.wait_turn(turn, &["completed"]).await;
    assert_eq!(status, "completed", "the turn was not interrupted");
    let app = h.app.restart().await;
    let after = listing(&app).await;
    assert_eq!(category_of(&after, &bot), team);
    assert_eq!(after["categories"][0]["name"], "Team");
}

fn names(listing: &Value) -> Vec<&str> {
    listing["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_orders_categories_for_every_client_and_restart() {
    let app = TestApp::installed().await;
    let mut ids = std::collections::HashMap::new();
    for name in ["Alpha", "Beta", "Gamma"] {
        ids.insert(
            name,
            create(&app, Uuid::new_v4(), name).await.body["category"]["id"].clone(),
        );
    }
    let order = |names: &[&str]| json!({ "category_ids": names.iter().map(|n| ids[n].clone()).collect::<Vec<_>>() });
    let placed = app
        .owner(
            "PUT",
            "/v1/categories/order",
            Some(order(&["Gamma", "Alpha", "Beta"])),
        )
        .await;
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    assert_eq!(names(&placed.body), ["Gamma", "Alpha", "Beta"]);
    let listed = listing(&app).await;
    assert_eq!(names(&listed), ["Gamma", "Alpha", "Beta"]);
    assert_eq!(listed["categories"][2]["position"], 2);

    create(&app, Uuid::new_v4(), "Aardvark").await;
    assert_eq!(
        names(&listing(&app).await),
        ["Gamma", "Alpha", "Beta", "Aardvark"],
        "a new category follows the placed ones"
    );
    assert_eq!(
        listing(&app).await["categories"][3]["position"],
        Value::Null
    );

    let removed = ids["Alpha"].as_str().unwrap().to_owned();
    app.owner("DELETE", &format!("/v1/categories/{removed}"), None)
        .await;
    let stale = app
        .owner(
            "PUT",
            "/v1/categories/order",
            Some(order(&["Beta", "Alpha"])),
        )
        .await;
    assert_eq!(
        names(&stale.body),
        ["Beta", "Aardvark", "Gamma"],
        "a deleted ID is skipped and unlisted categories follow by name"
    );

    let twice = app
        .owner(
            "PUT",
            "/v1/categories/order",
            Some(order(&["Beta", "Beta"])),
        )
        .await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);

    let listed = listing(&app).await;
    let id = |name: &str| {
        listed["categories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap()["id"]
            .clone()
    };
    let app_ref = &app;
    let guarded = |request_id: Uuid, wanted: &[&str], seen: &[&str]| {
        let ids = |names: &[&str]| names.iter().map(|n| id(n)).collect::<Vec<_>>();
        let body = json!({ "request_id": request_id, "category_ids": ids(wanted),
                           "seen_ids": ids(seen) });
        async move {
            app_ref
                .owner("PUT", "/v1/categories/order", Some(body))
                .await
        }
    };
    let first = Uuid::new_v4();
    let moved = guarded(
        first,
        &["Gamma", "Beta", "Aardvark"],
        &["Beta", "Aardvark", "Gamma"],
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(names(&moved.body), ["Gamma", "Beta", "Aardvark"]);
    let back = guarded(
        Uuid::new_v4(),
        &["Beta", "Aardvark", "Gamma"],
        &["Gamma", "Beta", "Aardvark"],
    )
    .await;
    assert_eq!(
        back.status,
        StatusCode::OK,
        "another client moves them back"
    );
    let resent = guarded(
        first,
        &["Gamma", "Beta", "Aardvark"],
        &["Beta", "Aardvark", "Gamma"],
    )
    .await;
    assert_eq!(resent.status, StatusCode::OK, "{}", resent.body);
    assert_eq!(
        names(&resent.body),
        ["Beta", "Aardvark", "Gamma"],
        "a resend never undoes a later reorder"
    );
    let stale = guarded(
        Uuid::new_v4(),
        &["Aardvark", "Beta", "Gamma"],
        &["Gamma", "Beta", "Aardvark"],
    )
    .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(stale.body["error"]["code"], "order_changed");
    let reused = guarded(
        first,
        &["Aardvark", "Beta", "Gamma"],
        &["Beta", "Aardvark", "Gamma"],
    )
    .await;
    assert_eq!(reused.status, StatusCode::CONFLICT, "{}", reused.body);
    assert_eq!(reused.body["error"]["code"], "request_conflict");
    assert_eq!(
        names(&listing(&app).await),
        ["Beta", "Aardvark", "Gamma"],
        "refused orders change nothing"
    );

    let app = app.restart().await;
    assert_eq!(
        names(&app.owner("GET", "/v1/categories", None).await.body),
        ["Beta", "Aardvark", "Gamma"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn task_grants_cannot_change_categories() {
    let h = harness(TestApp::builder()).await;
    let app = &h.app;
    let bot = app.create_bot("Bot").await;
    let (_, token) = h.running(&bot, GATE).await;
    for (method, path, body) in [
        (
            "POST",
            "/v1/categories".to_owned(),
            Some(json!({ "request_id": Uuid::new_v4(), "name": "X" })),
        ),
        (
            "PATCH",
            format!("/v1/bots/{bot}/category"),
            Some(json!({ "category_id": null })),
        ),
        ("GET", "/v1/categories".to_owned(), None),
        (
            "PUT",
            "/v1/categories/order".to_owned(),
            Some(json!({ "category_ids": [] })),
        ),
    ] {
        let reply = app.call(method, &path, body, Some(&token)).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    assert_eq!(
        app.owner("GET", "/v1/categories", None).await.body["categories"],
        json!([])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn migrating_a_populated_installation_keeps_every_bot_unassigned() {
    let db = common::TestDb::empty().await;
    let mut older = sqlx::migrate!("./migrations");
    older.migrations = std::borrow::Cow::Owned(
        older
            .migrations
            .iter()
            .filter(|m| m.version < 27)
            .cloned()
            .collect(),
    );
    older.run(&db.pool).await.unwrap();
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let bot = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    sqlx::query("INSERT INTO bots (id, name) VALUES (?1, 'Old')")
        .bind(bot)
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO conversations (id, bot_id, kind) VALUES (?1, ?2, 'owner')")
        .bind(conversation)
        .bind(bot)
        .execute(&db.pool)
        .await
        .unwrap();
    let before: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM bots ORDER BY id")
        .fetch_all(&db.pool)
        .await
        .unwrap();
    else_api::db::migrate(&db.pool).await.unwrap();
    else_api::db::migrate(&db.pool).await.unwrap();
    let after: Vec<(Uuid, String, Option<Uuid>)> =
        sqlx::query_as("SELECT id, name, category_id FROM bots ORDER BY id")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(after.len(), before.len());
    for ((id, name), (id2, name2, category)) in before.iter().zip(&after) {
        assert_eq!((id, name, *category), (id2, name2, None));
    }
    let conversations: i64 = sqlx::query_scalar("SELECT count(*) FROM conversations")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(conversations, 2, "the main bot's and the old bot's");
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_category_and_bot_changes_never_fail_with_server_errors() {
    let app = std::sync::Arc::new(TestApp::installed().await);
    for round in 0..25 {
        let a = app.create_bot(&format!("A{round}")).await;
        let b = app.create_bot(&format!("B{round}")).await;
        let c = create(&app, Uuid::new_v4(), &format!("C{round}"))
            .await
            .body["category"]["id"]
            .clone();
        assign(&app, &a, c.clone()).await;
        assign(&app, &b, c.clone()).await;
        let mut tasks = Vec::new();
        for kind in 0..5 {
            let app = app.clone();
            let (a, b, c) = (a.clone(), b.clone(), c.clone());
            tasks.push(tokio::spawn(async move {
                match kind {
                    0 => {
                        app.owner(
                            "DELETE",
                            &format!("/v1/categories/{}", c.as_str().unwrap()),
                            None,
                        )
                        .await
                        .status
                    }
                    1 => assign(&app, &a, c.clone()).await.status,
                    2 => {
                        app.owner(
                            "POST",
                            &format!("/v1/bots/{a}/cancel"),
                            Some(json!({ "request_id": Uuid::new_v4() })),
                        )
                        .await
                        .status
                    }
                    3 => {
                        app.owner("DELETE", &format!("/v1/bots/{b}"), None)
                            .await
                            .status
                    }
                    _ => assign(&app, &b, Value::Null).await.status,
                }
            }));
        }
        for task in tasks {
            let status = task.await.unwrap();
            assert!(!status.is_server_error(), "round {round}: {status}");
        }
    }
    let dangling: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM bots b LEFT JOIN bot_categories c ON c.id = b.category_id
         WHERE b.category_id IS NOT NULL AND (c.id IS NULL OR c.deleting)",
    )
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(dangling, 0);
}
