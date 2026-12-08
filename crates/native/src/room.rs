//! An open chat for TSX screens: the conversation the session loads and
//! follows, the composer's message, its files and the reply it quotes,
//! reactions and retries. Everything stays in Rust under the room's own
//! owner; TSX reads it as one `ChatState` and calls the room's actions.
//!
//! A room is opened per bot and counted: two pages of one bot share it, and
//! it closes with the last. Switching servers closes every room.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use else_client::api::ReadCommand;
use else_client::request::Request;
use else_wire::bots::Bot;
use else_wire::items::{Attachment, MAX_FILE_BYTES, MAX_FILES, Reaction, ReactionKind};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::{ClientError, Message};
use crate::conversation::{self, Outcome, Row};
use crate::session::{self, Chat};

mod cards;
mod cards_more;
pub use cards::{
    AskItem, ChoiceItem, DraftCard, NoticeCard, QuestionCard, SecretCard, answer_question,
    answer_secret, discard_draft, dismiss_notice, edit_draft, reply_notice, reset as reset_card,
    send_draft,
};
pub use cards_more::{
    ConnectionCard, PairingItem, ReuseItem, SkillCard, SkillFileItem, SkillFiles, SocialCard,
    connect_social, connection_press, decline_connection, decline_skill, decline_social,
    install_skill, new_pairing, set_skill_scope, skill_files, use_connection,
};

/// The message the next one replies to: who wrote it and its text.
#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    pub owner: bool,
    pub text: String,
}

impl Quote {
    /// How the reply names it, as the desktop does.
    pub fn subject(&self) -> &'static str {
        if self.owner {
            "my earlier message"
        } else {
            "your earlier message"
        }
    }
}

/// The composer's message and the request ID it is sent under. A send
/// whose outcome is unknown keeps both: sending the same text and files
/// again repeats it under that ID, so the server cannot post it twice; any
/// change makes a new message.
#[derive(Debug, Clone, PartialEq)]
struct Outgoing {
    request_id: Uuid,
    message: Message,
}

/// A file the composer holds for the next message: uploaded as soon as it
/// is picked, so Send only names it.
#[derive(Clone)]
struct Pending {
    file: Attachment,
    upload: Upload,
}

impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file && self.upload == other.upload
    }
}

#[derive(Clone)]
enum Upload {
    Uploading,
    Done,
    /// Not stored, or not known to be: its bytes stay so a retry sends it
    /// under the same ID, which the server takes once.
    Failed {
        message: String,
        data: Arc<Vec<u8>>,
    },
}

impl PartialEq for Upload {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Uploading, Self::Uploading) | (Self::Done, Self::Done) => true,
            (Self::Failed { message: a, .. }, Self::Failed { message: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// A retry of one attempt of a turn.
type RetryRequest = Signal<Request<i64>>;

/// One open chat.
struct Room {
    bot: Uuid,
    /// Pages of this bot open now; the room closes with the last.
    open: Cell<u32>,
    owner: Owner,
    chat: Signal<Chat>,
    outbox: Signal<Request<Outgoing>>,
    pending: Signal<Vec<Pending>>,
    attach_notice: Signal<Option<String>>,
    quote: Signal<Option<Quote>>,
    /// Retries of failed turns, by turn.
    retries: RefCell<HashMap<(Uuid, i64), RetryRequest>>,
    /// Bumped when a retry's request is made, so the state reads it.
    retry_made: Signal<u32>,
    /// Each card's request, by the card's key.
    cards: RefCell<HashMap<String, Signal<Request<cards::CardOp>>>>,
    /// Edits each draft card saved, by the card's key: an editor closes
    /// once its save was taken.
    card_saves: Signal<HashMap<String, u32>>,
    /// The skill, social and connection cards' state, by key.
    more: cards_more::More,
}

thread_local! {
    static ROOMS: RefCell<HashMap<Uuid, std::rc::Rc<Room>>> = RefCell::default();
    /// Reactions whose answer is not in yet, by bot, message and thumbs up:
    /// a repeat goes under the same request ID, so the server keeps one,
    /// even after the chat closed and opened again. A switch of servers
    /// forgets them.
    static REACTIONS: RefCell<HashMap<(Uuid, Uuid, bool), Uuid>> = RefCell::default();
}

fn room(bot: Uuid) -> Result<std::rc::Rc<Room>, String> {
    ROOMS
        .with(|rooms| rooms.borrow().get(&bot).cloned())
        .ok_or_else(|| "This chat is closed.".to_owned())
}

/// `bot`'s open chat and the owner it lives under, for the screens built
/// on it (`crate::screens`).
pub(crate) fn chat(bot: Uuid) -> Result<(Owner, Signal<Chat>), String> {
    let room = room(bot)?;
    Ok((room.owner, room.chat))
}

/// Opens `bot`'s chat, or counts one more page of it.
pub fn open(bot: Uuid) -> Result<(), String> {
    if let Ok(room) = room(bot) {
        room.open.set(room.open.get() + 1);
        return Ok(());
    }
    session::server_checked()?;
    // No parent: the page that asked may go before the room does.
    let (owner, room) = Owner::detached().run(|| {
        nsh_core::element::create_root(move || {
            let chat = session::open_chat(bot);
            keep_read(bot, chat);
            Room {
                bot,
                open: Cell::new(1),
                owner: Owner::current(),
                chat,
                outbox: signal(Request::Idle),
                pending: signal(Vec::new()),
                attach_notice: signal(None),
                quote: signal(None),
                retries: RefCell::default(),
                retry_made: signal(0),
                cards: RefCell::default(),
                card_saves: signal(HashMap::new()),
                more: cards_more::More::default(),
            }
        })
    });
    debug_assert_eq!(owner, room.owner);
    ROOMS.with(|rooms| rooms.borrow_mut().insert(bot, std::rc::Rc::new(room)));
    Ok(())
}

/// Counts one page of `bot` fewer; the last closes the chat.
pub fn close(bot: Uuid) {
    let Ok(room) = room(bot) else { return };
    let left = room.open.get().saturating_sub(1);
    room.open.set(left);
    if left == 0 {
        ROOMS.with(|rooms| rooms.borrow_mut().remove(&bot));
        room.owner.dispose();
    }
}

/// Closes every chat, as a switch of servers does.
pub fn close_all() {
    REACTIONS.with(|r| r.borrow_mut().clear());
    let rooms: Vec<_> = ROOMS.with(|rooms| rooms.borrow_mut().drain().collect());
    for (_, room) in rooms {
        room.owner.dispose();
    }
}

/// Marks the bot read through its newest reply while its loaded chat is
/// open. Repeating a read is harmless, so a newer position simply sends
/// again.
fn keep_read(bot: Uuid, chat: Signal<Chat>) {
    let loaded = computed(move || chat.with(|c| c.conversation().is_some()));
    let unread_through = computed(move || {
        session::bots().with(|b| {
            b.list
                .iter()
                .find(|it| it.id == bot)
                .and_then(|it| it.read_state.as_ref())
                .filter(|read| read.unread)
                .and_then(|read| read.latest.as_ref().map(|latest| latest.position))
        })
    });
    effect(move || {
        let Some(position) = unread_through.get().filter(|_| loaded.get()) else {
            return;
        };
        let Ok(server) = session::server_checked() else {
            return;
        };
        let client = server.client.clone();
        spawn(async move {
            // The bots channel brings the updated read state.
            let _ = client.read(bot, ReadCommand::Through { position }).await;
        });
    });
}

// ---- What TSX reads -------------------------------------------------------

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
    /// `"owner"`, `"bot"`, `"note"`, `"exchange"`, `"mail"`, `"ask"` or
    /// `"typing"`.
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
    /// A turn is at work: Stop stops it.
    pub busy: bool,
    /// The composer.
    pub composer: ComposerItem,
}

/// A byte count as people read file sizes: 840 B, 6.2 kB, 3.1 MB.
pub fn size_label(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} kB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

fn file_item(file: &Attachment) -> FileItem {
    FileItem {
        id: file.id.to_string(),
        name: file.name.clone(),
        media_type: file.media_type.clone(),
        image: file.is_image(),
        detail: size_label(file.size),
        failed: false,
    }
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

fn line(row: &Row, registry: &else_client::mention::Registry, room: &Room) -> ChatLine {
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
            out.files = files.iter().map(file_item).collect();
            out.outcome = outcome.as_ref().map(|outcome| outcome_item(outcome, room));
        }
        Row::Bot {
            id,
            text,
            streaming,
            reaction,
        } => {
            out.kind = "bot".into();
            out.id = id.to_string();
            out.text = text.clone();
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
    }
    out
}

fn outcome_item(outcome: &Outcome, room: &Room) -> OutcomeItem {
    let retry = outcome.retry;
    // A retry made after this ran is read on the next run.
    let _ = room.retry_made.get();
    let request = retry.and_then(|r| {
        room.retries
            .borrow()
            .get(&(r.turn, r.attempt))
            .map(|request| request.get())
    });
    OutcomeItem {
        label: outcome.label.clone(),
        failed: outcome.failed,
        retry_turn: retry.map(|r| r.turn.to_string()),
        retry_attempt: retry.map(|r| r.attempt as f64),
        retrying: request.as_ref().is_some_and(Request::busy),
        retry_error: request.and_then(|r| r.error().map(|e| session::redact_keys(e.to_owned()))),
    }
}

/// The bots a message can mention, as the list has them now.
fn registry() -> else_client::mention::Registry {
    session::bots().with(|b| else_client::mention::Registry::new(&b.list))
}

/// The chat's state, live; its memo ends with the room.
pub fn state(bot: Uuid) -> Result<Memo<ChatState>, String> {
    let room = room(bot)?;
    let owner = room.owner;
    Ok(owner.run(move || {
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
                if let Some(conversation) = chat.conversation() {
                    lines.extend(
                        conversation::rows(conversation)
                            .iter()
                            .map(|row| line(row, &registry, &room)),
                    );
                    let asks = conversation::asks(conversation);
                    let waiting = !asks.is_empty();
                    lines.extend(asks.iter().map(|ask| ChatLine {
                        key: ask.key(),
                        kind: "ask".into(),
                        ask: Some(cards::item(ask, &room)),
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
                }
                ChatState {
                    status: status.to_owned(),
                    problem,
                    lines,
                    busy,
                    composer: composer_item(&room),
                }
            })
        })
    }))
}

fn composer_item(room: &Room) -> ComposerItem {
    let problem = room.outbox.with(|o| match o {
        Request::Unconfirmed { error, .. } => Some(format!(
            "{} It may have been sent. Sending it again unchanged cannot post it twice.",
            session::redact_keys(error.clone())
        )),
        Request::Failed(error) => Some(session::redact_keys(error.clone())),
        _ => None,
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
                    Upload::Done => size_label(item.file.size),
                    Upload::Failed { message, .. } => message.clone(),
                },
                failed: matches!(item.upload, Upload::Failed { .. }),
                ..file_item(&item.file)
            })
            .collect(),
        uploaded: pending.iter().all(|item| item.upload == Upload::Done),
        quote_title: quote.as_ref().map(|q| {
            if q.owner {
                "Replying to yourself".to_owned()
            } else {
                "Replying to the bot".to_owned()
            }
        }),
        quote_preview: quote.map(|q| q.text.split_whitespace().collect::<Vec<_>>().join(" ")),
    })
}

// ---- Actions ---------------------------------------------------------------

/// Sends `typed` with the picked files, replying to the quote when there is
/// one; whether the server took it. The composer's text is the caller's:
/// clear it only then, so a refused or lost message keeps its words (and a
/// lost one its request ID, while they stay the same).
pub async fn send(bot: Uuid, typed: String) -> Result<bool, String> {
    let room = room(bot)?;
    let typed = typed.trim().to_owned();
    let files: Vec<Attachment> = room
        .pending
        .with_untracked(|p| p.iter().map(|item| item.file.clone()).collect());
    let uploaded = room
        .pending
        .with_untracked(|p| p.iter().all(|item| item.upload == Upload::Done));
    if (typed.is_empty() && files.is_empty()) || !uploaded {
        return Err("Nothing to send yet.".into());
    }
    let quoted = room.quote.get_untracked();
    // A reply quotes the message it answers, as the desktop writes it.
    let text = match &quoted {
        Some(q) => else_client::reply::replying_to(q.subject(), &q.text, &typed),
        None => typed.clone(),
    };
    let message = Message {
        text,
        files,
        // Only the draft card's Send carries a draft.
        draft: None,
        answers_notice: None,
        reaction: None,
    };
    let op = room.outbox.with_untracked(|o| match o.unconfirmed_op() {
        Some(unconfirmed) if unconfirmed.message == message => unconfirmed.clone(),
        _ => Outgoing {
            request_id: Uuid::new_v4(),
            message: message.clone(),
        },
    });
    let client = session::server_checked()?.client.clone();
    let (taken, answer) = tokio::sync::oneshot::channel();
    let outbox = room.outbox;
    let pending = room.pending;
    let quote = room.quote;
    let chat = room.chat;
    room.owner.run(|| {
        session::submit(
            outbox,
            op,
            move |op| client.send(bot, op.message.request(op.request_id)),
            move |sent| {
                let _ = taken.send(());
                batch(|| {
                    if !outbox.try_set(Request::Idle) {
                        return;
                    }
                    // The words and the quote they answer leave together.
                    if quote.get_untracked() == quoted {
                        quote.set(None);
                    }
                    pending.update(|p| p.retain(|item| !message.files.contains(&item.file)));
                    chat.update(|c| {
                        // A late answer can name a message older than the
                        // loaded page; inserting it would open a gap below.
                        if let Some(conversation) = c.conversation_mut()
                            && conversation
                                .items()
                                .next()
                                .is_none_or(|oldest| sent.item.seq >= oldest.seq)
                        {
                            conversation.insert_item(sent.item);
                            conversation.insert_turn(sent.turn);
                        }
                    });
                });
            },
        );
    });
    // Settled when the server took it; dropped when it did not.
    Ok(answer.await.is_ok())
}

/// Forgets why the last send failed, once the owner edits the message.
pub fn edited(bot: Uuid) -> Result<(), String> {
    let room = room(bot)?;
    if matches!(room.outbox.get_untracked(), Request::Failed(_)) {
        room.outbox.set(Request::Idle);
    }
    Ok(())
}

/// Stops the turn at work.
pub async fn stop(bot: Uuid) -> Result<(), String> {
    let room = room(bot)?;
    let Some(request) = room
        .chat
        .with_untracked(|c| c.conversation().and_then(conversation::active_request))
    else {
        return Ok(());
    };
    let server = session::server_checked()?;
    server
        .client
        .clone()
        .cancel(bot, request)
        .await
        .map(drop)
        .map_err(|err| server.redact(err.to_string()))
}

/// Sets the message the next one replies to: message `item` of the chat.
pub fn reply_to(bot: Uuid, item: Option<Uuid>) -> Result<(), String> {
    let room = room(bot)?;
    let quote = match item {
        None => None,
        Some(item) => room.chat.with_untracked(|c| {
            c.conversation().and_then(|conversation| {
                conversation::rows(conversation)
                    .into_iter()
                    .find_map(|row| match row {
                        Row::Owner { id, text, .. } if id == item => {
                            Some(Quote { owner: true, text })
                        }
                        Row::Bot { id, text, .. } if id == item => {
                            Some(Quote { owner: false, text })
                        }
                        _ => None,
                    })
            })
        }),
    };
    room.quote.set(quote);
    Ok(())
}

/// Reacts to a bot's message: a message carrying the reaction, which the
/// chat shows as the mark on that message.
pub async fn react(bot: Uuid, item: Uuid, up: bool) -> Result<(), String> {
    let room = room(bot)?;
    let text = room
        .chat
        .with_untracked(|c| {
            c.conversation().and_then(|conversation| {
                conversation::rows(conversation)
                    .into_iter()
                    .find_map(|row| match row {
                        Row::Bot { id, text, .. } if id == item => Some(text),
                        _ => None,
                    })
            })
        })
        .ok_or("This message is no longer in the chat.")?;
    let kind = if up {
        ReactionKind::ThumbsUp
    } else {
        ReactionKind::ThumbsDown
    };
    let key = (bot, item, up);
    let request_id = REACTIONS.with(|r| *r.borrow_mut().entry(key).or_insert_with(Uuid::new_v4));
    let message = Message {
        text: else_client::reply::reaction(kind, "your earlier message", &text),
        files: Vec::new(),
        draft: None,
        answers_notice: None,
        reaction: Some(Reaction {
            item_id: item,
            kind,
        }),
    };
    let server = session::server_checked()?;
    match server
        .client
        .clone()
        .send(bot, message.request(request_id))
        .await
    {
        Ok(sent) => {
            // Only the ID this send used: a newer one recorded meanwhile
            // (after another tap's success cleared this) stays.
            REACTIONS.with(|r| {
                let mut r = r.borrow_mut();
                if r.get(&key) == Some(&request_id) {
                    r.remove(&key);
                }
            });
            session::try_update(room.chat, |c| {
                if let Some(conversation) = c.conversation_mut() {
                    conversation.insert_item(sent.item);
                    conversation.insert_turn(sent.turn);
                }
            });
            Ok(())
        }
        Err(err) => Err(format!(
            "{} It may have been sent. Choosing it again can't send it twice.",
            server.redact(err.to_string())
        )),
    }
}

/// Runs a failed turn again: `attempt` is the attempt that failed, so a
/// repeat queues one new attempt. Each attempt has its own request: a turn
/// that fails again can be retried again.
pub fn retry(bot: Uuid, turn: Uuid, attempt: i64) -> Result<(), String> {
    let room = room(bot)?;
    let client = session::server_checked()?.client.clone();
    let existing = room.retries.borrow().get(&(turn, attempt)).copied();
    let request = match existing {
        Some(request) => request,
        None => {
            let made = room.owner.run(|| signal(Request::Idle));
            room.retries.borrow_mut().insert((turn, attempt), made);
            room.retry_made.update(|n| *n += 1);
            made
        }
    };
    room.owner.run(|| {
        session::submit(
            request,
            attempt,
            move |attempt| client.retry_turn(bot, turn, attempt),
            |_| {},
        );
    });
    Ok(())
}

/// Loads the page before the oldest loaded message.
pub fn load_older(bot: Uuid) -> Result<(), String> {
    let room = room(bot)?;
    room.owner.run(|| session::load_older(bot, room.chat));
    Ok(())
}

/// Picks photos (`photos`) or files (`files`) for the next message and
/// uploads them at once. Problems with what was picked show in the
/// composer's `attachNotice`.
pub async fn attach(bot: Uuid, from: String) -> Result<(), String> {
    use nsh_core::picker::{FilePickRequest, PickRequest, PickedStatus};
    let room = room(bot)?;
    let room_left = MAX_FILES.saturating_sub(room.pending.with_untracked(Vec::len)) as u32;
    if room_left == 0 {
        room.attach_notice.set(Some(format!(
            "A message carries at most {MAX_FILES} files."
        )));
        return Ok(());
    }
    room.attach_notice.set(None);
    let picked = match from.as_str() {
        "photos" => {
            let mut request = PickRequest::new(true, room_left);
            request.max_dimension = Some(DevicePixels(2048));
            pick_images(request).await
        }
        "files" => {
            pick_files(FilePickRequest::new(true, room_left).max_size(MAX_FILE_BYTES as u64)).await
        }
        other => return Err(format!("Cannot pick from {other}.")),
    };
    // The chat may have closed while the picker was up, or while iOS read
    // what was picked: nothing more goes to it.
    if !ROOMS.with(|rooms| {
        rooms
            .borrow()
            .get(&bot)
            .is_some_and(|open| std::rc::Rc::ptr_eq(open, &room))
    }) {
        return Ok(());
    }
    for picked in picked {
        if picked.status == PickedStatus::TooLarge || picked.len > MAX_FILE_BYTES as u64 {
            room.attach_notice.try_set(Some(format!(
                "{} is larger than {} MB.",
                picked.name,
                MAX_FILE_BYTES / (1024 * 1024)
            )));
            continue;
        }
        let data = Arc::new(picked.data.bytes().to_vec());
        let file = Attachment {
            id: Uuid::new_v4(),
            name: picked.name,
            media_type: picked.mime,
            size: data.len() as u64,
        };
        session::try_update(room.pending, |p| {
            p.push(Pending {
                file: file.clone(),
                upload: Upload::Uploading,
            })
        });
        upload(&room, file, data);
    }
    Ok(())
}

/// Uploads one picked file and records how it went.
fn upload(room: &Room, file: Attachment, data: Arc<Vec<u8>>) {
    let id = file.id;
    let pending = room.pending;
    let marked = session::try_update(pending, |p| {
        if let Some(item) = p.iter_mut().find(|item| item.file.id == id) {
            item.upload = Upload::Uploading;
        }
    });
    if !marked {
        return;
    }
    let Ok(server) = session::server_checked() else {
        return;
    };
    let client = server.client.clone();
    let bot = room.bot;
    room.owner.run(|| {
        spawn(async move {
            let result = client.upload_attachment(bot, file, data.clone()).await;
            session::try_update(pending, |p| {
                let Some(item) = p.iter_mut().find(|item| item.file.id == id) else {
                    return;
                };
                item.upload = match result {
                    Ok(stored) => {
                        item.file = stored;
                        Upload::Done
                    }
                    Err(err) => Upload::Failed {
                        message: session::redact_keys(match err {
                            ClientError::Api { message, .. } => message,
                            err if err.outcome_unknown() => format!("{err} Tap to try again."),
                            err => err.to_string(),
                        }),
                        data,
                    },
                };
            });
        });
    });
}

/// Uploads a picked file that failed again, under the same ID.
pub fn retry_upload(bot: Uuid, file: Uuid) -> Result<(), String> {
    let room = room(bot)?;
    let failed = room.pending.with_untracked(|p| {
        p.iter()
            .find(|item| item.file.id == file)
            .and_then(|item| match &item.upload {
                Upload::Failed { data, .. } => Some((item.file.clone(), data.clone())),
                _ => None,
            })
    });
    if let Some((file, data)) = failed {
        upload(&room, file, data);
    }
    Ok(())
}

/// Takes a picked file out of the next message.
pub fn remove_file(bot: Uuid, file: Uuid) -> Result<(), String> {
    let room = room(bot)?;
    room.pending
        .update(|p| p.retain(|item| item.file.id != file));
    Ok(())
}

/// Where a file of `bot`'s chat is kept on the device, fetching it first:
/// for a thumbnail or the share sheet.
pub async fn local_file(bot: Uuid, file: Uuid) -> Result<String, String> {
    let room = room(bot)?;
    let attachment = room
        .chat
        .with_untracked(|c| {
            c.conversation().and_then(|conversation| {
                conversation::rows(conversation)
                    .into_iter()
                    .find_map(|row| match row {
                        Row::Owner { files, .. } => files.into_iter().find(|f| f.id == file),
                        _ => None,
                    })
            })
        })
        .ok_or("This file is no longer in the chat.")?;
    crate::files::fetch(bot, &attachment)
        .await
        .map(|path| path.to_string_lossy().into_owned())
}

// ---- Mentions --------------------------------------------------------------

/// A bot a mention being typed can name.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct MentionOffer {
    /// The bot.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its avatar's shape.
    pub avatar_shape: String,
    /// Its avatar's color.
    pub avatar_color: String,
}

/// The bots offered for the mention typed at the caret of `text`, at most
/// five; none for a selection that is not a caret.
pub fn mention_offers(text: &str, start: u32, end: u32) -> Vec<MentionOffer> {
    let Some(query) = crate::mentions::query_at(text, (start, end)) else {
        return Vec::new();
    };
    session::bots().with_untracked(|b| {
        crate::mentions::offered_bots(&query, &b.list)
            .into_iter()
            .map(|bot: Bot| MentionOffer {
                id: bot.id.to_string(),
                name: bot.name.clone(),
                avatar_shape: crate::tsx::wire_name(&bot.avatar.shape),
                avatar_color: crate::tsx::wire_name(&bot.avatar.color),
            })
            .collect()
    })
}

/// `text` with the mention typed at the caret replaced by `bot`'s name and
/// a space, and the caret after it (UTF-16 units); none when the field moved
/// on and no longer offers that bot.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Picked {
    /// The new text.
    pub text: String,
    /// Where the caret goes.
    pub caret: u32,
}

/// Writes `bot`'s name in place of the mention typed at the caret.
pub fn pick_mention(text: &str, start: u32, end: u32, bot: Uuid) -> Option<Picked> {
    let name = session::bots().with_untracked(|b| {
        let range = crate::mentions::pick_range(text, (start, end), bot, &b.list)?;
        let name = b.list.iter().find(|it| it.id == bot)?.name.clone();
        Some((range, name))
    });
    let ((from, to), name) = name?;
    let inserted = format!("@{name} ");
    let mut out = text.to_owned();
    let (a, b) = (
        crate::mentions::byte_at(text, from)?,
        crate::mentions::byte_at(text, to)?,
    );
    out.replace_range(a..b, &inserted);
    Some(Picked {
        text: out,
        caret: from + crate::mentions::utf16_len(&inserted),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_answer_folds_at_a_word() {
        assert_eq!(folded("short"), None);
        let long = "word ".repeat(200);
        let short = folded(&long).unwrap();
        assert!(short.ends_with("word…"), "{short}");
        assert!(short.chars().count() <= FOLDED + 1);
    }
}
