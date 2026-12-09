//! What TSX reads of an open chat: its transcript, cards and composer, as
//! one `ChatState` computed from the room.

use std::rc::Rc;

use else_client::request::Request;
use else_wire::items::ReactionKind;
use nsh_core::prelude::*;

use super::composer::Upload;
use super::reading::Reading;
use super::window::GapLoad;
use super::{AskItem, Room};
use crate::conversation::{self, Outcome, Row};
use crate::files;
use crate::session::{self, Chat};
use else_client::model::{Conversation, GapSize};

/// A piece of an owner's message: a bot's name it mentions shows bold.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct TextPiece {
    /// The text.
    pub text: String,
    /// It names a bot.
    pub mention: bool,
}

/// A file in a message, or picked for the next one.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct FileItem {
    /// Its id on the server.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its media type (`image/png`).
    pub media_type: String,
    /// It is a photo, shown as a thumbnail.
    pub image: bool,
    /// Under its name: its size ("6.2 kB"), "Uploading…" or why it failed.
    pub detail: String,
    /// A picked file that failed to upload; a tap tries again.
    pub failed: bool,
    /// It opens in its default app (`ChatFiles.open`): a document,
    /// picture or media file, no program.
    pub opens: bool,
}

/// What became of the reply to an owner's message, when it did not complete.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct OutcomeItem {
    /// The status line ("Failed: …", "Stopped").
    pub label: String,
    /// It reports a failure.
    pub failed: bool,
    /// It can run again: the turn to retry.
    pub retry_turn: Option<String>,
    /// The attempt that failed, for `retry`.
    pub retry_attempt: Option<f64>,
    /// A retry is under way.
    pub retrying: bool,
    /// Why the last retry failed.
    pub retry_error: Option<String>,
    /// It failed because the bot's model cannot run now: offer another.
    pub switch_model: bool,
}

/// Work handed between bots.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ExchangeItem {
    /// "Task from Scout" or "Answer from Scout".
    pub heading: String,
    /// The other bot, whose chat the heading opens.
    pub peer: String,
    /// The other bot's name.
    pub peer_name: String,
    /// The task's short name, when it has one.
    pub title: Option<String>,
    /// The task.
    pub prompt: String,
    /// An answer's status ("Done", "Failed: …"), none for a received task.
    pub status: Option<String>,
    /// The status reports a failure.
    pub failed: bool,
    /// The answer, as Markdown; empty for a received task.
    pub answer: String,
    /// The answer cut at a word when it is long, shown until "Show more".
    pub answer_folded: Option<String>,
}

/// One email that woke the bot.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct MailItem {
    /// What `Mail.read` takes for it.
    pub id: String,
    /// "From …".
    pub from: String,
    /// Its subject, or "(no subject)".
    pub subject: String,
    /// Its reader's title: its subject, or "Email".
    pub title: String,
    /// Where it is now ("Archived", "Moved to Receipts").
    pub place: Option<String>,
    /// It was deleted, so it cannot open.
    pub gone: bool,
}

/// One line of the transcript.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ChatLine {
    /// Unique in the chat.
    pub key: String,
    /// `"owner"`, `"bot"`, `"note"`, `"exchange"`, `"mail"`, `"ask"`,
    /// `"typing"`, `"gap"` (messages not loaded: `Chats.loadGap` with its
    /// `id`), `"quiet"` (no-news routine runs: `Chats.toggleQuiet` with its
    /// `key`), `"divider"` ("New messages", above the replies unread
    /// when the chat opened) or `"end"` (a hairline after the latest
    /// reply: the page reports whether it is in view, `Chats.seeing`).
    pub kind: String,
    /// The message's id (owner and bot lines).
    pub id: String,
    /// Its text as written: what Copy and Reply take.
    pub text: String,
    /// A bot's reply as Markdown, bots it mentions in bold.
    pub markdown: String,
    /// An owner's words, bots it mentions apart.
    pub pieces: Vec<TextPiece>,
    /// The message an owner's reply quotes.
    pub quoted: Option<String>,
    /// The reply is still streaming in.
    pub streaming: bool,
    /// The owner's reaction to a bot's message ("👍").
    pub reaction: Option<String>,
    /// What screen readers say of the reaction.
    pub reaction_label: Option<String>,
    /// The message's files.
    pub files: Vec<FileItem>,
    /// What became of an owner message's reply.
    pub outcome: Option<OutcomeItem>,
    /// An exchange line's card.
    pub exchange: Option<ExchangeItem>,
    /// A mail line's emails.
    pub mails: Vec<MailItem>,
    /// An ask line's card.
    pub ask: Option<AskItem>,
    /// A quiet line's routine ("Inbox check").
    pub detail: String,
    /// A quiet line's end ("No news · 1 Dec, 09:00").
    pub meta: String,
    /// A quiet line's messages show below it.
    pub open: bool,
}

/// The composer's state.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ComposerItem {
    /// A send is under way.
    pub sending: bool,
    /// Why the last send failed, or that it may have been sent.
    pub problem: Option<String>,
    /// A problem with the files picked.
    pub attach_notice: Option<String>,
    /// The files picked for the next message.
    pub files: Vec<FileItem>,
    /// Every picked file has uploaded.
    pub uploaded: bool,
    /// The message the next one replies to: "Replying to yourself" or
    /// "Replying to the bot", then its text on one line.
    pub quote_title: Option<String>,
    /// The quoted message on one line.
    pub quote_preview: Option<String>,
}

/// An open chat, as its page shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ChatState {
    /// `"loading"`, `"failed"` or `"ready"`.
    pub status: String,
    /// Why it failed to load.
    pub problem: Option<String>,
    /// The transcript, oldest first, then the asks and the typing line.
    pub lines: Vec<ChatLine>,
    /// A turn is at work or waits: Stop Work stops it.
    pub busy: bool,
    /// The composer's Stop button: `"hidden"`, `"ready"` or `"stopping"`
    /// (only while a turn is at work, not while it waits).
    pub stop: String,
    /// Why loading earlier messages failed.
    pub notice: Option<String>,
    /// The composer.
    pub composer: ComposerItem,
}

/// Characters of an exchange's answer shown before it folds.
const FOLDED: usize = 600;

/// The first `FOLDED` characters of `text`, cut at a word.
fn folded(text: &str) -> Option<String> {
    if text.chars().count() <= FOLDED {
        return None;
    }
    let cut: String = text.chars().take(FOLDED).collect();
    let cut = cut
        .rsplit_once(char::is_whitespace)
        .map_or(cut.as_str(), |(head, _)| head);
    Some(format!("{}…", cut.trim_end()))
}

fn exchange_item(exchange: &conversation::Exchange) -> ExchangeItem {
    use conversation::ExchangeKind;
    use else_wire::items::BotReplyStatus;
    let heading = match exchange.kind {
        ExchangeKind::Received => format!("Task from {}", exchange.peer_name),
        ExchangeKind::Answered { .. } => format!("Answer from {}", exchange.peer_name),
    };
    let (status, failed, answer) = match &exchange.kind {
        ExchangeKind::Answered {
            status,
            answer,
            reason,
        } => {
            let (line, failed) = match status {
                BotReplyStatus::Completed => ("Done".to_owned(), false),
                BotReplyStatus::Cancelled => ("Stopped".to_owned(), false),
                BotReplyStatus::Failed => (
                    reason
                        .as_deref()
                        .map_or_else(|| "Failed".to_owned(), |r| format!("Failed: {r}")),
                    true,
                ),
                BotReplyStatus::Other(other) => (other.clone(), false),
            };
            (Some(line), failed, answer.clone())
        }
        ExchangeKind::Received => (None, false, String::new()),
    };
    ExchangeItem {
        heading,
        peer: exchange.peer.to_string(),
        peer_name: exchange.peer_name.clone(),
        title: exchange.title.clone(),
        prompt: exchange.prompt.clone(),
        status,
        failed,
        answer_folded: folded(&answer),
        answer,
    }
}

fn mail_items(mails: &[else_wire::email::TurnMail]) -> Vec<MailItem> {
    use crate::screens::mail;
    mails
        .iter()
        .map(|item| MailItem {
            id: mail::key(item),
            from: format!(
                "From {}",
                item.sender.clone().unwrap_or_else(|| "Someone".to_owned())
            ),
            subject: item
                .subject
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "(no subject)".to_owned()),
            title: mail::title(item),
            place: mail::place(&item.location),
            gone: matches!(item.location, else_wire::email::MailLocation::Deleted(_)),
        })
        .collect()
}

/// A time in the transcript: the day and time, the year too when it is
/// not this year's.
fn stamp(at: chrono::DateTime<chrono::Utc>) -> String {
    stamp_in(at, chrono::Local::now())
}

fn stamp_in<Tz: chrono::TimeZone>(
    at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<Tz>,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    use chrono::Datelike as _;
    let at = at.with_timezone(&now.timezone());
    if at.year() == now.year() {
        at.format("%-d %b, %H:%M").to_string()
    } else {
        at.format("%-d %b %Y, %H:%M").to_string()
    }
}

/// The line of no-news routine `runs`, oldest first.
fn quiet_line(out: &mut ChatLine, runs: &[uuid::Uuid], conversation: &Conversation) {
    let Some(run) = runs
        .last()
        .and_then(|turn| conversation.turn(*turn)?.routine.as_ref())
    else {
        return;
    };
    out.text = run.label().to_owned();
    out.detail = run.name.clone();
    out.meta = match runs.len() {
        1 => format!("No news · {}", stamp(run.due_at)),
        count => format!("No news × {count} · last {}", stamp(run.due_at)),
    };
}

fn line(
    row: &Row,
    registry: &else_client::mention::Registry,
    room: &Room,
    conversation: &Conversation,
) -> ChatLine {
    let mut out = ChatLine {
        key: row.key(),
        ..ChatLine::default()
    };
    match row {
        Row::Owner {
            id,
            text,
            files,
            outcome,
        } => {
            out.kind = "owner".into();
            out.id = id.to_string();
            out.text = text.clone();
            let parsed = else_client::reply::Replying::parse(text);
            out.quoted = parsed.as_ref().map(|r| r.original());
            let body = parsed.map_or_else(|| text.clone(), |r| r.body.to_owned());
            out.pieces = crate::mentions::plain(&body, registry)
                .into_iter()
                .map(|(text, mention)| TextPiece { text, mention })
                .collect();
            out.files = files.iter().map(files::item).collect();
            out.outcome = outcome.as_ref().map(|outcome| outcome_item(outcome, room));
        }
        Row::Bot {
            id,
            text,
            files,
            streaming,
            reaction,
        } => {
            out.kind = "bot".into();
            out.id = id.to_string();
            out.text = text.clone();
            out.files = files.iter().map(files::item).collect();
            out.markdown = crate::mentions::markdown(text, registry);
            out.streaming = *streaming;
            out.reaction = reaction.map(|kind| else_client::reply::mark(kind).to_owned());
            out.reaction_label = reaction.map(|kind| {
                match kind {
                    ReactionKind::ThumbsUp => "You reacted thumbs up",
                    ReactionKind::ThumbsDown => "You reacted thumbs down",
                }
                .to_owned()
            });
        }
        Row::Note { id, text } => {
            out.kind = "note".into();
            out.id = id.to_string();
            out.text = text.clone();
        }
        Row::Exchange(exchange) => {
            out.kind = "exchange".into();
            out.exchange = Some(exchange_item(exchange));
        }
        Row::Mail { mails, .. } => {
            out.kind = "mail".into();
            out.mails = mail_items(mails);
        }
        Row::Gap { above, size } => {
            out.kind = "gap".into();
            out.id = above.to_string();
            let loading = room.gap.with(|gap| *gap == GapLoad::Loading(*above));
            out.text = match (loading, size) {
                (true, _) => "Loading…".to_owned(),
                (false, GapSize::Counted(1)) => "… 1 earlier message …".to_owned(),
                (false, GapSize::Counted(count)) => format!("… {count} earlier messages …"),
                (false, GapSize::Uncounted) => "… earlier messages …".to_owned(),
            };
        }
        Row::Quiet { runs, open } => {
            out.kind = "quiet".into();
            out.open = *open;
            quiet_line(&mut out, runs, conversation);
        }
    }
    out
}

fn outcome_item(outcome: &Outcome, room: &Room) -> OutcomeItem {
    let retry = outcome.retry;
    let request = retry.map(|r| room.retry_request(r.turn, r.attempt).get());
    OutcomeItem {
        label: outcome.label.clone(),
        failed: outcome.failed,
        retry_turn: retry.map(|r| r.turn.to_string()),
        retry_attempt: retry.map(|r| r.attempt as f64),
        retrying: request.as_ref().is_some_and(Request::busy),
        retry_error: request.and_then(|r| r.error().map(|e| session::redact_keys(e.to_owned()))),
        switch_model: outcome.switch_model,
    }
}

/// The bots a message can mention, as the list has them now.
fn registry() -> else_client::mention::Registry {
    session::bots().with(|b| else_client::mention::Registry::new(&b.list))
}

impl Room {
    /// The chat's state, live, under `page`, the owner of the page that
    /// reads it.
    pub fn state(self: &Rc<Self>, page: Owner) -> Memo<ChatState> {
        let room = Rc::clone(self);
        page.run(move || {
            computed(move || {
                let registry = registry();
                room.chat.with(|chat| {
                    let (status, problem) = match chat {
                        Chat::Loading => ("loading", None),
                        Chat::Failed(message) => ("failed", Some(message.clone())),
                        Chat::Ready(_) | Chat::Recovering(_) => ("ready", None),
                    };
                    let mut lines = Vec::new();
                    let mut busy = false;
                    let mut stop = conversation::StopButton::Hidden;
                    if let Some(conversation) = chat.conversation() {
                        let rows = conversation::fold::quiet(
                            conversation::rows(conversation),
                            conversation,
                            &room.unfolded.get(),
                        );
                        lines.extend(
                            rows.iter()
                                .map(|row| line(row, &registry, &room, conversation)),
                        );
                        mark_reading(&mut lines, &rows, conversation, room.reading.get());
                        let asks = conversation::asks(conversation);
                        let waiting = !asks.is_empty();
                        lines.extend(asks.iter().map(|ask| ChatLine {
                            key: ask.key().to_string(),
                            kind: "ask".into(),
                            ask: Some(room.card_item(ask)),
                            ..ChatLine::default()
                        }));
                        if conversation::thinking(conversation) && !waiting {
                            lines.push(ChatLine {
                                key: "typing".into(),
                                kind: "typing".into(),
                                ..ChatLine::default()
                            });
                        }
                        busy = conversation::active_request(conversation).is_some();
                        stop = conversation::stop_button(conversation);
                    }
                    let notice = room.gap.with(|gap| match gap {
                        GapLoad::Failed(why) => Some(why.clone()),
                        GapLoad::Idle | GapLoad::Loading(_) => None,
                    });
                    ChatState {
                        status: status.to_owned(),
                        problem,
                        lines,
                        busy,
                        stop: stop.as_str().to_owned(),
                        notice,
                        composer: composer_item(&room),
                    }
                })
            })
        })
    }
}

/// Adds the "New messages" divider and the latest reply's end marker of a
/// chat read by sight to its transcript lines (one per row of `rows`).
fn mark_reading(
    lines: &mut Vec<ChatLine>,
    rows: &[Row],
    conversation: &Conversation,
    reading: Reading,
) {
    if reading == Reading::WhileOpen {
        return;
    }
    let latest = super::reading::latest_position(conversation).map(|(id, _)| id);
    if let Some(at) = latest.and_then(|id| {
        rows.iter()
            .position(|row| matches!(row, Row::Bot { id: row, .. } if *row == id))
    }) {
        lines.insert(
            at + 1,
            ChatLine {
                key: "end".into(),
                kind: "end".into(),
                ..ChatLine::default()
            },
        );
    }
    let Some(since) = reading.divider() else {
        return;
    };
    let first_unread = rows.iter().position(|row| match row {
        Row::Bot { id, .. } => conversation
            .item(*id)
            .is_some_and(|item| item.seq > since.item_seq),
        _ => false,
    });
    if let Some(at) = first_unread {
        lines.insert(
            at,
            ChatLine {
                key: "divider".into(),
                kind: "divider".into(),
                text: "New messages".into(),
                ..ChatLine::default()
            },
        );
    }
}

fn composer_item(room: &Room) -> ComposerItem {
    let problem = room.outbox.with(|o| {
        session::problem(
            o,
            "It may have been sent. Sending it again unchanged cannot post it twice.",
        )
    });
    let quote = room.quote.get();
    room.pending.with(|pending| ComposerItem {
        sending: room.outbox.with(Request::busy),
        problem,
        attach_notice: room.attach_notice.get(),
        files: pending
            .iter()
            .map(|item| FileItem {
                detail: match &item.upload {
                    Upload::Uploading => "Uploading…".to_owned(),
                    Upload::Done => files::size_label(item.file.size),
                    Upload::Failed { message, .. } => message.clone(),
                },
                failed: matches!(item.upload, Upload::Failed { .. }),
                ..files::item(&item.file)
            })
            .collect(),
        uploaded: pending.iter().all(|item| item.upload == Upload::Done),
        quote_title: quote.as_ref().map(|q| q.author.replying().to_owned()),
        quote_preview: quote.map(|q| q.text.split_whitespace().collect::<Vec<_>>().join(" ")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::bots::ReplyPosition;
    use else_wire::conversation::Snapshot;
    use serde_json::json;

    const TURN: &str = "00000000-0000-0000-0000-000000000001";

    /// The owner's "hi" (1), the bot's "Old" (2), the owner's "more" (3)
    /// and the bot's "New" (4).
    fn conversation() -> else_client::model::Conversation {
        let item = |n: u8, kind: &str, text: &str| {
            json!({
                "id": format!("00000000-0000-0000-0000-0000000000a{n}"), "seq": n,
                "turn_id": TURN, "request_id": null, "kind": kind, "text": text,
                "provider_id": "codex",
            })
        };
        let snapshot: Snapshot = serde_json::from_value(json!({
            "selected_provider_id": null,
            "event_cursor": "srv:bot:4",
            "items": [
                item(1, "user", "hi"), item(2, "assistant", "Old"),
                item(3, "user", "more"), item(4, "assistant", "New"),
            ],
            "turns": [{
                "id": TURN, "request_id": "00000000-0000-0000-0000-000000000003",
                "turn_no": 1, "provider_id": "codex", "status": "completed",
                "error": null, "effect_uncertain": false,
            }],
            "activity": { "phase": "idle", "active_turn_id": null, "queued_count": 0 },
            "older_before_seq": null,
        }))
        .unwrap();
        else_client::model::Conversation::from_snapshot(snapshot).unwrap()
    }

    fn marked(reading: Reading) -> Vec<String> {
        let conversation = conversation();
        let rows = conversation::rows(&conversation);
        let mut lines: Vec<ChatLine> = rows
            .iter()
            .map(|row| ChatLine {
                key: row.key(),
                ..ChatLine::default()
            })
            .collect();
        mark_reading(&mut lines, &rows, &conversation, reading);
        lines.into_iter().map(|line| line.key).collect()
    }

    #[test]
    fn a_chat_read_by_sight_marks_the_unread_replies_and_the_latest_ones_end() {
        let since = ReplyPosition {
            item_seq: 2,
            text_bytes: 3,
        };
        assert_eq!(
            marked(Reading::WhenSeen {
                end_shown: false,
                divider: Some(since),
            }),
            [
                "00000000-0000-0000-0000-0000000000a1",
                "00000000-0000-0000-0000-0000000000a2",
                "00000000-0000-0000-0000-0000000000a3",
                "divider",
                "00000000-0000-0000-0000-0000000000a4",
                "end",
            ]
        );
    }

    #[test]
    fn a_stamp_names_the_year_only_when_it_is_another() {
        use chrono::TimeZone as _;
        let at = chrono::Utc.with_ymd_and_hms(2026, 12, 1, 9, 5, 0).unwrap();
        let now = chrono::Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap();
        assert_eq!(stamp_in(at, now), "1 Dec, 09:05");
        let next_year = chrono::Utc.with_ymd_and_hms(2027, 1, 2, 12, 0, 0).unwrap();
        assert_eq!(stamp_in(at, next_year), "1 Dec 2026, 09:05");
    }

    #[test]
    fn a_chat_read_while_open_has_no_marks() {
        assert_eq!(marked(Reading::WhileOpen).len(), 4);
    }

    #[test]
    fn a_long_answer_folds_at_a_word() {
        assert_eq!(folded("short"), None);
        let long = "word ".repeat(200);
        let short = folded(&long).unwrap();
        assert!(short.ends_with("word…"), "{short}");
        assert!(short.chars().count() <= FOLDED + 1);
    }
}
