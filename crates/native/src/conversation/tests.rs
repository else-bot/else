//! What the phone shows of a conversation, from the server's events.

use super::*;
use else_client::model::Frame;
use else_wire::conversation::Snapshot;
use serde_json::json;

const TURN: &str = "00000000-0000-0000-0000-000000000001";
const REQUEST: &str = "00000000-0000-0000-0000-000000000003";

#[test]
fn a_card_key_reads_back_as_written() {
    let key: AskKey = "d-00000000-0000-0000-0000-00000000000b".parse().unwrap();
    assert_eq!(
        key,
        AskKey {
            kind: AskKind::Draft,
            id: "00000000-0000-0000-0000-00000000000b".parse().unwrap(),
        }
    );
    assert_eq!(key.to_string(), "d-00000000-0000-0000-0000-00000000000b");
}

#[test]
fn a_malformed_card_key_is_refused() {
    for key in [
        "",
        "q-",
        "q-nope",
        "x-00000000-0000-0000-0000-00000000000b",
        "00000000-0000-0000-0000-00000000000b",
        "q-0000000000000000000000000000000b",
        "q-{00000000-0000-0000-0000-00000000000b}",
        "q-urn:uuid:00000000-0000-0000-0000-00000000000b",
        "q-00000000-0000-0000-0000-00000000000B",
    ] {
        assert_eq!(
            key.parse::<AskKey>(),
            Err(format!("{key} is not a card key."))
        );
    }
}

fn conversation() -> Conversation {
    let snapshot: Snapshot = serde_json::from_value(json!({
        "selected_provider_id": null,
        "event_cursor": "srv:bot:4",
        "items": [{
            "id": "00000000-0000-0000-0000-000000000002", "seq": 1, "turn_id": TURN,
            "request_id": null, "kind": "assistant", "text": "Hel", "provider_id": "codex",
        }],
        "turns": [{
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "running", "error": null, "effect_uncertain": false,
        }],
        "activity": { "phase": "working", "active_turn_id": TURN, "queued_count": 0 },
        "older_before_seq": null,
    }))
    .unwrap();
    Conversation::from_snapshot(snapshot).unwrap()
}

fn apply(conversation: &mut Conversation, seq: i64, message: serde_json::Value) {
    let frame = Frame::decode(Some(format!("srv:bot:{seq}")), &message);
    conversation.apply(&frame).unwrap();
}

#[test]
fn a_pending_question_is_an_ask_until_answered() {
    let mut conversation = conversation();
    let question = |status: &str| {
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "waiting", "error": null, "effect_uncertain": false,
            "questions": [{
                "id": "00000000-0000-0000-0000-00000000000a", "kind": "choice",
                "title": "Which plan?", "choices": [{ "id": "a", "label": "A" }],
                "status": status,
            }],
        }}})
    };
    apply(&mut conversation, 5, question("pending"));
    assert!(matches!(&asks(&conversation)[..], [Ask::Question(q)] if q.title == "Which plan?"));
    let mut answered = question("answered");
    answered["data"]["turn"]["questions"][0]["answer"] = json!("a");
    apply(&mut conversation, 6, answered);
    assert_eq!(asks(&conversation), vec![]);
    assert_eq!(
        rows(&conversation).last(),
        Some(&Row::Note {
            id: "00000000-0000-0000-0000-00000000000a".parse().unwrap(),
            text: "You answered “Which plan?”: A".into(),
        })
    );
}

#[test]
fn a_receipt_shows_once_where_it_settled_when_two_turns_messages_mix() {
    let other = "00000000-0000-0000-0000-000000000009";
    let item = |seq: i64, turn: &str, kind: &str| {
        json!({
            "id": format!("00000000-0000-0000-0000-0000000000f{seq}"), "seq": seq,
            "turn_id": turn, "request_id": null, "kind": kind, "text": format!("m{seq}"),
            "provider_id": null, "created_at": format!("2026-11-23T10:0{seq}:00Z"),
        })
    };
    let turn = |id: &str, no: i64, questions: serde_json::Value| {
        json!({
            "id": id, "request_id": id, "turn_no": no, "provider_id": "codex",
            "status": "completed", "error": null, "effect_uncertain": false,
            "questions": questions,
        })
    };
    let snapshot: Snapshot = serde_json::from_value(json!({
        "selected_provider_id": null, "event_cursor": "srv:bot:4",
        "items": [
            item(1, TURN, "user"), item(2, other, "user"),
            item(3, TURN, "assistant"), item(4, other, "assistant"),
        ],
        "turns": [
            turn(TURN, 1, json!([{
                "id": "00000000-0000-0000-0000-00000000000a", "kind": "choice",
                "title": "Which plan?", "choices": [{ "id": "a", "label": "A" }],
                "status": "skipped", "settled_at": "2026-11-23T10:01:30Z",
            }])),
            turn(other, 2, json!([])),
        ],
        "activity": { "phase": "idle", "active_turn_id": null, "queued_count": 0 },
        "older_before_seq": null,
    }))
    .unwrap();
    let conversation = Conversation::from_snapshot(snapshot).unwrap();
    let keys: Vec<String> = rows(&conversation).iter().map(Row::key).collect();
    assert_eq!(
        keys,
        [
            "00000000-0000-0000-0000-0000000000f1",
            "00000000-0000-0000-0000-00000000000a",
            "00000000-0000-0000-0000-0000000000f2",
            "00000000-0000-0000-0000-0000000000f3",
            "00000000-0000-0000-0000-0000000000f4",
        ]
    );
}

#[test]
fn a_pending_secret_request_is_an_ask_until_settled() {
    let mut conversation = conversation();
    let request = |status: &str| {
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "waiting", "error": null, "effect_uncertain": false,
            "secret_requests": [{
                "id": "00000000-0000-0000-0000-00000000000b", "name": "smtp",
                "reason": "To send mail", "env": ["SMTP_PASSWORD"],
                "description": null, "website": null, "status": status,
            }],
        }}})
    };
    apply(&mut conversation, 5, request("pending"));
    assert!(matches!(&asks(&conversation)[..], [Ask::Secret(r)] if r.name == "smtp"));
    apply(&mut conversation, 6, request("cancelled"));
    assert_eq!(asks(&conversation), vec![]);
    assert_eq!(
        rows(&conversation).last(),
        Some(&Row::Note {
            id: "00000000-0000-0000-0000-00000000000b".parse().unwrap(),
            text: "smtp was not saved".into(),
        })
    );
}

#[test]
fn a_pending_owner_notice_is_an_ask_until_handled() {
    let mut conversation = conversation();
    let notice = |status: &str| {
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "completed", "error": null, "effect_uncertain": false,
            "owner_notices": [{
                "id": "00000000-0000-0000-0000-00000000000c",
                "bot_id": "00000000-0000-0000-0000-00000000000d", "turn_id": TURN,
                "kind": "blocked", "summary": "The DNS zone is locked.",
                "tried": "dig", "status": status,
                "created_at": "2026-11-23T10:00:00Z", "settled_at": null,
            }],
        }}})
    };
    apply(&mut conversation, 5, notice("pending"));
    assert!(
        matches!(&asks(&conversation)[..], [Ask::Notice(n)] if n.summary == "The DNS zone is locked.")
    );
    apply(&mut conversation, 6, notice("dismissed"));
    assert_eq!(asks(&conversation), vec![]);
    assert_eq!(
        rows(&conversation).last(),
        Some(&Row::Note {
            id: "00000000-0000-0000-0000-00000000000c".parse().unwrap(),
            text: "Handled · The DNS zone is locked.".into(),
        })
    );
    apply(&mut conversation, 7, notice("superseded"));
    assert_eq!(asks(&conversation), vec![]);
}

#[test]
fn a_pending_skill_install_is_an_ask_until_answered() {
    let mut conversation = conversation();
    let install = |status: &str, scope: serde_json::Value| {
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "completed", "error": null, "effect_uncertain": false,
            "skill_installs": [{
                "id": "00000000-0000-0000-0000-00000000000e", "skill_id": "brand",
                "name": "Brand guidelines", "description": "House style.",
                "reason": "On brand.", "files": [], "env": ["BRAND_API_KEY"],
                "source": { "url": "u", "repo": "anthropics/skills",
                            "path": "skills/brand", "commit": "abcdef1" },
                "secret": "brand", "status": status, "scope": scope,
                "key_stored": false, "created_at": "2026-11-23T10:00:00Z",
                "settled_at": null,
            }],
        }}})
    };
    apply(&mut conversation, 5, install("pending", json!(null)));
    assert!(matches!(&asks(&conversation)[..], [Ask::Skill(i)] if i.name == "Brand guidelines"));
    apply(&mut conversation, 6, install("installed", json!("bot")));
    assert_eq!(asks(&conversation), vec![]);
    assert_eq!(
        rows(&conversation).last(),
        Some(&Row::Note {
            id: "00000000-0000-0000-0000-00000000000e".parse().unwrap(),
            text: "Installed Brand guidelines for this bot · key not set".into(),
        })
    );
}

#[test]
fn a_reaction_shows_on_the_message_it_is_about() {
    let mut conversation = conversation();
    let bot_item = "00000000-0000-0000-0000-000000000002";
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000010", "seq": 2, "turn_id": TURN,
            "request_id": REQUEST, "kind": "user", "text": "👍 Feedback on …",
            "provider_id": null,
            "reaction": { "item_id": bot_item, "kind": "thumbs_up" },
        }}}),
    );
    let rows = rows(&conversation);
    assert_eq!(rows.len(), 1, "the reaction itself is no row");
    assert!(matches!(
        &rows[0],
        Row::Bot {
            reaction: Some(ReactionKind::ThumbsUp),
            ..
        }
    ));
}

#[test]
fn a_task_answer_is_a_card_and_its_open_ask_waits_here_too() {
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000011", "seq": 2, "turn_id": TURN,
            "request_id": null, "kind": "status", "text": "Three spaces found.",
            "provider_id": null,
            "bot_reply": {
                "sender_bot_id": "00000000-0000-0000-0000-00000000000d",
                "sender_name": "Scout", "prompt": "Find coworking spaces.",
                "status": "completed", "title": "Coworking",
                "asks": [{
                    "id": "00000000-0000-0000-0000-00000000000c",
                    "bot_id": "00000000-0000-0000-0000-00000000000d",
                    "bot_name": "Scout", "turn_id": TURN, "kind": "decision",
                    "summary": "Pick one of the three.", "status": "pending",
                    "created_at": "2026-11-23T10:00:00Z",
                }],
            },
        }}}),
    );
    let row = rows(&conversation).pop().unwrap();
    let Row::Exchange(exchange) = row else {
        panic!("an exchange row")
    };
    assert_eq!(exchange.peer_name, "Scout");
    assert!(matches!(
        &exchange.kind,
        ExchangeKind::Answered { answer, .. } if answer == "Three spaces found."
    ));
    assert_eq!(exchange.activity, Activity::NeedsYou, "its ask is open");
    assert_eq!(exchange.activity.label(), "Needs you");
    assert!(exchange.activity.opens(false));
    assert!(
        matches!(&asks(&conversation)[..], [Ask::Notice(n)] if n.summary == "Pick one of the three.")
    );
}

#[test]
fn mail_that_woke_the_bot_comes_before_its_reply_once() {
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "completed", "error": null, "effect_uncertain": false,
            "mail": [{
                "account_id": "00000000-0000-0000-0000-0000000000a1",
                "message": { "folder": "INBOX", "uid_validity": 1, "uid": 7 },
                "subject": "Invoice 42", "sender": "Ledger <ap@example.com>",
            }],
        }}}),
    );
    let rows = rows(&conversation);
    assert!(
        matches!(&rows[0], Row::Mail { mails, .. } if mails[0].subject.as_deref() == Some("Invoice 42"))
    );
    assert!(matches!(&rows[1], Row::Bot { .. }));
    assert_eq!(rows.len(), 2);
}

#[test]
fn mail_whose_turn_wrote_nothing_still_shows_with_its_outcome() {
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": "00000000-0000-0000-0000-0000000000f1", "request_id": REQUEST,
            "turn_no": 2, "provider_id": "codex", "status": "failed",
            "error": { "code": "provider_failed", "message": "Codex is signed out." },
            "effect_uncertain": false,
            "mail": [{
                "account_id": "00000000-0000-0000-0000-0000000000a1",
                "message": { "folder": "INBOX", "uid_validity": 1, "uid": 8 },
                "subject": "Late invoice",
            }],
        }}}),
    );
    let rows = rows(&conversation);
    let n = rows.len();
    assert!(
        matches!(&rows[n - 2], Row::Mail { mails, .. } if mails[0].subject.as_deref() == Some("Late invoice"))
    );
    assert!(
        matches!(&rows[n - 1], Row::Note { text, .. } if text == "Failed. Codex is signed out.")
    );
}

#[test]
fn a_failed_turn_marks_the_owner_message() {
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000009", "seq": 2, "turn_id": TURN,
            "request_id": REQUEST, "kind": "user", "text": "hi", "provider_id": null,
        }}}),
    );
    apply(
        &mut conversation,
        6,
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "failed", "attempt": 2, "retryable": true,
            "error": { "code": "provider_failed", "message": "Codex is signed out." },
            "effect_uncertain": false,
        }}}),
    );
    assert_eq!(
        rows(&conversation).last(),
        Some(&Row::Owner {
            id: "00000000-0000-0000-0000-000000000009".parse().unwrap(),
            text: "hi".into(),
            files: vec![],
            outcome: Some(Outcome {
                label: "Failed. Codex is signed out.".into(),
                failed: true,
                retry: Some(Retry {
                    turn: TURN.parse().unwrap(),
                    attempt: 2,
                }),
                switch_model: false,
            }),
        })
    );
}

#[test]
fn transcript_errors_never_show_a_remembered_owner_key() {
    let key = "k".repeat(43);
    crate::session::remember_key(
        &crate::server::Profile::parse("https://else.example.com", &key).unwrap(),
    );
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000009", "seq": 2, "turn_id": TURN,
            "request_id": REQUEST, "kind": "user", "text": "hi", "provider_id": null,
        }}}),
    );
    apply(
        &mut conversation,
        6,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000011", "seq": 3, "turn_id": TURN,
            "request_id": null, "kind": "status", "text": "", "provider_id": null,
            "bot_reply": {
                "sender_bot_id": "00000000-0000-0000-0000-00000000000d",
                "sender_name": "Scout", "prompt": "Find coworking spaces.",
                "status": "failed", "title": null,
                "reason": format!("401 for Bearer {key}"),
                "asks": [],
            },
        }}}),
    );
    apply(
        &mut conversation,
        7,
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "failed", "attempt": 2, "retryable": false,
            "error": { "code": "provider_failed", "message": format!("Bearer {key} refused.") },
            "effect_uncertain": false,
        }}}),
    );
    let rows = rows(&conversation);
    assert!(
        matches!(
            &rows[..],
            [Row::Bot { .. }, Row::Owner { outcome: Some(outcome), .. }, Row::Exchange(exchange)]
                if outcome.label == "Failed. Bearer <owner key> refused."
                    && matches!(
                        &exchange.kind,
                        ExchangeKind::Answered { reason: Some(reason), .. }
                            if reason == "401 for Bearer <owner key>"
                    )
        ),
        "{rows:?}"
    );
}

#[test]
fn messages_not_loaded_between_two_loaded_ones_show_as_a_gap() {
    let item = |n: i64, id: &str| {
        json!({ "id": id, "seq": n, "turn_id": TURN, "request_id": null,
                "kind": "assistant", "text": format!("m{n}"), "provider_id": "codex" })
    };
    let turn = json!({ "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
        "status": "completed", "error": null, "effect_uncertain": false });
    let snapshot: Snapshot = serde_json::from_value(json!({
        "selected_provider_id": null, "event_cursor": "srv:bot:30",
        "items": [item(1, "00000000-0000-0000-0000-0000000000a1"),
                  item(20, "00000000-0000-0000-0000-0000000000a2")],
        "turns": [turn],
        "activity": { "phase": "idle", "active_turn_id": null, "queued_count": 0 },
        "older_before_seq": null,
    }))
    .unwrap();
    let mut conversation = Conversation::from_snapshot(snapshot).unwrap();
    let window: else_wire::conversation::Window = serde_json::from_value(json!({
        "items": [item(15, "00000000-0000-0000-0000-0000000000a3")],
        "turns": [], "older_gap": 3, "newer_gap": 4,
    }))
    .unwrap();
    assert!(conversation.merge_window(window, Some(1), Some(20)));
    let keys: Vec<String> = rows(&conversation).iter().map(Row::key).collect();
    assert_eq!(
        keys,
        [
            "00000000-0000-0000-0000-0000000000a1",
            "gap-15",
            "00000000-0000-0000-0000-0000000000a3",
            "gap-20",
            "00000000-0000-0000-0000-0000000000a2",
        ]
    );
    assert!(rows(&conversation).contains(&Row::Gap {
        above: 20,
        size: GapSize::Counted(4)
    }));
}

#[test]
fn a_bot_message_shows_its_files_apart_from_its_text() {
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000009", "seq": 2, "turn_id": TURN,
            "request_id": REQUEST, "kind": "assistant",
            "text": "Sales by month:\n[File: sales.html]", "provider_id": "codex",
            "parts": [
                { "type": "text", "text": "Sales by month:\n" },
                { "type": "file", "file": {
                    "id": "00000000-0000-0000-0000-00000000000f", "name": "sales.html",
                    "media_type": "application/vnd.else.visual+html", "size": 1200,
                }},
            ],
        }}}),
    );
    let rows = rows(&conversation);
    let Some(Row::Bot { text, files, .. }) = rows.last() else {
        panic!("expected the bot's message, got {rows:?}");
    };
    assert_eq!(text, "Sales by month:");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "sales.html");
}

#[test]
fn a_turn_whose_model_cannot_run_offers_another_model() {
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000009", "seq": 2, "turn_id": TURN,
            "request_id": REQUEST, "kind": "user", "text": "hi", "provider_id": null,
        }}}),
    );
    apply(
        &mut conversation,
        6,
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "failed", "attempt": 1, "retryable": true,
            "error": { "code": "provider_unavailable", "message": "Codex is signed out." },
            "effect_uncertain": false,
        }}}),
    );
    let Some(Row::Owner {
        outcome: Some(outcome),
        ..
    }) = rows(&conversation).pop()
    else {
        panic!("expected the owner's message with its outcome");
    };
    assert!(outcome.switch_model);
}

#[test]
fn a_task_reply_that_needs_nothing_folds_to_its_line_for_the_owner() {
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000011", "seq": 2, "turn_id": TURN,
            "request_id": null, "kind": "status", "text": "Booked the room.",
            "provider_id": null,
            "bot_reply": {
                "sender_bot_id": "00000000-0000-0000-0000-00000000000d",
                "sender_name": "Scout", "prompt": "Book a room.",
                "status": "completed", "owner_need": "fyi",
                "owner_line": "Room 4 is yours on Friday.",
            },
        }}}),
    );
    let Some(Row::Exchange(exchange)) = rows(&conversation).pop() else {
        panic!("an exchange row")
    };
    assert_eq!(exchange.activity, Activity::Fyi);
    assert_eq!(exchange.activity.label(), "FYI");
    assert_eq!(
        exchange.owner_line.as_deref(),
        Some("Room 4 is yours on Friday.")
    );
    assert!(
        !exchange.activity.opens(false),
        "another bot's reply waits on one line"
    );
    assert!(
        exchange.activity.opens(true),
        "this bot's own reply shows open"
    );
}

#[test]
fn a_received_task_shows_its_turn_at_work() {
    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000012", "seq": 2, "turn_id": TURN,
            "request_id": null, "kind": "status", "text": "",
            "provider_id": null,
            "bot_task": {
                "sender_bot_id": "00000000-0000-0000-0000-00000000000d",
                "sender_name": "Scout", "prompt": "Summarise the thread.",
            },
        }}}),
    );
    let Some(Row::Exchange(exchange)) = rows(&conversation).pop() else {
        panic!("an exchange row")
    };
    assert!(matches!(
        &exchange.kind,
        ExchangeKind::Received { reason: None, .. }
    ));
    assert!(!exchange.activity.settled());
    assert_eq!(exchange.activity.label(), "Working");
}

#[test]
fn the_composer_offers_stop_only_while_a_turn_is_at_work() {
    let mut conversation = conversation();
    assert_eq!(stop_button(&conversation), StopButton::Ready);
    // Parked on the owner: the owner steers it by sending.
    apply(
        &mut conversation,
        5,
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
            "status": "waiting", "error": null, "effect_uncertain": false,
        }}}),
    );
    assert_eq!(stop_button(&conversation), StopButton::Hidden);
    assert_eq!(
        active_request(&conversation),
        Some(REQUEST.parse().unwrap())
    );
}

#[test]
fn a_cancelling_turn_shows_stopping_and_an_idle_bot_no_stop() {
    let snapshot = |phase: &str, status: &str| -> Conversation {
        let snapshot: Snapshot = serde_json::from_value(json!({
            "selected_provider_id": null,
            "event_cursor": "srv:bot:4",
            "items": [],
            "turns": [{
                "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "codex",
                "status": status, "error": null, "effect_uncertain": false,
            }],
            "activity": { "phase": phase, "active_turn_id": TURN, "queued_count": 0 },
            "older_before_seq": null,
        }))
        .unwrap();
        Conversation::from_snapshot(snapshot).unwrap()
    };
    assert_eq!(
        stop_button(&snapshot("cancelling", "cancelling")),
        StopButton::Stopping
    );
    assert_eq!(
        stop_button(&snapshot("idle", "completed")),
        StopButton::Hidden
    );
}

#[test]
fn a_stop_sent_here_says_stopping_while_its_turn_is_at_work() {
    let [sent, other] = [Uuid::from_u128(1), Uuid::from_u128(2)];
    assert_eq!(
        stop_with_sent(StopButton::Ready, Some(sent), Some(sent)),
        StopButton::Stopping
    );
    // The turn ended, or another took its place: the stop is spent.
    assert_eq!(
        stop_with_sent(StopButton::Hidden, Some(sent), None),
        StopButton::Hidden
    );
    assert_eq!(
        stop_with_sent(StopButton::Ready, Some(sent), Some(other)),
        StopButton::Ready
    );
    assert_eq!(
        stop_with_sent(StopButton::Ready, None, Some(sent)),
        StopButton::Ready
    );
}

#[test]
fn a_renamed_routine_and_a_created_bot_are_event_lines_not_notes() {
    let mut conversation = conversation();
    let status = |n: u8, extra: serde_json::Value| {
        let mut item = json!({
            "id": format!("00000000-0000-0000-0000-0000000000e{n}"), "seq": 1 + i64::from(n),
            "turn_id": TURN, "request_id": null, "kind": "status",
            "text": "Plain words", "provider_id": null,
        });
        item.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({ "event": "item.upsert", "data": { "item": item } })
    };
    let routine = "00000000-0000-0000-0000-0000000000f1";
    let scout = "00000000-0000-0000-0000-0000000000f2";
    apply(
        &mut conversation,
        5,
        status(
            1,
            json!({ "routine_update": { "routine_id": routine, "name": "Inbox check" } }),
        ),
    );
    apply(
        &mut conversation,
        6,
        status(
            2,
            json!({ "bot_created": {
                "bot_id": scout, "name": "Scout", "creator_bot_id": routine,
                "creator_name": "Ada", "purpose": "Watches the inbox.",
            }}),
        ),
    );
    let rows = rows(&conversation);
    assert_eq!(
        rows[1..],
        [
            Row::Event(Event {
                id: "00000000-0000-0000-0000-0000000000e1".parse().unwrap(),
                change: Change::RoutineUpdated {
                    name: "Inbox check".into()
                },
            }),
            Row::Event(Event {
                id: "00000000-0000-0000-0000-0000000000e2".parse().unwrap(),
                change: Change::BotCreated(else_wire::items::BotCreated {
                    bot_id: scout.parse().unwrap(),
                    name: "Scout".into(),
                    creator_bot_id: routine.parse().unwrap(),
                    creator_name: "Ada".into(),
                    purpose: "Watches the inbox.".into(),
                }),
            }),
        ]
    );
}
