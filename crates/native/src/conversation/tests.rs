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
fn a_slow_tool_step_shows_on_the_phone_even_after_an_intermediate_reply_and_clears() {
    use chrono::{DateTime, Utc};

    let mut conversation = conversation();
    apply(
        &mut conversation,
        5,
        json!({ "event": "item.upsert", "data": { "item": {
            "id": "00000000-0000-0000-0000-000000000009", "seq": 0, "turn_id": TURN,
            "request_id": REQUEST, "kind": "user", "text": "Run the checks", "provider_id": null,
        }}}),
    );
    let turn_id: Uuid = TURN.parse().unwrap();
    let started_at: DateTime<Utc> = "2026-12-29T10:00:00Z".parse().unwrap();
    let now: DateTime<Utc> = "2026-12-29T10:04:10Z".parse().unwrap();

    assert!(!thinking(&conversation));
    assert!(conversation.apply_step(Some(else_wire::turns::TurnStep {
        turn_id,
        step: ActiveStep {
            kind: else_wire::turns::StepKind::Command,
            started_at,
            quiet_since: None,
        },
    })));
    let step = active_step(&conversation).expect("active step shown");
    assert_eq!(
        else_client::turn_status::step_label(step, now),
        "Running a command · 4m 10s"
    );
    let shown = rows(&conversation);
    assert!(matches!(
        &shown[0],
        Row::Owner { outcome: Some(outcome), .. } if outcome.label == "Working"
    ));

    assert!(conversation.apply_step(None));
    assert_eq!(active_step(&conversation), None);
}

#[test]
fn a_joined_undelivered_message_shows_step_wait_instead_of_queued() {
    let second_turn = "00000000-0000-0000-0000-000000000002";
    let second_req = "00000000-0000-0000-0000-000000000004";
    let standalone_turn = "00000000-0000-0000-0000-000000000005";
    let standalone_req = "00000000-0000-0000-0000-000000000006";
    let snapshot: Snapshot = serde_json::from_value(json!({
        "selected_provider_id": null,
        "event_cursor": "srv:bot:4",
        "items": [
            {
                "id": "00000000-0000-0000-0000-000000000010", "seq": 1, "turn_id": TURN,
                "request_id": REQUEST, "kind": "user", "text": "check PR 919", "provider_id": null,
            },
            {
                "id": "00000000-0000-0000-0000-000000000011", "seq": 2, "turn_id": second_turn,
                "request_id": second_req, "kind": "user", "text": "also check logs", "provider_id": null,
            },
            {
                "id": "00000000-0000-0000-0000-000000000012", "seq": 3, "turn_id": standalone_turn,
                "request_id": standalone_req, "kind": "user", "text": "queued separately", "provider_id": null,
            },
        ],
        "turns": [
            {
                "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "claude",
                "steers_mid_turn": true,
                "status": "running", "error": null, "effect_uncertain": false,
                "started_at": "2026-12-29T10:00:00Z",
                "step_started_at": "2026-12-29T10:04:00Z",
            },
            {
                "id": second_turn, "request_id": second_req, "turn_no": 2, "provider_id": "claude",
                "steers_mid_turn": true,
                "status": "queued", "error": null, "effect_uncertain": false,
                "steered_into": TURN, "steer_status": "sending",
            },
            {
                "id": standalone_turn, "request_id": standalone_req, "turn_no": 3, "provider_id": "codex",
                "steers_mid_turn": true,
                "status": "queued", "error": null, "effect_uncertain": false,
            },
        ],
        "activity": { "phase": "working", "active_turn_id": TURN, "queued_count": 1 },
        "older_before_seq": null,
    }))
    .unwrap();
    let mut conversation = Conversation::from_snapshot(snapshot).unwrap();
    let now: DateTime<Utc> = "2026-12-29T10:05:12Z".parse().unwrap();
    assert!(needs_step_clock(&conversation));
    let list = rows_at(&conversation, now);
    assert!(
        matches!(
            &list[1],
            Row::Owner { outcome: Some(outcome), .. }
                if outcome.label == "Will read after current step · 1m 12s" && !outcome.failed
        ),
        "{list:?}"
    );
    assert!(
        matches!(
            &list[2],
            Row::Owner { outcome: Some(outcome), .. }
                if outcome.label == "Queued" && !outcome.failed
        ),
        "{list:?}"
    );

    assert!(conversation.apply_step(Some(else_wire::turns::TurnStep {
        turn_id: TURN.parse().unwrap(),
        step: ActiveStep {
            kind: else_wire::turns::StepKind::Command,
            started_at: "2026-12-29T10:01:02Z".parse().unwrap(),
            quiet_since: None,
        },
    })));
    let list = rows_at(&conversation, now);
    assert!(
        matches!(
            &list[1],
            Row::Owner { outcome: Some(outcome), .. }
                if outcome.label == "Will read after current step · 4m 10s" && !outcome.failed
        ),
        "agrees with the active step timer: {list:?}"
    );

    apply(
        &mut conversation,
        5,
        json!({ "event": "turn.updated", "data": { "turn": {
            "id": second_turn, "request_id": second_req, "turn_no": 2, "provider_id": "claude",
            "steers_mid_turn": true,
            "status": "queued", "error": null, "effect_uncertain": false,
            "steered_into": TURN, "steer_status": "delivered",
        }}}),
    );
    assert!(!needs_step_clock(&conversation));
    let list = rows_at(&conversation, now);
    assert!(
        matches!(&list[1], Row::Owner { outcome: None, .. }),
        "disappears once delivered: {list:?}"
    );
}

#[test]
fn a_joined_message_on_non_steering_or_parked_reply_omits_step_timer_on_the_phone() {
    let second_turn = "00000000-0000-0000-0000-000000000002";
    let second_req = "00000000-0000-0000-0000-000000000004";
    let now: DateTime<Utc> = "2026-12-29T10:05:12Z".parse().unwrap();

    let non_steering: Snapshot = serde_json::from_value(json!({
        "selected_provider_id": null,
        "event_cursor": "srv:bot:4",
        "items": [
            {
                "id": "00000000-0000-0000-0000-000000000010", "seq": 1, "turn_id": TURN,
                "request_id": REQUEST, "kind": "user", "text": "check PR 919", "provider_id": null,
            },
            {
                "id": "00000000-0000-0000-0000-000000000011", "seq": 2, "turn_id": second_turn,
                "request_id": second_req, "kind": "user", "text": "also check logs", "provider_id": null,
            },
        ],
        "turns": [
            {
                "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "grok",
                "steers_mid_turn": false,
                "status": "running", "error": null, "effect_uncertain": false,
                "started_at": "2026-12-29T10:00:00Z",
                "step_started_at": "2026-12-29T10:04:00Z",
            },
            {
                "id": second_turn, "request_id": second_req, "turn_no": 2, "provider_id": "grok",
                "steers_mid_turn": false,
                "status": "queued", "error": null, "effect_uncertain": false,
                "steered_into": TURN, "steer_status": "pending",
            },
        ],
        "activity": { "phase": "working", "active_turn_id": TURN, "queued_count": 0 },
        "older_before_seq": null,
    }))
    .unwrap();
    let mut conversation = Conversation::from_snapshot(non_steering).unwrap();
    conversation.apply_step(Some(else_wire::turns::TurnStep {
        turn_id: TURN.parse().unwrap(),
        step: ActiveStep {
            kind: else_wire::turns::StepKind::Command,
            started_at: "2026-12-29T10:01:02Z".parse().unwrap(),
            quiet_since: None,
        },
    }));
    assert!(!needs_step_clock(&conversation));
    let list = rows_at(&conversation, now);
    assert!(
        matches!(
            &list[1],
            Row::Owner { outcome: Some(outcome), .. }
                if outcome.label == "Will read when this reply finishes" && !outcome.failed
        ),
        "{list:?}"
    );

    let parked: Snapshot = serde_json::from_value(json!({
        "selected_provider_id": null,
        "event_cursor": "srv:bot:4",
        "items": [
            {
                "id": "00000000-0000-0000-0000-000000000010", "seq": 1, "turn_id": TURN,
                "request_id": REQUEST, "kind": "user", "text": "check PR 919", "provider_id": null,
            },
            {
                "id": "00000000-0000-0000-0000-000000000011", "seq": 2, "turn_id": second_turn,
                "request_id": second_req, "kind": "user", "text": "also check logs", "provider_id": null,
            },
        ],
        "turns": [
            {
                "id": TURN, "request_id": REQUEST, "turn_no": 1, "provider_id": "claude",
                "steers_mid_turn": true,
                "status": "waiting", "error": null, "effect_uncertain": false,
                "started_at": "2026-12-29T10:00:00Z",
            },
            {
                "id": second_turn, "request_id": second_req, "turn_no": 2, "provider_id": "claude",
                "steers_mid_turn": true,
                "status": "queued", "error": null, "effect_uncertain": false,
                "steered_into": TURN, "steer_status": "pending",
            },
        ],
        "activity": { "phase": "working", "active_turn_id": TURN, "queued_count": 0 },
        "older_before_seq": null,
    }))
    .unwrap();
    let conversation = Conversation::from_snapshot(parked).unwrap();
    assert!(!needs_step_clock(&conversation));
    let list = rows_at(&conversation, now);
    assert!(
        matches!(
            &list[1],
            Row::Owner { outcome: Some(outcome), .. }
                if outcome.label == "Will read when this reply continues" && !outcome.failed
        ),
        "{list:?}"
    );
}
