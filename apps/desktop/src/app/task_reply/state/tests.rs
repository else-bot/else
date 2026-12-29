use super::*;
use crate::app::transcript::CardKey;
use crate::model::Frame;
use else_wire::conversation::Snapshot;
use else_wire::items::ItemKind;
use serde_json::{Value, json};

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

fn turn(number: u128, status: &str) -> Value {
    json!({
        "id": id(number), "request_id": id(number + 100), "turn_no": number,
        "provider_id": "synthetic", "status": status, "error": null,
        "effect_uncertain": false, "created_at": "2026-11-05T10:00:00Z",
        "started_at": "2026-11-05T10:01:00Z", "finished_at": "2026-11-05T10:08:50Z"
    })
}

fn item(number: u128, turn: u128, kind: &str) -> Value {
    json!({"id": id(number), "seq": number, "turn_id": id(turn), "kind": kind, "text": format!("Message {number}")})
}

fn conversation(items: Vec<Value>, turns: Vec<Value>) -> Conversation {
    let snapshot: Snapshot = serde_json::from_value(json!({
        "event_cursor": "test:0", "items": items, "turns": turns,
        "activity": {"phase": "idle", "queued_count": 0}
    }))
    .unwrap();
    Conversation::from_snapshot(snapshot).unwrap()
}

#[test]
fn a_finished_handoff_turn_off_the_page_leaves_no_task_row() {
    for status in ["completed", "interrupted"] {
        let mut off_page = turn(11, status);
        off_page["computer_handoffs"] = json!([{"id": id(300), "reason": "X Chat is blank.",
            "status": "pending", "created_at": "2026-11-05T10:05:00Z"}]);
        let c = conversation(
            vec![item(1, 10, "user"), item(2, 10, "assistant")],
            vec![turn(10, "completed"), off_page],
        );
        assert!(
            !task_replies(&c).contains_key(&id(11)),
            "a {status} handoff turn without loaded items must not add a task row"
        );
        assert_eq!(c.open_handoff().map(|h| h.id), Some(id(300)));
        assert!(crate::app::transcript::request_rows(&c).is_empty());
    }
}

#[test]
fn a_single_completed_reply_is_a_chat_bubble() {
    let mut answer = item(2, 10, "assistant");
    answer["text"] = json!("Got it. I'll wait for you to kick things off.");
    let c = conversation(
        vec![item(1, 10, "user"), answer],
        vec![turn(10, "completed")],
    );
    assert!(
        task_replies(&c).is_empty(),
        "a conversational reply must not become a completed task card"
    );
    assert_eq!(c.latest_reply().unwrap().id, id(2));
}

#[test]
fn a_chat_reply_settles_to_the_same_bubble_after_streaming_or_reload() {
    let items = vec![item(1, 10, "user"), item(2, 10, "assistant")];
    let mut live = conversation(items.clone(), vec![turn(10, "running")]);
    assert_eq!(task_replies(&live)[&id(10)].state, ReplyState::Working);
    live.apply(&Frame::decode(
        Some("test:1".into()),
        &json!({ "event": "turn.updated", "data": json!({"turn": turn(10, "completed")}) }),
    ))
    .unwrap();
    let reloaded = conversation(items, vec![turn(10, "completed")]);
    assert!(task_replies(&live).is_empty());
    assert_eq!(task_replies(&live), task_replies(&reloaded));
    assert_eq!(live.latest_reply(), reloaded.latest_reply());
}

#[test]
fn reacting_to_a_chat_reply_does_not_turn_it_into_a_task() {
    let mut feedback = item(3, 11, "user");
    feedback["reaction"] = json!({"item_id": id(2), "kind": "thumbs_up"});
    let c = conversation(
        vec![item(1, 10, "user"), item(2, 10, "assistant"), feedback],
        vec![turn(10, "completed"), turn(11, "queued")],
    );
    assert!(task_replies(&c).is_empty());
    assert!(c.reaction_for(id(2)).is_some());
}

#[test]
fn a_task_split_across_history_pages_keeps_its_card() {
    let mut c = conversation(vec![item(3, 10, "assistant")], vec![turn(10, "completed")]);
    c.older_before_seq = Some(3);
    assert!(task_replies(&c).contains_key(&id(10)));
    c.merge_older(
        serde_json::from_value(json!({
            "event_cursor": "test:0",
            "items": [item(1, 10, "user"), item(2, 10, "assistant")],
            "turns": [turn(10, "completed")],
            "activity": {"phase": "idle", "queued_count": 0}
        }))
        .unwrap(),
    );
    assert_eq!(task_replies(&c)[&id(10)].history, [id(2)]);

    let mut chat = conversation(
        vec![item(4, 11, "user"), item(5, 11, "assistant")],
        vec![turn(11, "completed")],
    );
    chat.older_before_seq = Some(4);
    assert!(task_replies(&chat).is_empty());

    let mut interleaved = conversation(
        vec![
            item(2, 11, "user"),
            item(3, 10, "assistant"),
            item(4, 11, "assistant"),
        ],
        vec![turn(10, "completed"), turn(11, "completed")],
    );
    interleaved.older_before_seq = Some(2);
    let replies = task_replies(&interleaved);
    assert!(replies.contains_key(&id(10)));
    assert!(!replies.contains_key(&id(11)));
}

#[test]
fn completed_tasks_keep_their_card_without_prose_progress_updates() {
    for (field, value) in [
        (
            "routine",
            json!({"routine_id": id(20), "name": "Daily digest", "due_at": "2026-11-05T10:00:00Z"}),
        ),
        (
            "questions",
            json!([{"id": id(21), "kind": "external", "title": "Send it?", "choices": [], "status": "answered"}]),
        ),
        (
            "secret_requests",
            json!([{"id": id(22), "name": "Access", "reason": "Read branches", "env": ["TOKEN"], "status": "provided"}]),
        ),
    ] {
        let mut task = turn(10, "completed");
        task[field] = value;
        let c = conversation(
            vec![item(1, 10, "user"), item(2, 10, "assistant")],
            vec![task],
        );
        assert!(task_replies(&c).contains_key(&id(10)), "{field} stays rich");
    }
    let mut handoff = item(1, 10, "status");
    handoff["bot_reply"] = json!({"sender_bot_id": id(20), "sender_name": "Researcher",
        "prompt": "Find a source", "status": "completed"});
    let c = conversation(
        vec![handoff, item(2, 10, "assistant")],
        vec![turn(10, "completed")],
    );
    assert!(
        task_replies(&c).contains_key(&id(10)),
        "bot_reply stays rich"
    );
}

#[test]
fn a_task_from_another_bot_leaves_its_reply_to_the_exchange_row() {
    let mut receipt = item(1, 10, "status");
    receipt["bot_task"] = json!({"sender_bot_id": id(20), "sender_name": "Proliquid",
        "prompt": "List your routines"});
    for status in ["running", "completed", "failed"] {
        let c = conversation(
            vec![
                receipt.clone(),
                item(2, 10, "assistant"),
                item(3, 11, "user"),
            ],
            vec![turn(10, status), turn(11, "queued")],
        );
        let replies = task_replies(&c);
        assert!(
            !replies.contains_key(&id(10)),
            "a {status} task shows no card"
        );
        assert!(
            replies.contains_key(&id(11)),
            "the owner's own turn keeps its card"
        );
        assert_eq!(c.delegated_turns(), [id(10)].into());
        let answers = c.task_answers(c.item(id(1)).unwrap());
        assert_eq!(answers.iter().map(|a| a.id).collect::<Vec<_>>(), [id(2)]);
    }
}

#[test]
fn routine_updates_fold_into_history_and_the_last_reply_is_the_answer() {
    let c = conversation(
        vec![
            item(1, 10, "user"),
            item(2, 10, "assistant"),
            item(3, 10, "assistant"),
            item(4, 10, "assistant"),
        ],
        vec![turn(10, "completed")],
    );
    let replies = task_replies(&c);
    let reply = &replies[&id(10)];
    assert_eq!(reply.latest, Some(id(4)));
    assert_eq!(reply.anchor, Some(id(4)));
    assert_eq!(reply.history, [id(2), id(3)]);
    assert_eq!(reply.state, ReplyState::Complete);
    assert_eq!(c.items().count(), 4);
}

#[test]
fn a_bot_creation_notice_stands_alone_without_an_empty_task_card() {
    let mut notice = item(1, 10, "status");
    notice["bot_created"] = json!({
        "bot_id": id(20), "name": "Auto", "creator_bot_id": id(21),
        "creator_name": "Tech Manager", "purpose": "Own the routines."
    });
    let c = conversation(vec![notice], vec![turn(10, "completed")]);
    assert!(task_replies(&c).is_empty());
    let c = conversation(vec![item(1, 10, "status")], vec![turn(10, "completed")]);
    assert!(
        task_replies(&c).contains_key(&id(10)),
        "plain notices keep theirs"
    );
}

#[test]
fn a_routine_edit_does_not_move_the_task_capsule_from_its_receipt() {
    let mut c = conversation(vec![item(1, 10, "status")], vec![turn(10, "running")]);
    let before = task_replies(&c);
    let mut notice = item(2, 10, "status");
    notice["routine_update"] = json!({ "routine_id": id(20), "name": "Daily digest" });
    c.apply(&Frame::decode(
        Some("test:1".into()),
        &json!({ "event": "item.upsert", "data": json!({ "item": notice.clone() }) }),
    ))
    .unwrap();
    assert_eq!(task_replies(&c), before);
    assert_eq!(before[&id(10)].anchor, Some(id(1)));
    let reloaded = conversation(
        vec![item(1, 10, "status"), notice],
        vec![turn(10, "running")],
    );
    assert_eq!(task_replies(&reloaded), before);
}

#[test]
fn streaming_and_reconnect_choose_the_same_capsule_and_reply() {
    let mut c = conversation(vec![item(1, 10, "user")], vec![turn(10, "running")]);
    let empty = task_replies(&c).remove(&id(10)).unwrap();
    assert_eq!(empty.anchor, Some(id(1)));
    assert_eq!(empty.latest, None);
    for (seq, event, data) in [
        (1, "item.upsert", json!({"item": item(2, 10, "assistant")})),
        (2, "item.upsert", json!({"item": item(3, 10, "assistant")})),
        (3, "turn.updated", json!({"turn": turn(10, "completed")})),
    ] {
        c.apply(&Frame::decode(
            Some(format!("test:{seq}")),
            &json!({ "event": event, "data": data }),
        ))
        .unwrap();
    }
    let reloaded = conversation(
        vec![
            item(1, 10, "user"),
            item(2, 10, "assistant"),
            item(3, 10, "assistant"),
        ],
        vec![turn(10, "completed")],
    );
    assert_eq!(task_replies(&c), task_replies(&reloaded));
}

#[test]
fn interleaved_tasks_and_handoffs_keep_their_own_replies() {
    let c = conversation(
        vec![
            item(1, 10, "user"),
            item(2, 10, "assistant"),
            item(3, 11, "assistant"),
            item(4, 10, "status"),
            item(5, 10, "assistant"),
        ],
        vec![turn(10, "completed"), turn(11, "waiting")],
    );
    let replies = task_replies(&c);
    assert_eq!(replies[&id(10)].history, [id(2)]);
    assert_eq!(replies[&id(10)].latest, Some(id(5)));
    assert_eq!(replies[&id(11)].latest, Some(id(3)));
    assert_eq!(replies[&id(11)].state, ReplyState::Waiting);
    assert_eq!(c.item(id(4)).unwrap().kind, ItemKind::Status);
}

#[test]
fn a_turn_parked_on_a_job_waits_and_says_on_how_many() {
    let mut mcp = turn(11, "waiting");
    mcp["mcp_waits"] = json!([{ "id": id(30), "mcp_id": "t3-code" }]);
    let mut computer = turn(13, "waiting");
    computer["computer_job_waits"] = json!([{ "id": id(31), "job_id": id(32) },
                                            { "id": id(33), "job_id": id(34) }]);
    let mut both = turn(14, "waiting");
    both["computer_job_waits"] = json!([{ "id": id(35), "job_id": id(36) }]);
    both["delegations"] = json!([{ "id": id(40), "attempt": 0, "target_bot_id": id(50),
        "target_name": "Dev", "task": "Fix it", "status": "running",
        "created_at": "2026-11-05T10:02:00Z" }]);
    let c = conversation(
        vec![item(1, 11, "assistant"), item(2, 13, "assistant")],
        vec![mcp, turn(12, "waiting"), computer, both],
    );
    let replies = task_replies(&c);
    assert_eq!(replies[&id(11)].state, ReplyState::Waiting);
    assert_eq!(replies[&id(13)].state, ReplyState::Waiting);
    assert_eq!(replies[&id(12)].state, ReplyState::Waiting);
    let label = |n| crate::app::message_row::turn_label(c.turn(id(n)).unwrap()).0;
    assert_eq!(label(11), "Waiting on a job");
    assert_eq!(label(13), "Waiting on 2 jobs");
    assert_eq!(label(12), "Waiting for another bot…");
    assert_eq!(
        label(14),
        "Waiting for Dev and a job",
        "as the sidebar says"
    );
}

#[test]
fn a_reply_to_a_newer_message_reads_as_a_reply_beside_the_waits_it_carried() {
    let mut answer = item(4, 11, "assistant");
    answer["text"] = json!("I filed it as https://github.com/else-bot/else/issues/468.");
    answer["attempt"] = json!(1);
    let items = vec![
        item(1, 10, "user"),
        item(2, 10, "assistant"),
        item(3, 11, "user"),
        answer,
    ];
    let mut waiting = turn(11, "waiting");
    waiting["attempt"] = json!(1);
    waiting["mcp_waits"] = json!([{ "id": id(30), "mcp_id": "t3-code",
        "purpose": "T3 thread for #465", "created_at": "2026-11-05T10:02:00Z" }]);
    let mut running = waiting.clone();
    running["status"] = json!("running");

    let generating = conversation(items.clone(), vec![turn(10, "interrupted"), running]);
    let reply = &task_replies(&generating)[&id(11)];
    assert!(
        !reply.shows_latest(),
        "a reply still being written is an update"
    );

    let parked = conversation(items, vec![turn(10, "interrupted"), waiting]);
    let reply = &task_replies(&parked)[&id(11)];
    assert_eq!(reply.latest, Some(id(4)));
    assert!(reply.shows_latest(), "the finished reply is not folded");
    assert!(reply.history.is_empty(), "{:?}", reply.history);
    let waits: Vec<_> = parked.waiting_on().iter().map(|w| w.id()).collect();
    assert_eq!(waits, [id(30)], "the carried wait is its own row");
}

#[test]
fn a_turn_waiting_on_bots_counts_each_bot_and_yields_to_the_owner() {
    let task = |n: u128, bot: u128, name: &str| {
        json!({ "id": id(n), "attempt": 0, "target_bot_id": id(bot), "target_name": name,
                "task": "Fix it", "status": "running", "created_at": "2026-11-05T10:02:00Z" })
    };
    let mut parked = turn(11, "waiting");
    parked["delegations"] = json!([task(40, 50, "Dev"), task(41, 51, "QA"), task(42, 52, "Dev")]);
    let mut asking = parked.clone();
    asking["id"] = json!(id(12));
    asking["request_id"] = json!(id(112));
    asking["questions"] = json!([{ "id": id(60), "kind": "choice", "title": "Which repo?",
        "choices": [], "status": "pending" }]);
    let c = conversation(
        vec![item(1, 11, "assistant"), item(2, 12, "assistant")],
        vec![parked, asking],
    );
    let label = |n| crate::app::message_row::turn_label(c.turn(id(n)).unwrap()).0;
    assert_eq!(
        label(11),
        "Waiting for 3 bots…",
        "two bots named Dev are two bots"
    );
    assert!(c.turn(id(11)).unwrap().waits_on_bots());
    assert_eq!(label(12), "Waiting for your answer…");
    assert!(
        !c.turn(id(12)).unwrap().waits_on_bots(),
        "an owner question outranks the carried tasks"
    );
}

#[test]
fn feedback_keeps_an_earlier_update_visible() {
    let mut feedback = item(4, 11, "user");
    feedback["reaction"] = json!({"item_id": id(2), "kind": "thumbs_up"});
    let c = conversation(
        vec![
            item(1, 10, "user"),
            item(2, 10, "assistant"),
            item(3, 10, "assistant"),
            feedback,
        ],
        vec![turn(10, "completed"), turn(11, "queued")],
    );
    let replies = task_replies(&c);
    assert_eq!(replies[&id(10)].kept, [id(2)]);
    assert!(replies[&id(10)].history.is_empty());
}

#[test]
fn reaction_feedback_uses_chat_bubbles_instead_of_task_capsules() {
    for status in ["queued", "running", "completed", "failed"] {
        for kind in ["thumbs_up", "thumbs_down"] {
            let mut feedback = item(4, 11, "user");
            feedback["reaction"] = json!({"item_id": id(2), "kind": kind});
            let c = conversation(
                vec![
                    item(1, 10, "user"),
                    item(2, 10, "assistant"),
                    item(3, 10, "assistant"),
                    feedback,
                    item(5, 11, "assistant"),
                ],
                vec![turn(10, "completed"), turn(11, status)],
            );
            let replies = task_replies(&c);
            assert!(
                replies.contains_key(&id(10)),
                "the original task stays rich"
            );
            assert!(
                !replies.contains_key(&id(11)),
                "{kind} feedback in {status} must not become a task capsule"
            );
        }
    }
}

#[test]
fn feedback_stays_plain_when_its_owner_item_is_on_an_older_page() {
    let mut feedback = turn(11, "completed");
    feedback["reaction"] = json!({"item_id": id(2), "kind": "thumbs_up"});
    let mut ack = item(4, 11, "assistant");
    ack["text"] = json!("Thanks, noted.");
    let c = conversation(vec![ack], vec![feedback]);
    assert!(task_replies(&c).is_empty());
    assert!(c.is_feedback_acknowledgement(c.latest_reply().unwrap()));
}

#[test]
fn reacting_to_a_file_changes_the_task_layout_even_when_already_kept() {
    let mut file = item(2, 10, "assistant");
    file["parts"] = json!([{"type": "file", "file": {
        "id": id(50), "name": "report.txt", "media_type": "text/plain", "size": 12
    }}]);
    let mut c = conversation(vec![item(1, 10, "user"), file], vec![turn(10, "completed")]);
    let before = task_replies(&c);
    assert!(before[&id(10)].latest_kept);
    let mut feedback = item(3, 11, "user");
    feedback["reaction"] = json!({"item_id": id(2), "kind": "thumbs_up"});
    c.apply(&Frame::decode(
        Some("test:1".into()),
        &json!({ "event": "item.upsert", "data": json!({"item": feedback}) }),
    ))
    .unwrap();
    assert_ne!(task_replies(&c)[&id(10)], before[&id(10)]);
}

#[test]
fn duration_uses_execution_start_and_freezes_at_the_server_finish() {
    let c = conversation(vec![], vec![turn(10, "completed")]);
    let reply = task_replies(&c).remove(&id(10)).unwrap();
    assert_eq!(
        reply
            .elapsed("2027-01-01T00:00:00Z".parse().unwrap())
            .as_deref(),
        Some("7m 50s")
    );
    let mut legacy = reply.clone();
    legacy.started_at = None;
    assert_eq!(legacy.elapsed(Utc::now()), None);
    legacy.started_at = reply.started_at;
    legacy.finished_at = None;
    assert_eq!(legacy.elapsed(Utc::now()), None);
}

#[test]
fn a_resumed_task_shows_no_duration_once_finished() {
    let now = "2027-01-01T00:00:00Z".parse().unwrap();
    let mut first = turn(10, "completed");
    first["attempt"] = json!(1);
    let c = conversation(vec![], vec![first]);
    let reply = task_replies(&c).remove(&id(10)).unwrap();
    assert_eq!(reply.elapsed(now).as_deref(), Some("7m 50s"));
    let mut resumed = turn(10, "completed");
    resumed["attempt"] = json!(2);
    let c = conversation(vec![], vec![resumed.clone()]);
    assert_eq!(task_replies(&c)[&id(10)].elapsed(now), None);
    resumed["status"] = json!("running");
    let c = conversation(vec![], vec![resumed]);
    assert!(
        task_replies(&c)[&id(10)].elapsed(now).is_some(),
        "a live attempt keeps its running clock"
    );
}

#[test]
fn the_fold_counts_only_what_it_hides_and_says_more_beside_the_rail() {
    let mut chart = item(2, 10, "assistant");
    chart["parts"] = json!([{"type": "text", "text": "Message 2"},
        {"type": "file", "file": {"id": id(1002), "name": "chart.png",
        "media_type": "image/png", "size": 4_096}}]);
    let rail = conversation(
        vec![item(1, 10, "user"), chart, item(3, 10, "assistant")],
        vec![turn(10, "completed")],
    );
    let beside = &task_replies(&rail)[&id(10)];
    assert_eq!(beside.kept, [id(2)]);
    assert_eq!(beside.fold_label(&rail, 1), "1 more update");
    assert_eq!(beside.fold_label(&rail, 3), "3 more updates");
    let done = parked_turn("completed", true);
    let (tasks, _) = placed(&done);
    let folded = &tasks[&id(10)];
    assert_eq!(
        folded.fold_label(&done, 3),
        "3 updates",
        "nothing beside the fold once the final reply supersedes it"
    );
    let c = conversation(
        vec![
            item(1, 10, "user"),
            item(2, 10, "assistant"),
            item(3, 10, "assistant"),
        ],
        vec![turn(10, "completed")],
    );
    let alone = &task_replies(&c)[&id(10)];
    assert_eq!(alone.fold_label(&c, 1), "1 update");
    assert_eq!(alone.fold_label(&c, 2), "2 updates");
}

#[test]
fn stopped_and_failed_tasks_never_claim_completion() {
    for (status, state) in [
        ("interrupted", ReplyState::Stopped),
        ("failed", ReplyState::Failed),
        ("uncertain", ReplyState::Uncertain),
        ("waiting", ReplyState::Waiting),
        ("cancelling", ReplyState::Stopping),
    ] {
        let c = conversation(vec![item(1, 10, "assistant")], vec![turn(10, status)]);
        let reply = task_replies(&c).remove(&id(10)).unwrap();
        assert_eq!(reply.state, state);
        assert_eq!(reply.latest, Some(id(1)));
        assert_ne!(reply.state, ReplyState::Complete);
    }
    let unknown = conversation(
        vec![item(1, 10, "assistant")],
        vec![turn(10, "future_status")],
    );
    assert!(task_replies(&unknown).is_empty());
}

#[test]
fn elapsed_labels_handle_short_tasks_and_hours() {
    assert_eq!(format_elapsed(0), "0s");
    assert_eq!(format_elapsed(59), "59s");
    assert_eq!(format_elapsed(60), "1m 00s");
    assert_eq!(format_elapsed(3600), "1h 00m");
}

#[test]
fn the_static_welcome_is_not_reported_as_completed_work() {
    let mut greeting = turn(1, "completed");
    greeting["started_at"] = Value::Null;
    let c = conversation(vec![item(1, 1, "assistant")], vec![greeting]);
    assert!(task_replies(&c).is_empty());
    assert_eq!(c.latest_reply().unwrap().text, "Message 1");
}

#[test]
fn an_earlier_file_remains_visible_beside_the_final_answer() {
    let mut file = item(2, 10, "assistant");
    file["parts"] = json!([{"type":"file", "file": {
        "id":id(1000), "name":"report.json", "media_type":"application/json", "size":42
    }}]);
    let c = conversation(
        vec![item(1, 10, "user"), file, item(3, 10, "assistant")],
        vec![turn(10, "completed")],
    );
    let reply = task_replies(&c).remove(&id(10)).unwrap();
    assert_eq!(reply.kept, [id(2)]);
    assert_eq!(reply.latest, Some(id(3)));
    assert!(reply.history.is_empty());
}

#[test]
fn queued_cancellation_and_legacy_turns_do_not_invent_work_time() {
    for status in ["queued", "interrupted", "completed"] {
        let mut record = turn(10, status);
        record["started_at"] = Value::Null;
        let c = conversation(vec![item(1, 10, "user")], vec![record]);
        assert_eq!(task_replies(&c)[&id(10)].elapsed(Utc::now()), None);
    }
}

#[test]
fn progress_title_uses_plain_markdown_text() {
    let mut update = item(2, 10, "assistant");
    update["text"] = json!("\n## **Checking** [backup](https://example.invalid) ✓\nMore detail.");
    let c = conversation(vec![item(1, 10, "user"), update], vec![turn(10, "running")]);
    assert_eq!(
        task_replies(&c)[&id(10)].summary.as_deref(),
        Some("Checking backup ✓")
    );
}

#[test]
fn progress_title_keeps_link_text_when_the_url_runs_past_the_cut() {
    let url = format!(
        "https://app.t3.codes/threads/032fb8c7-85fb-4c1e-9d6a-1f2e3d4c5b6a/mcp%3Alaunch%3A{}",
        "ab".repeat(32)
    );
    let mut update = item(2, 10, "assistant");
    update["text"] = json!(format!(
        "I started [Implement #468: stacked waiting rows]({url}) now."
    ));
    let c = conversation(vec![item(1, 10, "user"), update], vec![turn(10, "running")]);
    assert_eq!(
        task_replies(&c)[&id(10)].summary.as_deref(),
        Some("I started Implement #468: stacked waiting rows now.")
    );
}

#[test]
fn a_file_in_the_current_live_update_is_kept_visible() {
    let mut file = item(2, 10, "assistant");
    file["parts"] = json!([{"type":"file", "file": {
        "id":id(1000), "name":"report.json", "media_type":"application/json", "size":42
    }}]);
    let c = conversation(vec![item(1, 10, "user"), file], vec![turn(10, "running")]);
    assert!(task_replies(&c)[&id(10)].latest_kept);
}

/// #387: a reply that ended an attempt was read as the answer while the
/// turn waited on a delegated task; the continuation must not fold it away.
#[test]
fn a_reply_that_ended_an_attempt_stays_visible_after_the_turn_resumes() {
    let reply = |number, attempt| {
        let mut reply = item(number, 10, "assistant");
        reply["attempt"] = json!(attempt);
        reply
    };
    let mut result = item(4, 10, "status");
    result["bot_reply"] = json!({"sender_bot_id": id(50), "sender_name": "Bento",
        "prompt": "Clean up the routine", "status": "completed"});
    let attempt = |status, attempt| {
        let mut turn = turn(10, status);
        turn["attempt"] = json!(attempt);
        turn
    };
    let items = vec![item(1, 10, "user"), reply(2, 1), reply(3, 1), result];

    let requeued = conversation(items.clone(), vec![attempt("queued", 1)]);
    assert!(
        task_replies(&requeued)[&id(10)].latest_kept,
        "the read reply stays on screen while the result waits for a slot"
    );

    let resumed = conversation(items.clone(), vec![attempt("running", 2)]);
    let working = &task_replies(&resumed)[&id(10)];
    assert_eq!(working.latest, Some(id(3)));
    assert!(
        working.latest_kept,
        "the read reply stays on screen while the bot continues"
    );
    assert_eq!(
        working.history,
        [id(2)],
        "progress inside one attempt still folds"
    );

    let mut done = items;
    done.push(reply(5, 2));
    let c = conversation(done, vec![attempt("completed", 2)]);
    let finished = &task_replies(&c)[&id(10)];
    assert_eq!(finished.latest, Some(id(5)));
    assert_eq!(finished.kept, [id(3)]);
    assert_eq!(finished.history, [id(2)]);
}

/// Shaped like the production turn whose draft the owner discarded: the
/// "ready for your review" reply ended attempt 1, and the discard resumed
/// the turn. The card must end on the discard, not on the stale claim.
#[test]
fn a_reply_from_before_a_park_reads_before_the_reply_that_ended_the_turn() {
    let reply = |number, attempt| {
        let mut reply = item(number, 10, "assistant");
        reply["attempt"] = json!(attempt);
        reply
    };
    let mut finished = turn(10, "completed");
    finished["attempt"] = json!(2);
    let c = conversation(
        vec![
            item(98, 10, "user"),
            reply(99, 1),
            reply(100, 1),
            reply(101, 2),
        ],
        vec![finished],
    );
    let task = &task_replies(&c)[&id(10)];
    assert_eq!(task.latest, Some(id(101)), "the discard reply is current");

    assert!(
        task.earlier(&c, &task.history, false).is_empty(),
        "the resumed reply carries the answer; the stale claim folds"
    );
    assert_eq!(task.superseded_count(&c), 1);
    assert_eq!(
        task.earlier(&c, &task.history, true),
        [Earlier::Reply(id(99)), Earlier::Reply(id(100))],
        "expanded progress joins it in the order it was written"
    );
}

/// #393, shaped like production turn 42: every resumed attempt restated
/// the work and re-attached the same card, once under another name.
#[test]
fn a_turn_that_parks_repeatedly_keeps_one_copy_of_a_restated_reply() {
    let reply = |number: u128, attempt: Option<i64>, file: Option<&str>| {
        let mut reply = item(number, 10, "assistant");
        reply["attempt"] = json!(attempt);
        if let Some(name) = file {
            reply["parts"] = json!([{"type": "text", "text": format!("Message {number}")},
                {"type": "file", "file": {
                "id": id(1000 + number), "name": name,
                "media_type": "image/png", "size": 572_211
            }}]);
        }
        reply
    };
    let card = Some("recap-final.png");
    for attempts in [false, true] {
        let at = |attempt| attempts.then_some(attempt);
        let items = vec![
            item(1, 10, "user"),
            reply(2, at(1), None),
            reply(3, at(1), Some("recap.png")),
            reply(4, at(1), card),
            reply(5, at(2), card),
            reply(6, at(2), card),
            reply(7, at(3), card),
            reply(8, at(3), card),
            reply(9, at(4), None),
        ];
        let mut finished = turn(10, "completed");
        finished["attempt"] = json!(4);
        let task = &task_replies(&conversation(items, vec![finished]))[&id(10)];
        assert_eq!(task.latest, Some(id(9)), "attempts={attempts}");
        if attempts {
            assert_eq!(
                task.kept,
                [id(4), id(6), id(8)],
                "each attempt's ending text"
            );
            assert_eq!(task.history, [id(2), id(3), id(5), id(7)]);
            assert_eq!(
                task.repeated_files,
                [id(1004), id(1006)].into(),
                "one copy of the card: the last one"
            );
        } else {
            assert_eq!(task.kept, [id(8)], "one copy of the card");
            assert_eq!(task.history, [id(2), id(3), id(4), id(5), id(6), id(7)]);
            assert!(task.repeated_files.is_empty());
        }
    }
}

/// A re-attached file is not a repeated text: attempt 1's "filed" news stays
/// in view after attempt 2 re-sends its chart with other text, and the chart
/// shows once, on the later reply.
#[test]
fn an_ending_reply_keeps_its_text_when_a_later_reply_resends_its_file() {
    let file = |number: u128| {
        json!({"type": "file", "file": {
            "id": id(1000 + number), "name": "chart.png", "media_type": "image/png", "size": 4_096
        }})
    };
    let reply = |number: u128, attempt: i64, parts: Value| {
        let mut reply = item(number, 10, "assistant");
        reply["attempt"] = json!(attempt);
        reply["parts"] = parts;
        reply
    };
    let prose = |number: u128| json!({"type": "text", "text": format!("Message {number}")});
    let mut finished = turn(10, "completed");
    finished["attempt"] = json!(4);
    let mut only_file = reply(4, 3, json!([file(4)]));
    only_file["text"] = json!("[File: chart.png]");
    let items = vec![
        item(1, 10, "user"),
        reply(2, 1, json!([prose(2), file(2)])),
        reply(3, 2, json!([prose(3), file(3)])),
        only_file,
        reply(5, 4, json!([])),
    ];
    let task = &task_replies(&conversation(items, vec![finished]))[&id(10)];
    assert_eq!(
        task.kept,
        [id(2), id(3), id(4)],
        "the last copy of the chart stays, alone"
    );
    assert_eq!(task.repeated_files, [id(1002), id(1003)].into());
    assert!(task.history.is_empty());
}

/// A reply that only re-sends a file has nothing left to show without it.
#[test]
fn an_ending_reply_with_only_a_resent_file_folds() {
    let file = |number: u128| {
        json!([{"type": "file", "file": {
            "id": id(1000 + number), "name": "chart.png", "media_type": "image/png", "size": 4_096
        }}])
    };
    let mut first = item(2, 10, "assistant");
    first["attempt"] = json!(1);
    first["text"] = json!("[File: chart.png]");
    first["parts"] = file(2);
    let mut second = item(3, 10, "assistant");
    second["attempt"] = json!(2);
    second["parts"] = json!([{"type": "text", "text": "Message 3"},
        file(3)[0].clone()]);
    let mut finished = turn(10, "completed");
    finished["attempt"] = json!(2);
    let items = vec![item(1, 10, "user"), first, second];
    let task = &task_replies(&conversation(items, vec![finished]))[&id(10)];
    assert_eq!(task.latest, Some(id(3)));
    assert!(task.kept.is_empty(), "a marker alone is not news");
    assert_eq!(task.history, [id(2)]);
}

/// A resumed attempt reports only what changed, so with three attempts the
/// reply that ended attempt 1 is still news the owner has not read twice.
#[test]
fn every_earlier_attempts_ending_reply_stays_in_view() {
    let reply = |number: u128, attempt: i64| {
        let mut reply = item(number, 10, "assistant");
        reply["attempt"] = json!(attempt);
        reply
    };
    let mut finished = turn(10, "completed");
    finished["attempt"] = json!(3);
    let items = vec![
        item(1, 10, "user"),
        reply(2, 1),
        reply(3, 1),
        reply(4, 2),
        reply(5, 2),
        reply(6, 3),
    ];
    let task = &task_replies(&conversation(items, vec![finished]))[&id(10)];
    assert_eq!(task.latest, Some(id(6)));
    assert_eq!(task.kept, [id(3), id(5)], "each attempt's last word");
    assert_eq!(task.history, [id(2), id(4)], "progress still folds");
}

#[test]
fn a_distinct_earlier_file_stays_beside_a_later_one() {
    let file = |number: u128, size: u64| {
        let mut reply = item(number, 10, "assistant");
        reply["parts"] = json!([{"type": "file", "file": {
            "id": id(1000 + number), "name": "chart.png", "media_type": "image/png", "size": size
        }}]);
        reply
    };
    let c = conversation(
        vec![
            item(1, 10, "user"),
            file(2, 10),
            file(3, 20),
            item(4, 10, "assistant"),
        ],
        vec![turn(10, "completed")],
    );
    assert_eq!(task_replies(&c)[&id(10)].kept, [id(2), id(3)]);
}

#[test]
fn a_text_file_of_the_same_size_but_another_name_stays_kept() {
    let file = |number: u128, name: &str| {
        let mut reply = item(number, 10, "assistant");
        reply["parts"] = json!([{"type": "file", "file": {
            "id": id(1000 + number), "name": name, "media_type": "application/json", "size": 11
        }}]);
        reply
    };
    let c = conversation(
        vec![
            item(1, 10, "user"),
            file(2, "before.json"),
            file(3, "after.json"),
            item(4, 10, "assistant"),
        ],
        vec![turn(10, "completed")],
    );
    assert_eq!(task_replies(&c)[&id(10)].kept, [id(2), id(3)]);
}

/// The turn from the owner's screenshots: "ready for your review" ended
/// attempt 1 on a draft and a question, the owner settled both at 10:05,
/// and attempt 2 replied at 10:06.
fn parked_turn(status: &str, settled: bool) -> Conversation {
    let reply = |number: u128, attempt, at: &str| {
        let mut reply = item(number, 10, "assistant");
        reply["attempt"] = json!(attempt);
        reply["created_at"] = json!(at);
        reply
    };
    let mut items = vec![
        item(1, 10, "user"),
        reply(2, 1, "2026-11-05T10:02:00Z"),
        reply(3, 1, "2026-11-05T10:03:00Z"),
    ];
    if settled {
        items.push(reply(4, 2, "2026-11-05T10:06:00Z"));
    }
    let at = settled.then_some("2026-11-05T10:05:00Z");
    let mut parked = turn(10, status);
    parked["attempt"] = json!(if settled { 2 } else { 1 });
    parked["outgoing_drafts"] = json!([{"id": id(310), "lineage_id": id(311),
        "revision": 1, "content": {"channel": "email", "from": "main@example.invalid",
        "to": ["edward@example.invalid"], "cc": [], "bcc": [], "subject": "Re: help",
        "body": "Hello"}, "version": 1, "status": if settled { "discarded" } else { "pending" },
        "can_approve": !settled, "result_detail": null,
        "updated_at": "2026-11-05T10:03:00Z", "settled_at": at}]);
    parked["questions"] = json!([{"id": id(210), "kind": "choice",
        "title": "Which proposal should I schedule?",
        "choices": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}],
        "status": if settled { "answered" } else { "pending" },
        "answer": settled.then_some("b"), "settled_at": at}]);
    conversation(items, vec![parked])
}

type Rows = Vec<(RowKey, Option<Uuid>)>;

fn placed(c: &Conversation) -> (HashMap<Uuid, TaskReply>, Rows) {
    let mut tasks = task_replies(c);
    let rows = place_cards(c, &mut tasks, crate::app::transcript::turn_card_rows(c));
    (tasks, rows)
}

#[test]
fn a_card_settled_in_a_resumed_turn_reads_between_the_earlier_and_current_reply() {
    for status in ["completed", "running"] {
        let c = parked_turn(status, true);
        let (tasks, rows) = placed(&c);
        let task = &tasks[&id(10)];
        assert!(
            rows.is_empty(),
            "{status}: the cards render inside the task, not as rows: {rows:?}"
        );
        assert_eq!(task.latest, Some(id(4)), "{status}");
        if status == "completed" {
            assert!(
                task.earlier(&c, &task.history, false).is_empty(),
                "attempt 2's answer shows, so attempt 1's reply and cards fold"
            );
            assert_eq!(task.superseded_count(&c), 3);
        } else {
            assert_eq!(
                task.earlier(&c, &task.history, false),
                [
                    Earlier::Reply(id(3)),
                    Earlier::Card(CardKey::Question(id(210))),
                    Earlier::Card(CardKey::Draft(id(310))),
                ],
                "a working attempt's progress reply is folded itself, so it supersedes nothing"
            );
            assert_eq!(task.superseded_count(&c), 0);
        }
        assert_eq!(
            task.earlier(&c, &task.history, true),
            [
                Earlier::Reply(id(2)),
                Earlier::Reply(id(3)),
                Earlier::Card(CardKey::Question(id(210))),
                Earlier::Card(CardKey::Draft(id(310))),
            ],
            "{status}: expanded progress keeps the cards after the reply they followed"
        );
    }
}

/// Two parks: a question answered after attempt 1, a draft discarded
/// after attempt 2. Expanded, each card follows the reply it followed;
/// collapsed, the final reply stands alone.
#[test]
fn every_card_in_a_task_keeps_the_reply_it_followed_in_view() {
    let reply = |number: u128, attempt, at: &str| {
        let mut reply = item(number, 10, "assistant");
        reply["attempt"] = json!(attempt);
        reply["created_at"] = json!(at);
        reply
    };
    let mut done = turn(10, "completed");
    done["attempt"] = json!(3);
    done["questions"] = json!([{"id": id(210), "kind": "choice",
        "title": "Which proposal should I schedule?",
        "choices": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}],
        "status": "answered", "answer": "b", "settled_at": "2026-11-05T10:03:00Z"}]);
    done["outgoing_drafts"] = json!([{"id": id(310), "lineage_id": id(311),
        "revision": 1, "content": {"channel": "email", "from": "main@example.invalid",
        "to": ["edward@example.invalid"], "cc": [], "bcc": [], "subject": "Re: help",
        "body": "Hello"}, "version": 1, "status": "discarded", "can_approve": false,
        "result_detail": null, "updated_at": "2026-11-05T10:05:00Z",
        "settled_at": "2026-11-05T10:05:00Z"}]);
    let c = conversation(
        vec![
            item(1, 10, "user"),
            reply(2, 1, "2026-11-05T10:02:00Z"),
            reply(3, 2, "2026-11-05T10:04:00Z"),
            reply(4, 3, "2026-11-05T10:06:00Z"),
        ],
        vec![done],
    );
    let (tasks, rows) = placed(&c);
    let task = &tasks[&id(10)];
    assert!(
        rows.is_empty(),
        "both cards render inside the task: {rows:?}"
    );
    assert!(task.earlier(&c, &task.history, false).is_empty());
    assert_eq!(task.superseded_count(&c), 4);
    assert_eq!(
        task.earlier(&c, &task.history, true),
        [
            Earlier::Reply(id(2)),
            Earlier::Card(CardKey::Question(id(210))),
            Earlier::Reply(id(3)),
            Earlier::Card(CardKey::Draft(id(310))),
        ],
        "each card follows the reply that asked for it"
    );
    assert!(task.history.is_empty(), "nothing is counted twice");
}

/// The Marketing Manager turn from production: attempt 1 asked Growth
/// before writing anything, so its card anchors on the owner's message;
/// attempt 2 replied and asked Growth again; attempt 3 gave the answer.
/// Once that answer shows, both replies and both delegation cards fold.
/// While attempt 3 works, attempt 2's reply stays as context.
#[test]
fn the_latest_attempts_reply_folds_what_came_before_it() {
    let reply = |number: u128, attempt: i64, at: &str| {
        let mut reply = item(number, 10, "assistant");
        reply["attempt"] = json!(attempt);
        reply["created_at"] = json!(at);
        reply
    };
    let asked = |n: u128, attempt: i64, at: &str| {
        json!({ "id": id(n), "attempt": attempt, "target_bot_id": id(50),
                "target_name": "Growth", "task": "Send the digest numbers",
                "status": "completed", "created_at": at,
                "finished_at": "2026-11-14T21:59:00Z" })
    };
    let mut owner = item(1, 10, "user");
    owner["created_at"] = json!("2026-11-14T21:46:00Z");
    let marketing = |status: &str, attempt: i64, done: bool| {
        let mut t = turn(10, status);
        t["attempt"] = json!(attempt);
        t["delegations"] = json!([
            asked(40, 1, "2026-11-14T21:47:00Z"),
            asked(41, 2, "2026-11-14T21:50:00Z")
        ]);
        let mut items = vec![
            owner.clone(),
            reply(2, 2, "2026-11-14T21:49:00Z"),
            reply(3, 3, "2026-11-14T21:52:00Z"),
        ];
        if done {
            items.push(reply(4, 3, "2026-11-14T21:53:00Z"));
        }
        conversation(items, vec![t])
    };
    let after = marketing("completed", 3, true);
    let (tasks, rows) = placed(&after);
    let task = &tasks[&id(10)];
    assert!(
        rows.is_empty(),
        "both delegations sit inside the task: {rows:?}"
    );
    assert_eq!(task.latest, Some(id(4)));
    assert!(task.earlier(&after, &task.history, false).is_empty());
    assert_eq!(
        task.superseded_count(&after),
        3,
        "attempt 2's reply and both cards"
    );
    assert_eq!(
        task.fold_label(&after, task.history.len() + task.superseded_count(&after)),
        "4 updates"
    );
    let working = marketing("running", 3, false);
    let (tasks, _) = placed(&working);
    let task = &tasks[&id(10)];
    assert_eq!(
        task.superseded_count(&working),
        1,
        "attempt 2's reply still shows and keeps attempt 1's card folded"
    );
    assert_eq!(
        task.earlier(&working, &task.history, false),
        [
            Earlier::Reply(id(2)),
            Earlier::Card(CardKey::Handoff(id(41)))
        ]
    );
}

/// A reply with a file no later reply delivers stays beside the final
/// reply, because text cannot carry the file.
#[test]
fn a_delivered_file_stays_beside_the_final_reply() {
    let mut chart = item(2, 10, "assistant");
    chart["attempt"] = json!(1);
    chart["parts"] = json!([{"type": "text", "text": "Message 2"},
        {"type": "file", "file": {"id": id(1002), "name": "chart.png",
        "media_type": "image/png", "size": 4_096}}]);
    let mut last = item(3, 10, "assistant");
    last["attempt"] = json!(2);
    let mut done = turn(10, "completed");
    done["attempt"] = json!(2);
    let c = conversation(vec![item(1, 10, "user"), chart, last], vec![done]);
    let task = &task_replies(&c)[&id(10)];
    assert_eq!(
        task.earlier(&c, &task.history, false),
        [Earlier::Reply(id(2))]
    );
}

#[test]
fn a_pending_card_keeps_its_row_below_the_reply_asking_for_it() {
    let c = parked_turn("waiting", false);
    let (tasks, rows) = placed(&c);
    let task = &tasks[&id(10)];
    assert_eq!(task.anchor, Some(id(3)));
    assert!(task.cards.is_empty());
    assert_eq!(
        rows,
        [
            (RowKey::Card(CardKey::Question(id(210))), Some(id(3))),
            (RowKey::Card(CardKey::Draft(id(310))), Some(id(3))),
        ]
    );
}

#[test]
fn a_card_settled_after_a_single_attempts_last_reply_keeps_its_row() {
    let c = {
        let mut reply = item(3, 10, "assistant");
        reply["created_at"] = json!("2026-11-05T10:03:00Z");
        let mut single = turn(10, "completed");
        single["outgoing_drafts"] = json!([{"id": id(310), "lineage_id": id(311),
            "revision": 1, "content": {"channel": "email", "from": "main@example.invalid",
            "to": ["edward@example.invalid"], "cc": [], "bcc": [], "subject": "Re: help",
            "body": "Hello"}, "version": 1, "status": "sent", "can_approve": false,
            "result_detail": null, "updated_at": "2026-11-05T10:05:00Z",
            "settled_at": "2026-11-05T10:05:00Z"}]);
        conversation(vec![item(1, 10, "user"), reply], vec![single])
    };
    let (tasks, rows) = placed(&c);
    let task = &tasks[&id(10)];
    assert!(task.cards.is_empty());
    assert!(task.earlier(&c, &task.history, true).is_empty());
    assert_eq!(rows, [(RowKey::Card(CardKey::Draft(id(310))), Some(id(3)))]);
}

#[test]
fn an_unfinished_turn_keeps_its_status_row_after_a_notice() {
    let rule = json!({
        "version": 3, "section": "New owner messages steer, not stop", "change": "added",
        "owner_words": "Me sending another message shouldn't stop you", "diff": []
    });
    let bot = json!({
        "bot_id": id(20), "name": "Auto", "creator_bot_id": id(21),
        "creator_name": "Tech Manager", "purpose": "Own the routines."
    });
    for (field, value) in [("rules_update", rule), ("bot_created", bot)] {
        let mut notice = item(2, 10, "status");
        notice[field] = value;
        for (status, state) in [
            ("queued", ReplyState::Queued),
            ("preparing", ReplyState::Working),
            ("sending", ReplyState::Working),
            ("running", ReplyState::Working),
            ("waiting", ReplyState::Waiting),
            ("cancelling", ReplyState::Stopping),
        ] {
            let mut resumed = turn(10, status);
            resumed["attempt"] = json!(2);
            let c = conversation(vec![item(1, 10, "user"), notice.clone()], vec![resumed]);
            let replies = task_replies(&c);
            let reply = replies.get(&id(10)).unwrap_or_else(|| {
                panic!("a {status} turn ending in a {field} notice lost its status row")
            });
            assert_eq!(reply.state, state);
            assert_eq!(
                reply.anchor,
                Some(id(1)),
                "the notice does not move the status row"
            );
        }
        let c = conversation(
            vec![item(1, 10, "user"), notice],
            vec![turn(10, "completed")],
        );
        assert!(
            task_replies(&c).is_empty(),
            "a finished {field} turn still shows no empty task card"
        );
    }
}

#[test]
fn a_message_the_reply_took_adds_no_reply_of_its_own() {
    let mut joined = turn(11, "completed");
    joined["steered_into"] = json!(id(10));
    joined["steer_status"] = json!("delivered");
    let c = conversation(
        vec![
            item(1, 10, "user"),
            item(2, 11, "user"),
            item(3, 10, "assistant"),
        ],
        vec![turn(10, "completed"), joined],
    );
    assert!(
        !task_replies(&c).contains_key(&id(11)),
        "the reply that took it answers both"
    );
}

/// #565: the owner sends three messages while a reply waits on a job, and
/// the bot answers each one before the job's result ends the reply.
fn joined_reply(status: &str, attempt: i64, replies: &[(u128, i64)]) -> Conversation {
    let mut items = vec![item(1, 20, "user")];
    for (number, joined) in [(3, 21), (5, 22), (7, 23)] {
        items.push(item(number, joined, "user"));
    }
    for &(number, attempt) in replies {
        let mut reply = item(number, 20, "assistant");
        reply["attempt"] = json!(attempt);
        items.push(reply);
    }
    let mut turns = vec![{
        let mut reply = turn(20, status);
        reply["attempt"] = json!(attempt);
        reply
    }];
    for joined in [21, 22, 23] {
        let mut message = turn(joined, "queued");
        message["steered_into"] = json!(id(20));
        message["steer_status"] = json!("delivered");
        turns.push(message);
    }
    conversation(items, turns)
}

#[test]
fn each_joined_message_keeps_the_answer_the_bot_gave_it() {
    let c = joined_reply(
        "completed",
        5,
        &[(2, 1), (4, 2), (6, 3), (8, 4), (9, 5), (10, 5)],
    );
    let task = &task_replies(&c)[&id(20)];
    assert_eq!(
        task.answers,
        [id(2), id(4), id(6), id(8)],
        "each message reads after the answer before it and before its own"
    );
    assert_eq!(task.latest, Some(id(10)), "the job's result ends the reply");
    assert_eq!(task.anchor, Some(id(10)));
    assert_eq!(task.history, [id(9)], "a status line still folds");
    assert!(task.kept.is_empty(), "{:?}", task.kept);
}

fn rows(c: &Conversation) -> Vec<RowKey> {
    crate::app::transcript::transcript_rows(c, &task_replies(c), Vec::new())
}

fn items_then_task(items: &[u128]) -> Vec<RowKey> {
    items
        .iter()
        .map(|&n| RowKey::Item(id(n)))
        .chain([RowKey::Task(id(20))])
        .collect()
}

#[test]
fn the_joined_conversation_reads_message_answer_message_answer() {
    let c = joined_reply(
        "completed",
        5,
        &[(2, 1), (4, 2), (6, 3), (8, 4), (9, 5), (10, 5)],
    );
    assert_eq!(rows(&c), items_then_task(&[1, 2, 3, 4, 5, 6, 7, 8]));
}

#[test]
fn a_reply_that_just_took_a_message_works_below_it() {
    let c = joined_reply("running", 4, &[(2, 1), (4, 2), (6, 3)]);
    let task = &task_replies(&c)[&id(20)];
    assert_eq!(task.answers, [id(2), id(4), id(6)]);
    assert_eq!(task.latest, None, "nothing answers the newest message yet");
    assert_eq!(
        rows(&c),
        items_then_task(&[1, 2, 3, 4, 5, 6, 7]),
        "the working reply reads below the message it works on"
    );
}

#[test]
fn a_message_taken_mid_attempt_keeps_the_first_reply_after_it() {
    let c = joined_reply(
        "completed",
        1,
        &[(2, 1), (4, 1), (6, 1), (8, 1), (9, 1), (10, 1)],
    );
    let task = &task_replies(&c)[&id(20)];
    assert_eq!(task.answers, [id(2), id(4), id(6), id(8)]);
    assert_eq!(task.latest, Some(id(10)));
    assert_eq!(
        task.history,
        [id(9)],
        "progress after the first reply folds"
    );
}

#[test]
fn an_answer_does_not_make_a_folded_update_look_like_an_attempts_end() {
    let reply = |number, attempt| {
        let mut reply = item(number, 20, "assistant");
        reply["attempt"] = json!(attempt);
        reply
    };
    let mut running = turn(20, "running");
    running["attempt"] = json!(2);
    let mut joined = turn(21, "queued");
    joined["steered_into"] = json!(id(20));
    joined["steer_status"] = json!("delivered");
    let c = conversation(
        vec![
            item(1, 20, "user"),
            reply(2, 1),
            reply(3, 1),
            item(4, 21, "user"),
            reply(5, 2),
        ],
        vec![running, joined],
    );
    let task = &task_replies(&c)[&id(20)];
    assert_eq!(task.answers, [id(3)]);
    assert_eq!(
        task.folds,
        HashMap::from([(id(3), vec![id(2)])]),
        "an update inside attempt 1 still folds, above the message"
    );
    assert!(task.kept.is_empty(), "{:?}", task.kept);
}

#[test]
fn a_reply_reads_under_the_bots_name_unless_its_turns_reply_is_just_above() {
    let c = joined_reply("completed", 1, &[(2, 1), (4, 1)]);
    let item = |n| RowKey::Item(id(n));
    let starts = |keys: &[RowKey]| crate::app::transcript::starts_runs(Some(&c), keys);
    assert_eq!(starts(&[item(1), item(2), item(4)]), [true, true, false]);
    assert_eq!(
        starts(&[item(1), item(4)]),
        [true, true],
        "a reply after a folded update starts its own run"
    );
}

/// #618: a turn parked on a job after two attempts of progress, then an
/// owner message (6) joins it, and more items arrive after it.
fn parked_then_joined(
    status: &str,
    attempt: i64,
    after: &[(u128, i64)],
) -> (Vec<Value>, Vec<Value>) {
    let reply = |number, attempt| {
        let mut reply = item(number, 20, "assistant");
        reply["attempt"] = json!(attempt);
        reply
    };
    let mut items = vec![
        item(1, 20, "user"),
        reply(2, 1),
        reply(3, 1),
        reply(4, 2),
        reply(5, 2),
        item(6, 21, "user"),
    ];
    items.extend(
        after
            .iter()
            .map(|&(number, attempt)| reply(number, attempt)),
    );
    let mut parked = turn(20, status);
    parked["attempt"] = json!(attempt);
    let mut joined = turn(21, "queued");
    joined["steered_into"] = json!(id(20));
    joined["steer_status"] = json!("delivered");
    (items, vec![parked, joined])
}

#[test]
fn a_message_joining_a_parked_turn_keeps_the_turns_updates_above_it() {
    let (items, turns) = parked_then_joined("waiting", 2, &[]);
    let c = conversation(items, turns);
    let task = &task_replies(&c)[&id(20)];
    assert_eq!(task.answers, [id(5)]);
    assert_eq!(
        task.folds,
        HashMap::from([(id(5), vec![id(2), id(3), id(4)])]),
        "the earlier updates fold under the reply the owner saw"
    );
    assert_eq!(task.latest, None);
    assert!(task.history.is_empty(), "{:?}", task.history);
    assert!(task.kept.is_empty(), "{:?}", task.kept);
    assert_eq!(
        rows(&c),
        [
            RowKey::Item(id(1)),
            RowKey::Item(id(5)),
            RowKey::Item(id(6)),
            RowKey::Task(id(20))
        ],
        "only an empty working reply reads under the new message"
    );
}

#[test]
fn a_joined_turns_new_updates_count_from_the_message_live_and_reloaded() {
    let (items, turns) = parked_then_joined("waiting", 2, &[]);
    let mut live = conversation(items, turns);
    let (_, mut turns) = parked_then_joined("running", 3, &[]);
    live.apply(&Frame::decode(
        Some("test:1".into()),
        &json!({ "event": "turn.updated", "data": json!({"turn": turns.remove(0)}) }),
    ))
    .unwrap();
    let (items, _) = parked_then_joined("running", 3, &[(7, 3), (8, 3)]);
    for (seq, new) in [(2, &items[6]), (3, &items[7])] {
        live.apply(&Frame::decode(
            Some(format!("test:{seq}")),
            &json!({ "event": "item.upsert", "data": json!({"item": new}) }),
        ))
        .unwrap();
    }
    let (items, turns) = parked_then_joined("running", 3, &[(7, 3), (8, 3)]);
    let reloaded = conversation(items, turns);
    assert_eq!(task_replies(&live), task_replies(&reloaded));
    let task = &task_replies(&reloaded)[&id(20)];
    assert_eq!(task.folds[&id(5)], [id(2), id(3), id(4)]);
    assert_eq!(task.answers, [id(5), id(7)]);
    assert_eq!(task.latest, Some(id(8)));
    assert!(task.history.is_empty(), "{:?}", task.history);
    assert_eq!(
        rows(&reloaded),
        [1, 5, 6, 7]
            .map(|n| RowKey::Item(id(n)))
            .into_iter()
            .chain([RowKey::Task(id(20))])
            .collect::<Vec<_>>(),
    );
}

#[test]
fn a_card_after_a_folded_update_reads_after_the_reply_it_folds_under() {
    let (items, turns) = parked_then_joined("waiting", 2, &[]);
    let c = conversation(items, turns);
    let mut tasks = task_replies(&c);
    let card = RowKey::Card(CardKey::Question(id(300)));
    let left = place_cards(
        &c,
        &mut tasks,
        vec![(id(20), CardKey::Question(id(300)), Some(id(3)))],
    );
    assert_eq!(left, [(card, Some(id(5)))]);
    assert!(tasks[&id(20)].cards.is_empty());
    assert_eq!(
        crate::app::transcript::transcript_rows(&c, &tasks, left),
        [
            RowKey::Item(id(1)),
            RowKey::Item(id(5)),
            card,
            RowKey::Item(id(6)),
            RowKey::Task(id(20))
        ],
    );
}

#[test]
fn a_file_from_before_a_joined_message_stays_in_view_above_it() {
    let (mut items, turns) = parked_then_joined("waiting", 2, &[]);
    items[2]["parts"] = json!([{"type": "file", "file": {"id": id(400), "name": "report.pdf",
        "media_type": "application/pdf", "size": 10}}]);
    let c = conversation(items, turns);
    let task = &task_replies(&c)[&id(20)];
    assert_eq!(task.answers, [id(3), id(5)]);
    assert_eq!(task.folds[&id(5)], [id(2), id(4)]);
}

fn pdf(file: u128) -> Value {
    json!([{"type": "file", "file": {"id": id(file), "name": "report.pdf",
        "media_type": "application/pdf", "size": 10}}])
}

#[test]
fn a_file_sent_again_later_folds_with_the_update_that_first_sent_it() {
    let (mut items, turns) = parked_then_joined("running", 3, &[(7, 3)]);
    items[2]["parts"] = pdf(400);
    items[6]["parts"] = pdf(401);
    let task = &task_replies(&conversation(items, turns))[&id(20)];
    assert_eq!(task.answers, [id(5)]);
    assert_eq!(task.folds[&id(5)], [id(2), id(3), id(4)]);
}

#[test]
fn a_message_waits_below_a_joined_status_until_the_reply_takes_it() {
    let (items, mut turns) = parked_then_joined("waiting", 2, &[]);
    turns[1]["steer_status"] = json!("pending");
    let mut c = conversation(items, turns.clone());
    let tasks = task_replies(&c);
    assert_eq!(tasks[&id(21)].state, ReplyState::Joined);
    assert_eq!(
        rows(&c),
        [
            RowKey::Item(id(1)),
            RowKey::Item(id(5)),
            RowKey::Item(id(6)),
            RowKey::Task(id(21)),
            RowKey::Task(id(20))
        ],
    );
    turns[1]["steer_status"] = json!("delivered");
    c.apply(&Frame::decode(
        Some("test:1".into()),
        &json!({ "event": "turn.updated", "data": json!({"turn": turns[1]}) }),
    ))
    .unwrap();
    assert_eq!(
        rows(&c),
        [1, 5, 6]
            .map(|n| RowKey::Item(id(n)))
            .into_iter()
            .chain([RowKey::Task(id(20))])
            .collect::<Vec<_>>(),
    );
}

#[test]
fn a_reply_that_parked_without_writing_works_below_the_message_that_joins_it() {
    let (items, turns) = parked_then_joined("waiting", 1, &[]);
    let items: Vec<_> = items
        .into_iter()
        .filter(|item| item["kind"] == "user")
        .collect();
    let c = conversation(items, turns);
    assert_eq!(task_replies(&c)[&id(20)].anchor, Some(id(6)));
    assert_eq!(
        rows(&c),
        [
            RowKey::Item(id(1)),
            RowKey::Item(id(6)),
            RowKey::Task(id(20))
        ],
    );
}

/// #764: a long turn re-sends its growing notes file on each wake. Each
/// revision supersedes the one before, so only the newest stays in view.
#[test]
fn a_revised_document_folds_the_replies_carrying_its_earlier_revisions() {
    let reply = |number: u128, attempt: i64, size: Option<u64>| {
        let mut reply = item(number, 20, "assistant");
        reply["attempt"] = json!(attempt);
        if let Some(size) = size {
            reply["parts"] = json!([{"type": "text", "text": format!("Message {number}")},
                {"type": "file", "file": {"id": id(1000 + number), "name": "batch.md",
                    "media_type": "text/markdown", "size": size}}]);
        }
        reply
    };
    let mut finished = turn(20, "completed");
    finished["attempt"] = json!(6);
    let mut joined = turn(21, "completed");
    joined["steered_into"] = json!(id(20));
    joined["steer_status"] = json!("delivered");
    let c = conversation(
        vec![
            item(1, 20, "user"),
            reply(2, 1, Some(1_170)),
            reply(3, 2, Some(1_510)),
            item(4, 21, "user"),
            reply(5, 3, Some(1_762)),
            reply(6, 4, Some(2_012)),
            reply(7, 5, Some(2_270)),
            reply(8, 6, None),
        ],
        vec![finished, joined],
    );
    let task = &task_replies(&c)[&id(20)];
    assert_eq!(task.latest, Some(id(8)));
    assert_eq!(
        task.answers,
        [id(3), id(5)],
        "the replies around the message"
    );
    assert_eq!(task.folds, HashMap::from([(id(3), vec![id(2)])]));
    assert_eq!(
        task.earlier(&c, &task.history, false),
        [Earlier::Reply(id(7))],
        "only the newest revision stays beside the final reply"
    );
    assert!(
        task.repeated_files.is_empty(),
        "each folded revision keeps its own link"
    );
}

#[test]
fn a_multi_minute_tool_call_names_the_step_and_clears_while_keeping_updates() {
    let mut c = conversation(
        vec![
            item(1, 10, "user"),
            json!({"id": id(2), "seq": 2, "turn_id": id(10), "kind": "assistant", "text": "Step 1: checking config."}),
            json!({"id": id(3), "seq": 3, "turn_id": id(10), "kind": "assistant", "text": "Step 2: searching files."}),
            json!({"id": id(4), "seq": 4, "turn_id": id(10), "kind": "assistant", "text": "Step 3: running the build."}),
        ],
        vec![turn(10, "running")],
    );
    let replies = task_replies(&c);
    let task = &replies[&id(10)];
    let hidden = task.history.len() + usize::from(task.latest.is_some());
    assert_eq!(task.fold_label(&c, hidden), "3 updates");
    let now: DateTime<Utc> = "2026-11-05T10:05:10Z".parse().unwrap();
    assert_eq!(
        task.working_line(now),
        WorkingLine::Summary("Step 3: running the build.".into())
    );

    let step_start: DateTime<Utc> = "2026-11-05T10:01:00Z".parse().unwrap();
    c.apply_step(Some(else_wire::turns::TurnStep {
        turn_id: id(10),
        step: ActiveStep {
            kind: else_wire::turns::StepKind::Command,
            started_at: step_start,
            quiet_since: None,
        },
    }));
    let task = &task_replies(&c)[&id(10)];
    assert_eq!(
        task.working_line(now),
        WorkingLine::Step("Running a command · 4m 10s".into())
    );

    c.apply_step(Some(else_wire::turns::TurnStep {
        turn_id: id(10),
        step: ActiveStep {
            kind: else_wire::turns::StepKind::Command,
            started_at: step_start,
            quiet_since: Some("2026-11-05T10:03:35Z".parse().unwrap()),
        },
    }));
    let task = &task_replies(&c)[&id(10)];
    assert_eq!(
        task.working_line(now),
        WorkingLine::Step("Running a command · 4m 10s · no update for 1m 35s".into())
    );

    c.apply_step(None);
    let task = &task_replies(&c)[&id(10)];
    assert_eq!(
        task.working_line(now),
        WorkingLine::Summary("Step 3: running the build.".into())
    );
}

#[test]
fn joined_message_status_tracks_steering_capability_active_step_and_parked_target() {
    let now: DateTime<Utc> = "2026-11-05T10:05:10Z".parse().unwrap();

    let mut steering_target = turn(10, "running");
    steering_target["provider_id"] = json!("claude");
    steering_target["steers_mid_turn"] = json!(true);
    steering_target["started_at"] = json!("2026-11-05T10:00:00Z");
    steering_target["step_started_at"] = json!("2026-11-05T10:04:00Z");
    let mut steering_joined = turn(11, "queued");
    steering_joined["provider_id"] = json!("claude");
    steering_joined["steers_mid_turn"] = json!(true);
    steering_joined["steered_into"] = json!(id(10));
    steering_joined["steer_status"] = json!("sending");
    let mut c = conversation(
        vec![item(1, 10, "user"), item(2, 11, "user")],
        vec![steering_target, steering_joined],
    );
    let tasks = task_replies(&c);
    assert_eq!(
        tasks[&id(11)].status_label(&c, now),
        Some(("Will read after current step · 1m 10s".into(), false))
    );
    assert!(crate::app::transcript::ticking(
        std::iter::once(&tasks[&id(11)]),
        Some(&c)
    ));

    let step_start: DateTime<Utc> = "2026-11-05T10:01:00Z".parse().unwrap();
    c.apply_step(Some(else_wire::turns::TurnStep {
        turn_id: id(10),
        step: ActiveStep {
            kind: else_wire::turns::StepKind::Command,
            started_at: step_start,
            quiet_since: None,
        },
    }));
    let tasks = task_replies(&c);
    assert_eq!(
        tasks[&id(10)].working_line(now),
        WorkingLine::Step("Running a command · 4m 10s".into())
    );
    assert_eq!(
        tasks[&id(11)].status_label(&c, now),
        Some(("Will read after current step · 4m 10s".into(), false))
    );

    let mut non_steering_target = turn(20, "running");
    non_steering_target["provider_id"] = json!("grok");
    non_steering_target["steers_mid_turn"] = json!(false);
    non_steering_target["started_at"] = json!("2026-11-05T10:00:00Z");
    non_steering_target["step_started_at"] = json!("2026-11-05T10:04:00Z");
    let mut non_steering_joined = turn(21, "queued");
    non_steering_joined["provider_id"] = json!("grok");
    non_steering_joined["steers_mid_turn"] = json!(false);
    non_steering_joined["steered_into"] = json!(id(20));
    non_steering_joined["steer_status"] = json!("pending");
    let mut c = conversation(
        vec![item(1, 20, "user"), item(2, 21, "user")],
        vec![non_steering_target, non_steering_joined],
    );
    c.apply_step(Some(else_wire::turns::TurnStep {
        turn_id: id(20),
        step: ActiveStep {
            kind: else_wire::turns::StepKind::Command,
            started_at: step_start,
            quiet_since: None,
        },
    }));
    let tasks = task_replies(&c);
    assert_eq!(
        tasks[&id(21)].status_label(&c, now),
        Some(("Will read when this reply finishes".into(), false))
    );
    assert!(!crate::app::transcript::ticking(
        std::iter::once(&tasks[&id(21)]),
        Some(&c)
    ));

    let mut parked_target = turn(30, "waiting");
    parked_target["provider_id"] = json!("claude");
    parked_target["steers_mid_turn"] = json!(true);
    parked_target["started_at"] = json!("2026-11-05T10:00:00Z");
    let mut parked_joined = turn(31, "queued");
    parked_joined["provider_id"] = json!("claude");
    parked_joined["steers_mid_turn"] = json!(true);
    parked_joined["steered_into"] = json!(id(30));
    parked_joined["steer_status"] = json!("pending");
    let c = conversation(
        vec![item(1, 30, "user"), item(2, 31, "user")],
        vec![parked_target, parked_joined],
    );
    let tasks = task_replies(&c);
    assert_eq!(
        tasks[&id(31)].status_label(&c, now),
        Some(("Will read when this reply continues".into(), false))
    );
    assert!(!crate::app::transcript::ticking(
        std::iter::once(&tasks[&id(31)]),
        Some(&c)
    ));
}
