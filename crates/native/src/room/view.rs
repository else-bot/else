//! What TSX reads of an open chat: its transcript, cards and composer, as
//! one `ChatState` computed from the room.

use std::rc::Rc;

use else_client::request::Request;
use else_wire::items::ReactionKind;
use else_wire::skills::SkillInstallStatus;
use nsh_core::prelude::*;

use super::composer::Upload;
use super::quotes::{Author, Quote, QuoteKind};
use super::reading::Reading;
use super::sends::{Delivery, PROVIDER_UNAVAILABLE, Unsent};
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

/// An owner's message the server has not confirmed yet, as the desktop
/// shows it under the message.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct UnsentItem {
    /// Its request ID, for `Chats.retryUnsent`, `dismissUnsent` and
    /// `editUnsent`.
    pub request: String,
    /// "Sending…", "Checking delivery…", "Not confirmed", "Not sent" or
    /// "Not sent. {reason}".
    pub status: String,
    /// Why it failed, when the status does not say it.
    pub reason: Option<String>,
    /// `"pending"`, `"warning"` (its outcome is unknown) or `"danger"`
    /// (the server refused it).
    pub tone: String,
    /// Retry sends it again under its request ID.
    pub retry: bool,
    /// Edit takes it back to the composer.
    pub edit: bool,
    /// Dismiss drops it.
    pub dismiss: bool,
    /// Its model cannot run now: offer another.
    pub switch_model: bool,
}

/// A change the bot made, as one line: "Updated routine · Inbox check ·
/// View" or "Created bot · Scout · Details · Open chat".
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct EventItem {
    /// "Updated routine" or "Created bot".
    pub verb: String,
    /// The routine's or the new bot's name.
    pub name: String,
    /// `"routines"`: View opens the routines in bot details; `"bot"`:
    /// Details shows who made it and why.
    pub action: String,
    /// The bot created, while it exists: Open chat opens it.
    pub bot: Option<String>,
    /// "Created by Ada".
    pub creator: Option<String>,
    /// What the new bot is for.
    pub purpose: Option<String>,
}

/// The banner over a routine run's lines: "Scheduled routine · Inbox
/// check · 1 Dec, 09:00", which opens the routines in bot details.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RoutineItem {
    /// "Scheduled routine" or "Reminder".
    pub label: String,
    /// The routine's name.
    pub name: String,
    /// When the run was due.
    pub meta: String,
    /// The latest run failed and may run again: the routine Retry runs now.
    pub retry: Option<String>,
    /// What screen readers say of Retry: "Retry Inbox check now".
    pub retry_label: String,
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
    /// Who speaks in the block, as the desktop says it: "Replying to Scout"
    /// (this bot answering a task it received) or "Reply from Scout".
    pub voice: String,
    /// The bot whose face leads the block: this one replying, or the peer.
    pub speaker: String,
    /// Where it stands: "Needs you", "Replied", "Working", "Failed"…
    pub status_label: String,
    /// `"needs"` (it waits on the owner), `"failed"` or `"plain"`.
    pub tone: String,
    /// It shows open until the owner folds it; else as one line.
    pub open: bool,
    /// The folded line's text: the line for the owner in quotes, else the
    /// reply's start, else "No reply yet." / "No reply text.".
    pub preview: String,
    /// Above the task behind "Show task": "Task from Scout" or "Task Ada
    /// sent to Scout".
    pub task_heading: String,
    /// "For you: “…”", the task's line for the owner, unless the reply
    /// starts with it.
    pub for_you: Option<String>,
    /// Why it failed or stopped.
    pub reason: Option<String>,
    /// What screen readers say of the block.
    pub label: String,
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

/// A passage a sent message cites.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SentPassageItem {
    /// Its number, from 1: what `Chats.findQuoted` takes.
    pub number: f64,
    /// The quoted text on one line, cut at 110 characters.
    pub excerpt: String,
    /// What the owner said of it.
    pub comment: String,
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
    /// The passages an owner's "Replying to N passages:" message cites,
    /// each with what the owner said of it; `pieces` are its closing words.
    pub passages: Vec<SentPassageItem>,
    /// Passages of it the next message cites: the transcript marks them
    /// (`Chats.citedRanges`).
    pub cited: Vec<String>,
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
    /// An owner's message not confirmed yet (its key `unsent-<request>`).
    pub unsent: Option<UnsentItem>,
    /// An exchange line's card.
    pub exchange: Option<ExchangeItem>,
    /// An event line's change (`"event"`).
    pub event: Option<EventItem>,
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
    /// A rule line's version of the rules, which View opens.
    pub version: Option<f64>,
    /// A rule line's change was undone: it shows struck through.
    pub undone: bool,
    /// A note line of a settled question: the receipt the desktop folds it
    /// to, which expands to its context.
    pub receipt: Option<super::cards::ReceiptItem>,
    /// A note line of a settled draft: the receipt the desktop folds it to.
    pub draft_receipt: Option<super::cards::DraftReceiptItem>,
    /// The Settings section a note's "Open in Settings" opens (`"skills"`
    /// for an installed skill).
    pub settings: Option<String>,
    /// The day it starts ("Today", "Yesterday", "Thursday, 29 October"),
    /// on the first line of each day, which a separator above it names.
    pub day: Option<String>,
    /// The time under a message ("09:05"): the last of messages less
    /// than five minutes apart carries it.
    pub time: Option<String>,
    /// On the first line of a routine run: its banner.
    pub routine: Option<RoutineItem>,
    /// A bot's reply that starts a run of its turn's replies: the bot's
    /// face and name lead it.
    pub speaks: bool,
    /// An ask raised while the bot worked on another bot's task: "From
    /// Ada's task".
    pub from_task: Option<String>,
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
    /// The name of the file last taken out, which Undo puts back.
    pub removed: Option<String>,
    /// The message the next one replies to: "Replying to yourself" or
    /// "Replying to the bot", then its text on one line.
    pub quote_title: Option<String>,
    /// The quoted message on one line.
    pub quote_preview: Option<String>,
    /// Everything the next message quotes: the reply, then the cited
    /// passages, in order.
    pub quotes: Vec<QuoteItem>,
    /// Over several quotes: "2 quoted passages", beside Clear all.
    pub quotes_label: Option<String>,
    /// A quote carries a comment, so the message can go without words.
    pub commented: bool,
}

/// A quote of the next message, as the composer stacks it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct QuoteItem {
    /// What `Chats.removeQuote` and `Chats.commentQuote` take.
    pub id: String,
    /// A cited passage, whose comment can be edited; else the reply.
    pub passage: bool,
    /// Its number in the stack, over several quotes.
    pub number: Option<String>,
    /// Who wrote it: "You" or the bot's name.
    pub author: String,
    /// The quoted text on one line.
    pub excerpt: String,
    /// The quoted text as written, shown by "Show more".
    pub text: String,
    /// What the owner says of it.
    pub comment: String,
    /// The comment on one line.
    pub comment_line: String,
    /// Too long for its folded card: "Show more" shows it all.
    pub long: bool,
    /// The edit button's label: "Add a comment" or "Edit comment".
    pub edit_label: String,
}

/// The strip above the composer while the bot waits on the owner's answer
/// and none of the cards it waits on shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct PausedItem {
    /// "Ada is paused".
    pub title: String,
    /// "· waiting on your answer" or "· waiting on 2 answers".
    pub detail: String,
    /// "Jump to question", or "Jump to request" for a secret.
    pub jump: String,
    /// The keys of the lines it waits on, first the one Jump goes to: the
    /// strip hides while one of them is in view.
    pub keys: Vec<String>,
}

/// What the paused strip says while the cards of `lines` wait on the
/// owner: questions, approvals, connections and secret requests not on
/// their way.
fn paused(lines: &[ChatLine], bot_name: &str) -> Option<PausedItem> {
    let waiting: Vec<&AskItem> = lines
        .iter()
        .filter_map(|line| line.ask.as_ref())
        .filter(|ask| {
            matches!(ask.kind.as_str(), "question" | "connection" | "secret")
                && !ask.busy
                && !ask.accepted
        })
        .collect();
    let first = waiting.first()?;
    Some(PausedItem {
        title: format!("{bot_name} is paused"),
        detail: match waiting.len() {
            1 => "· waiting on your answer".to_owned(),
            n => format!("· waiting on {n} answers"),
        },
        jump: if first.kind == "secret" {
            "Jump to request"
        } else {
            "Jump to question"
        }
        .to_owned(),
        keys: waiting.iter().map(|ask| ask.key.clone()).collect(),
    })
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
    /// The paused strip, while the bot waits on the owner's answer.
    pub paused: Option<PausedItem>,
    /// A turn is at work or waits: Stop Work stops it.
    pub busy: bool,
    /// The composer's Stop button: `"hidden"`, `"ready"` or `"stopping"`
    /// (only while a turn is at work, not while it waits).
    pub stop: String,
    /// Why loading earlier messages failed.
    pub notice: Option<String>,
    /// The composer.
    pub composer: ComposerItem,
    /// An unread reply ends out of view: "New messages" offers to go
    /// down to it.
    pub unseen_below: bool,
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

fn exchange_item(exchange: &conversation::Exchange, me: (&str, &str)) -> ExchangeItem {
    use conversation::{Activity, ExchangeKind};
    use else_wire::items::BotReplyStatus;
    let heading = match exchange.kind {
        ExchangeKind::Received { .. } => format!("Task from {}", exchange.peer_name),
        ExchangeKind::Answered { .. } => format!("Answer from {}", exchange.peer_name),
    };
    let (status, failed, answer, reason) = match &exchange.kind {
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
            (Some(line), failed, answer.clone(), reason.clone())
        }
        ExchangeKind::Received { answer, reason } => (
            None,
            false,
            answer.clone(),
            reason.clone().map(session::redact_keys),
        ),
    };
    let received = matches!(exchange.kind, ExchangeKind::Received { .. });
    let activity = exchange.activity;
    let peer = exchange.peer_name.as_str();
    let (speaker, voice) = if received {
        (me.0.to_owned(), format!("Replying to {peer}"))
    } else {
        (exchange.peer.to_string(), format!("Reply from {peer}"))
    };
    let flat = answer.split_whitespace().collect::<Vec<_>>().join(" ");
    let preview = match (&exchange.owner_line, flat.is_empty(), activity.settled()) {
        (Some(line), _, _) => format!("\u{201c}{line}\u{201d}"),
        (None, false, _) => flat,
        (None, true, true) => "No reply text.".to_owned(),
        (None, true, false) => "No reply yet.".to_owned(),
    };
    let for_you = exchange
        .owner_line
        .as_ref()
        .filter(|line| !answer.trim_start().starts_with(line.trim()))
        .map(|line| format!("For you: \u{201c}{line}\u{201d}"));
    let task_heading = if received {
        format!("Task from {peer}")
    } else {
        format!("Task {} sent to {peer}", me.1)
    };
    let tone = match activity {
        Activity::NeedsYou => "needs",
        Activity::Failed => "failed",
        _ => "plain",
    };
    let (speaker_name, to) = if received { (me.1, peer) } else { (peer, me.1) };
    let title = exchange
        .title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .map_or_else(String::new, |t| format!(", {t}"));
    ExchangeItem {
        heading,
        peer: exchange.peer.to_string(),
        peer_name: exchange.peer_name.clone(),
        title: exchange.title.clone().filter(|t| !t.trim().is_empty()),
        prompt: if exchange.prompt.trim().is_empty() {
            "The task text is not available.".to_owned()
        } else {
            exchange.prompt.clone()
        },
        status,
        failed,
        answer_folded: folded(&answer),
        voice,
        speaker,
        status_label: activity.label().to_owned(),
        tone: tone.to_owned(),
        open: activity.opens(received),
        preview,
        task_heading,
        for_you,
        reason: reason.filter(|_| matches!(activity, Activity::Failed | Activity::Stopped)),
        label: format!(
            "{speaker_name} replying to {to}{title}, {}",
            activity.label()
        ),
        answer,
    }
}

/// An event line's words and actions, with the bots' names as the list
/// has them now.
fn event_item(event: &conversation::Event, registry: &else_client::mention::Registry) -> EventItem {
    use conversation::Change;
    match &event.change {
        Change::RoutineUpdated { name } => EventItem {
            verb: "Updated routine".into(),
            name: name.clone(),
            action: "routines".into(),
            ..EventItem::default()
        },
        Change::BotCreated(created) => {
            let now = registry.name(created.bot_id);
            EventItem {
                verb: "Created bot".into(),
                name: now.unwrap_or(&created.name).to_owned(),
                action: "bot".into(),
                bot: now.map(|_| created.bot_id.to_string()),
                creator: Some(format!(
                    "Created by {}",
                    registry
                        .name(created.creator_bot_id)
                        .unwrap_or(&created.creator_name)
                )),
                purpose: Some(created.purpose.clone()).filter(|p| !p.trim().is_empty()),
            }
        }
    }
}

/// A reply's Markdown with each image it links to spelled "Image
/// unavailable: label", as the GPUI app shows them: a reply's pictures come
/// as its files, and a link to one elsewhere is never fetched.
fn unavailable_images(markdown: &str) -> String {
    use markdown::mdast::Node;
    // An image starts with this; without one, a streamed reply is not
    // parsed here at each update.
    if !markdown.contains("![") {
        return markdown.to_owned();
    }
    fn visit(node: &Node, spans: &mut Vec<(usize, usize, String)>) {
        let label = match node {
            Node::Image(image) if image.alt.is_empty() => Some(&image.url),
            Node::Image(image) => Some(&image.alt),
            Node::ImageReference(image) if image.alt.is_empty() => Some(&image.identifier),
            Node::ImageReference(image) => Some(&image.alt),
            _ => None,
        };
        if let (Some(label), Some(at)) = (label, node.position()) {
            spans.push((at.start.offset, at.end.offset, label.clone()));
            return;
        }
        for child in node.children().into_iter().flatten() {
            visit(child, spans);
        }
    }
    let Ok(root) = markdown::to_mdast(markdown, &markdown::ParseOptions::gfm()) else {
        return markdown.to_owned();
    };
    let mut spans = Vec::new();
    visit(&root, &mut spans);
    let mut out = markdown.to_owned();
    for (start, end, label) in spans.into_iter().rev() {
        // Its words as plain text, whatever marks they hold.
        let escaped: String = label
            .chars()
            .flat_map(|c| {
                let mark = c.is_ascii_punctuation().then_some('\\');
                mark.into_iter().chain([c])
            })
            .collect();
        if out.is_char_boundary(start) && out.is_char_boundary(end) {
            out.replace_range(start..end, &format!("Image unavailable: {escaped}"));
        }
    }
    out
}

/// What a rule line says the bot did.
fn rule_change(change: else_wire::rules::RuleChange) -> &'static str {
    use else_wire::rules::RuleChange;
    match change {
        RuleChange::Added => "Added rule",
        RuleChange::Changed => "Changed rule",
        RuleChange::Removed => "Removed rule",
        RuleChange::Restored => "Restored rule",
        RuleChange::Unknown => "Updated rule",
    }
}

/// When a rule change was undone: "today 10:30", else "Dec 3".
fn rule_when<Tz: chrono::TimeZone>(
    at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<Tz>,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let local = at.with_timezone(&now.timezone());
    if local.date_naive() == now.date_naive() {
        local.format("today %H:%M").to_string()
    } else {
        local.format("%b %-d").to_string()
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

/// Messages less than this apart on one day share one time, the last's.
const BURST_GAP: chrono::TimeDelta = chrono::TimeDelta::minutes(5);

/// When a transcript line was written, and whether it is a message of the
/// owner or the bot, which carries the time under it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Timed {
    message: bool,
    at: Option<chrono::DateTime<chrono::Utc>>,
}

/// When `row` was written. A routine run's messages read under its line,
/// which dates it, and carry no time of their own.
fn timed(row: &Row, conversation: &Conversation) -> Timed {
    let item_at = |id: &uuid::Uuid| conversation.item(*id).and_then(|item| item.created_at);
    let routine = |id: &uuid::Uuid| {
        conversation
            .item(*id)
            .and_then(|item| conversation.turn(item.turn_id))
            .is_some_and(|turn| turn.routine.is_some())
    };
    match row {
        Row::Owner { id, .. } | Row::Bot { id, .. } => Timed {
            message: !routine(id),
            at: item_at(id),
        },
        Row::Note { id, .. }
        | Row::Rule { id, .. }
        | Row::Event(conversation::Event { id, .. }) => Timed {
            message: false,
            at: item_at(id),
        },
        Row::Exchange(exchange) => Timed {
            message: false,
            at: item_at(&exchange.id),
        },
        Row::Quiet { runs, .. } => Timed {
            message: false,
            at: runs
                .first()
                .and_then(|turn| Some(conversation.turn(*turn)?.routine.as_ref()?.due_at)),
        },
        Row::Mail { .. } | Row::Gap { .. } => Timed::default(),
    }
}

/// The time each message carries: messages from either side less than
/// [`BURST_GAP`] apart on one local day share the last one's.
fn burst_tails<Tz: chrono::TimeZone>(
    lines: &[Timed],
    zone: &Tz,
) -> Vec<Option<chrono::DateTime<chrono::Utc>>> {
    let joins = |a: Timed, b: Timed| match (a.at, b.at) {
        (Some(at), Some(next)) if a.message && b.message => {
            let gap = next - at;
            gap >= chrono::TimeDelta::zero()
                && gap < BURST_GAP
                && at.with_timezone(zone).date_naive() == next.with_timezone(zone).date_naive()
        }
        _ => false,
    };
    lines
        .iter()
        .enumerate()
        .map(|(ix, &line)| {
            let joined = lines.get(ix + 1).is_some_and(|&next| joins(line, next));
            line.at.filter(|_| line.message && !joined)
        })
        .collect()
}

/// The first dated line of each local day, which names the day.
fn day_starts<Tz: chrono::TimeZone>(
    lines: &[Timed],
    zone: &Tz,
) -> Vec<Option<chrono::DateTime<chrono::Utc>>> {
    let mut last = None;
    lines
        .iter()
        .map(|line| {
            let at = line.at?;
            let date = at.with_timezone(zone).date_naive();
            (last != Some(date)).then(|| {
                last = Some(date);
                at
            })
        })
        .collect()
}

/// A day separator's words: "Today", "Yesterday", "Thursday, 29 October",
/// or "29 October 2025" in another year.
fn day_label_in<Tz: chrono::TimeZone>(
    at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<Tz>,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    use chrono::Datelike as _;
    let at = at.with_timezone(&now.timezone());
    match (now.date_naive() - at.date_naive()).num_days() {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        _ if at.year() == now.year() => at.format("%A, %-d %B").to_string(),
        _ => at.format("%-d %B %Y").to_string(),
    }
}

/// Puts each line's day separator and the time under it, for the lines
/// `timed` dates, as seen at `now`.
fn mark_times<Tz: chrono::TimeZone>(
    lines: &mut [ChatLine],
    timed: &[Timed],
    now: chrono::DateTime<Tz>,
) where
    Tz::Offset: std::fmt::Display,
{
    let zone = now.timezone();
    let tails = burst_tails(timed, &zone);
    let days = day_starts(timed, &zone);
    for ((line, tail), day) in lines.iter_mut().zip(tails).zip(days) {
        line.time = tail.map(|at| at.with_timezone(&zone).format("%H:%M").to_string());
        line.day = day.map(|at| day_label_in(at, now.clone()));
    }
}

/// The banner of `turn`'s routine run, unless it ran with no news (its own
/// line names it).
fn routine_item(turn: &else_wire::turns::Turn, conversation: &Conversation) -> Option<RoutineItem> {
    let run = turn.routine.as_ref().filter(|run| !run.no_news)?;
    let retry = conversation
        .routines()
        .iter()
        .find(|routine| routine.id == run.routine_id)
        .filter(|routine| {
            turn.status.is_unsuccessful()
                && routine
                    .last_run
                    .as_ref()
                    .is_some_and(|last| last.due_at == run.due_at)
                && crate::screens::routine::retryable(routine)
        });
    Some(RoutineItem {
        label: run.label().to_owned(),
        name: run.name.clone(),
        meta: stamp(run.due_at),
        retry: retry.map(|routine| routine.id.to_string()),
        retry_label: format!("Retry {} now", run.name),
    })
}

/// Marks the lines that open a routine run (its banner), a run of the
/// bot's replies of one turn (its face and name) and the rows of one
/// turn. `rows` are the lines' rows, one each.
fn mark_runs(lines: &mut [ChatLine], rows: &[Row], conversation: &Conversation) {
    let turns: Vec<Option<uuid::Uuid>> = rows
        .iter()
        .map(|row| conversation::fold::turn_of(row, conversation))
        .collect();
    for (ix, (line, row)) in lines.iter_mut().zip(rows).enumerate() {
        let previous = ix.checked_sub(1).map(|ix| (&rows[ix], turns[ix]));
        let turn = turns[ix].and_then(|turn| conversation.turn(turn));
        let routine = turn.filter(|turn| turn.routine.is_some());
        if let Some(turn) = routine
            && !matches!(row, Row::Quiet { .. })
            && previous.is_none_or(|(_, t)| t != Some(turn.id))
        {
            line.routine = routine_item(turn, conversation);
        }
        line.speaks = matches!(row, Row::Bot { .. })
            && routine.is_none()
            && !previous
                .is_some_and(|(above, t)| matches!(above, Row::Bot { .. }) && t == turns[ix]);
    }
}

/// "From Ada's task" over an ask the bot raised while it worked on a task
/// from Ada. A skill, a connection or a notice is the bot's own.
fn from_task(ask: &conversation::Ask, conversation: &Conversation) -> Option<String> {
    use conversation::Ask;
    let turn = conversation
        .turns_in_order()
        .into_iter()
        .find(|turn| match ask {
            Ask::Question(q) => turn.questions.iter().any(|x| x.id == q.id),
            Ask::Draft(d) => turn.outgoing_drafts.iter().any(|x| x.id == d.id),
            Ask::Secret(r) => turn.secret_requests.iter().any(|x| x.id == r.id),
            Ask::Notice(_) | Ask::Skill(_) | Ask::Social(_) => false,
        })?;
    let sender = &conversation
        .task_receipt(turn.id)?
        .bot_task
        .as_ref()?
        .sender_name;
    Some(format!("From {sender}'s task"))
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
    me: (&str, &str),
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
            let (quoted, passages, body) = owner_body(text);
            out.quoted = quoted;
            out.passages = passages;
            out.pieces = crate::mentions::plain(&body, registry)
                .into_iter()
                .map(|(text, mention)| TextPiece { text, mention })
                .collect();
            out.cited = cited(room, *id);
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
            out.markdown = unavailable_images(&crate::mentions::markdown(text, registry));
            out.cited = cited(room, *id);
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
        Row::Rule { id, update } => {
            // "Changed rule · Pricing", and when it was undone.
            out.kind = "rule".into();
            out.id = id.to_string();
            out.detail = update.section.clone();
            out.text = format!("{} · {}", rule_change(update.change), update.section);
            out.version = Some(update.version as f64);
            out.undone = update.undone_at.is_some();
            out.meta = update
                .undone_at
                .map(|at| format!("Undone · {}", rule_when(at, chrono::Local::now())))
                .unwrap_or_default();
        }
        Row::Event(event) => {
            out.kind = "event".into();
            out.id = event.id.to_string();
            let item = event_item(event, registry);
            out.text = format!("{} · {}", item.verb, item.name);
            out.event = Some(item);
        }
        Row::Note { id, text } => {
            out.kind = "note".into();
            out.id = id.to_string();
            out.text = text.clone();
            out.receipt = conversation
                .question(*id)
                .filter(|question| !question.is_pending())
                .map(|question| {
                    let reply = conversation
                        .skipping_reply(question)
                        .map(|item| item.text.as_str());
                    super::cards::receipt(question, me.1, reply, stamp)
                });
            // An installed skill's note opens it in Settings → Skills.
            out.settings = conversation
                .skill_install(*id)
                .filter(|install| install.status == SkillInstallStatus::Installed)
                .map(|_| "skills".to_owned());
            out.draft_receipt = conversation
                .outgoing_draft(*id)
                .filter(|draft| !draft.is_open())
                .map(|draft| {
                    super::cards::draft_receipt(draft, conversation.approves_always(draft), stamp)
                });
        }
        Row::Exchange(exchange) => {
            out.kind = "exchange".into();
            out.exchange = Some(exchange_item(exchange, me));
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

/// Past this, a sent passage's excerpt is cut, as the GPUI app cuts it.
const PASSAGE_EXCERPT: usize = 110;

/// An owner message read for its line: the message a reply quotes, the
/// passages a multi-passage reply cites, and the owner's own words.
fn owner_body(text: &str) -> (Option<String>, Vec<SentPassageItem>, String) {
    if let Some((passages, note)) = super::quotes::sent_passages(text) {
        let items = passages
            .into_iter()
            .enumerate()
            .map(|(ix, passage)| {
                let flat = super::quotes::flatten(&passage.original);
                let mut excerpt: String = flat.chars().take(PASSAGE_EXCERPT).collect();
                if excerpt.len() < flat.len() {
                    excerpt.push('…');
                }
                SentPassageItem {
                    number: (ix + 1) as f64,
                    excerpt,
                    comment: passage.comment,
                }
            })
            .collect();
        return (None, items, note);
    }
    let parsed = else_client::reply::Replying::parse(text);
    let quoted = parsed.as_ref().map(|r| r.original());
    let body = parsed.map_or_else(|| text.to_owned(), |r| r.body.to_owned());
    (quoted, Vec::new(), body)
}

/// The passages of message `item` the next message cites.
fn cited(room: &Room, item: uuid::Uuid) -> Vec<String> {
    room.quotes.with(|quotes| {
        quotes
            .iter()
            .filter(|q| q.kind == QuoteKind::Passage && q.item == item)
            .map(|q| q.text.clone())
            .collect()
    })
}

/// The line of the owner's message `unsent`, which the server has not
/// confirmed.
fn unsent_line(unsent: &Unsent, registry: &else_client::mention::Registry) -> ChatLine {
    let text = unsent.message.text.clone();
    let (quoted, passages, body) = owner_body(&text);
    ChatLine {
        key: format!("unsent-{}", unsent.request_id),
        kind: "owner".into(),
        id: unsent.request_id.to_string(),
        quoted,
        passages,
        pieces: crate::mentions::plain(&body, registry)
            .into_iter()
            .map(|(text, mention)| TextPiece { text, mention })
            .collect(),
        files: unsent.message.files.iter().map(files::item).collect(),
        unsent: Some(unsent_item(unsent)),
        text,
        ..ChatLine::default()
    }
}

/// What the line of `unsent` says under it, and what the owner can do.
fn unsent_item(unsent: &Unsent) -> UnsentItem {
    let mut item = UnsentItem {
        request: unsent.request_id.to_string(),
        retry: unsent.is_retryable(),
        edit: unsent.is_rejected(),
        dismiss: unsent.is_dismissible(),
        ..UnsentItem::default()
    };
    let (status, reason, tone) = match unsent.delivery() {
        Delivery::Sending => ("Sending…".to_owned(), None, "pending"),
        Delivery::Checking { .. } => ("Checking delivery…".to_owned(), None, "pending"),
        Delivery::Unknown { reason } => ("Not confirmed".to_owned(), Some(reason), "warning"),
        Delivery::Rejected { reason, code } if code.as_deref() == Some(PROVIDER_UNAVAILABLE) => {
            item.switch_model = true;
            (format!("Not sent. {reason}"), None, "danger")
        }
        Delivery::Rejected { reason, .. } => ("Not sent".to_owned(), Some(reason), "danger"),
    };
    UnsentItem {
        status,
        reason: reason.cloned(),
        tone: tone.to_owned(),
        ..item
    }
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
                let me_id = room.bot.to_string();
                let me_name = registry.name(room.bot).unwrap_or("This bot").to_owned();
                let me = (me_id.as_str(), me_name.as_str());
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
                                .map(|row| line(row, me, &registry, &room, conversation)),
                        );
                        mark_runs(&mut lines, &rows, conversation);
                        let mut times: Vec<Timed> =
                            rows.iter().map(|row| timed(row, conversation)).collect();
                        let asks = conversation::asks(conversation);
                        let waiting = !asks.is_empty();
                        lines.extend(asks.iter().map(|ask| ChatLine {
                            key: ask.key().to_string(),
                            kind: "ask".into(),
                            ask: Some(room.card_item(ask)),
                            from_task: from_task(ask, conversation),
                            ..ChatLine::default()
                        }));
                        times.resize(lines.len(), Timed::default());
                        // The owner's messages not confirmed yet, newest last;
                        // one the chat holds already is confirmed.
                        let place = super::sends::Place::here(room.bot).ok();
                        super::sends::outbox().with(|o| {
                            for unsent in place
                                .as_ref()
                                .map_or(&[][..], |place| o.of(place))
                                .iter()
                                .filter(|u| !conversation.has_request(u.request_id))
                            {
                                lines.push(unsent_line(unsent, &registry));
                                times.push(Timed {
                                    // A refused one is not a message, nor one
                                    // that failed (its status says so).
                                    message: matches!(
                                        unsent.delivery(),
                                        Delivery::Sending | Delivery::Checking { .. }
                                    ),
                                    at: Some(unsent.sent_at),
                                });
                            }
                        });
                        mark_times(&mut lines, &times, chrono::Local::now());
                        mark_reading(&mut lines, &rows, conversation, room.reading.get());
                        if conversation::thinking(conversation) && !waiting {
                            lines.push(ChatLine {
                                key: "typing".into(),
                                kind: "typing".into(),
                                ..ChatLine::default()
                            });
                        }
                        busy = conversation::active_request(conversation).is_some();
                        stop = conversation::stop_with_sent(
                            conversation::stop_button(conversation),
                            room.stopping.get(),
                            conversation::active_request(conversation),
                        );
                    }
                    let notice = room.gap.with(|gap| match gap {
                        GapLoad::Failed(why) => Some(why.clone()),
                        GapLoad::Idle | GapLoad::Loading(_) => None,
                    });
                    let unseen_below = matches!(
                        room.reading.get(),
                        Reading::WhenSeen {
                            end_shown: false,
                            ..
                        }
                    ) && lines.iter().any(|line| line.kind == "end")
                        && unseen(room.bot);
                    ChatState {
                        paused: paused(&lines, &me_name),
                        unseen_below,
                        status: status.to_owned(),
                        problem,
                        lines,
                        busy,
                        stop: stop.as_str().to_owned(),
                        notice,
                        composer: composer_item(&room, &me_name),
                    }
                })
            })
        })
    }
}

/// Whether `bot` has replies the owner has not read, and is not muted.
fn unseen(bot: uuid::Uuid) -> bool {
    session::bots().with(|b| {
        b.list.iter().find(|it| it.id == bot).is_some_and(|it| {
            !it.silenced()
                && it
                    .read_state
                    .as_ref()
                    .is_some_and(|read| read.unread && !read.marked_unread)
        })
    })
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
                // As the GPUI app labels it.
                text: "NEW".into(),
                ..ChatLine::default()
            },
        );
    }
}

// Past these, a stacked quote's one-line excerpt or three-line comment may
// be cut off.
const LONG_EXCERPT: usize = 40;
const LONG_COMMENT: usize = 150;

/// The composer's stack of quotes, with "N quoted passages" over several.
fn quote_items(quotes: &[Quote], bot_name: &str) -> (Vec<QuoteItem>, Option<String>) {
    let numbered = quotes.len() > 1;
    let items = quotes
        .iter()
        .enumerate()
        .map(|(ix, quote)| {
            let excerpt = super::quotes::flatten(&quote.text);
            QuoteItem {
                id: quote.id.to_string(),
                passage: quote.kind == QuoteKind::Passage,
                number: numbered.then(|| (ix + 1).to_string()),
                author: match quote.author {
                    Author::Owner => "You".to_owned(),
                    Author::Bot => bot_name.to_owned(),
                },
                long: excerpt.chars().count() > LONG_EXCERPT
                    || quote.comment.chars().count() > LONG_COMMENT
                    || quote.comment.lines().count() > 1,
                excerpt,
                text: quote.text.clone(),
                comment_line: super::quotes::flatten(&quote.comment),
                comment: quote.comment.clone(),
                edit_label: if quote.comment.is_empty() {
                    "Add a comment"
                } else {
                    "Edit comment"
                }
                .to_owned(),
            }
        })
        .collect();
    let label = numbered.then(|| format!("{} quoted passages", quotes.len()));
    (items, label)
}

fn composer_item(room: &Room, bot_name: &str) -> ComposerItem {
    let problem = room.outbox.with(|o| {
        session::problem(
            o,
            "It may have been sent. Sending it again unchanged cannot post it twice.",
        )
    });
    let quotes = room.quotes.get();
    let reply = quotes.iter().find(|q| q.kind == QuoteKind::Reply);
    let (quote_list, quotes_label) = quote_items(&quotes, bot_name);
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
        removed: room
            .removed
            .with(|removed| removed.as_ref().map(|r| r.name().to_owned())),
        quote_title: reply.map(|q| q.author.replying().to_owned()),
        quote_preview: reply.map(|q| super::quotes::flatten(&q.text)),
        commented: quotes.iter().any(|q| !q.comment.trim().is_empty()),
        quotes: quote_list,
        quotes_label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::bots::ReplyPosition;
    use else_wire::conversation::Snapshot;
    use serde_json::json;

    const TURN: &str = "00000000-0000-0000-0000-000000000001";

    #[test]
    fn the_paused_strip_counts_the_unanswered_cards_and_jumps_to_the_first() {
        let ask = |kind: &str, key: &str, busy: bool| ChatLine {
            kind: "ask".into(),
            ask: Some(AskItem {
                kind: kind.into(),
                key: key.into(),
                busy,
                ..AskItem::default()
            }),
            ..ChatLine::default()
        };
        assert_eq!(paused(&[ask("draft", "d1", false)], "Ada"), None);
        assert_eq!(paused(&[ask("question", "q1", true)], "Ada"), None);
        let one = paused(&[ask("secret", "s1", false)], "Ada").unwrap();
        assert_eq!(
            (one.title.as_str(), one.detail.as_str(), one.jump.as_str()),
            (
                "Ada is paused",
                "· waiting on your answer",
                "Jump to request"
            )
        );
        let two = paused(
            &[ask("question", "q1", false), ask("connection", "q2", false)],
            "Ada",
        )
        .unwrap();
        assert_eq!(
            (two.detail.as_str(), two.jump.as_str()),
            ("· waiting on 2 answers", "Jump to question")
        );
        assert_eq!(two.keys, ["q1", "q2"]);
    }

    #[test]
    fn an_undone_rule_change_says_when() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-09T15:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let today = "2026-12-09T10:30:00Z".parse().unwrap();
        let earlier = "2026-12-03T10:30:00Z".parse().unwrap();
        assert_eq!(rule_when(today, now), "today 10:30");
        assert_eq!(rule_when(earlier, now), "Dec 3");
        assert_eq!(
            rule_change(else_wire::rules::RuleChange::Changed),
            "Changed rule"
        );
    }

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

    fn utc(at: &str) -> chrono::DateTime<chrono::Utc> {
        at.parse().unwrap()
    }

    #[test]
    fn a_day_separator_names_today_yesterday_the_weekday_or_the_year() {
        let now = utc("2026-11-04T12:00:00Z");
        assert_eq!(day_label_in(utc("2026-11-04T08:00:00Z"), now), "Today");
        assert_eq!(day_label_in(utc("2026-11-03T21:30:00Z"), now), "Yesterday");
        assert_eq!(
            day_label_in(utc("2026-10-29T10:00:00Z"), now),
            "Thursday, 29 October"
        );
        assert_eq!(
            day_label_in(utc("2025-10-29T10:00:00Z"), now),
            "29 October 2025"
        );
    }

    fn message(at: &str) -> Timed {
        Timed {
            message: true,
            at: Some(utc(at)),
        }
    }

    #[test]
    fn messages_close_together_share_the_last_ones_time_and_each_day_is_named_once() {
        let timed = [
            message("2026-11-03T09:00:00Z"),
            message("2026-11-03T09:04:00Z"),
            // Five minutes on: a time of its own.
            message("2026-11-03T09:09:00Z"),
            // Not a message: no time, but it breaks the run.
            Timed {
                message: false,
                at: Some(utc("2026-11-03T09:10:00Z")),
            },
            message("2026-11-03T09:11:00Z"),
            // A minute later, but the next day.
            message("2026-11-03T23:59:30Z"),
            message("2026-11-04T00:00:10Z"),
            Timed::default(),
        ];
        let mut lines = vec![ChatLine::default(); timed.len()];
        mark_times(&mut lines, &timed, utc("2026-11-04T12:00:00Z"));
        let times: Vec<_> = lines.iter().map(|l| l.time.as_deref()).collect();
        assert_eq!(
            times,
            [
                None,
                Some("09:04"),
                Some("09:09"),
                None,
                Some("09:11"),
                Some("23:59"),
                Some("00:00"),
                None
            ]
        );
        let days: Vec<_> = lines.iter().map(|l| l.day.as_deref()).collect();
        assert_eq!(
            days,
            [
                Some("Yesterday"),
                None,
                None,
                None,
                None,
                None,
                Some("Today"),
                None
            ]
        );
    }

    #[test]
    fn a_created_bot_opens_while_it_exists_and_reads_its_current_names() {
        use else_wire::items::BotCreated;
        let (scout, ada) = (uuid::Uuid::from_u128(1), uuid::Uuid::from_u128(2));
        let event = conversation::Event {
            id: uuid::Uuid::from_u128(9),
            change: conversation::Change::BotCreated(BotCreated {
                bot_id: scout,
                name: "Scout".into(),
                creator_bot_id: ada,
                creator_name: "Ada".into(),
                purpose: "Watches the inbox.".into(),
            }),
        };
        let gone = event_item(&event, &else_client::mention::Registry::default());
        assert_eq!(
            gone,
            EventItem {
                verb: "Created bot".into(),
                name: "Scout".into(),
                action: "bot".into(),
                bot: None,
                creator: Some("Created by Ada".into()),
                purpose: Some("Watches the inbox.".into()),
            }
        );
        let renamed = |id, name: &str| -> else_wire::bots::Bot {
            serde_json::from_value(json!({
                "id": id, "name": name, "avatar": {"shape": "star", "color": "green"},
            }))
            .unwrap()
        };
        let bots = [renamed(scout, "Scout 2"), renamed(ada, "Ada L")];
        let live = event_item(&event, &else_client::mention::Registry::new(&bots));
        assert_eq!(live.name, "Scout 2");
        assert_eq!(live.bot, Some(scout.to_string()));
        assert_eq!(live.creator.as_deref(), Some("Created by Ada L"));
    }

    /// The owner's "hi" and two replies of turn 1, then a routine run
    /// (turn 2, due `due`) that failed with `status` before writing, and
    /// the routine, whose last run was due `last`.
    fn routine_chat(status: &str, last: &str) -> else_client::model::Conversation {
        let routine = "00000000-0000-0000-0000-0000000000c1";
        let item = |n: u8, kind: &str| {
            json!({
                "id": format!("00000000-0000-0000-0000-0000000000a{n}"), "seq": n,
                "turn_id": TURN, "request_id": null, "kind": kind, "text": format!("m{n}"),
                "provider_id": "codex",
            })
        };
        let snapshot: Snapshot = serde_json::from_value(json!({
            "selected_provider_id": null,
            "event_cursor": "srv:bot:4",
            "items": [item(1, "user"), item(2, "assistant"), item(3, "assistant")],
            "turns": [{
                "id": TURN, "request_id": "00000000-0000-0000-0000-000000000003",
                "turn_no": 1, "provider_id": "codex", "status": "completed",
                "error": null, "effect_uncertain": false,
            }, {
                "id": "00000000-0000-0000-0000-000000000002",
                "request_id": "00000000-0000-0000-0000-000000000004",
                "turn_no": 2, "provider_id": "codex", "status": status,
                "error": { "code": "provider_failed", "message": "Out of credit." },
                "effect_uncertain": false,
                "routine": {
                    "routine_id": routine, "name": "Inbox check",
                    "due_at": "2026-12-01T09:00:00Z",
                },
            }],
            "activity": { "phase": "idle", "active_turn_id": null, "queued_count": 0 },
            "older_before_seq": null,
            "routines": [{
                "id": routine, "name": "Inbox check", "prompt": "Check.", "cron": "0 9 * * *",
                "timezone": "UTC", "enabled": true, "next_run_at": null,
                "updated_at": "2026-12-01T00:00:00Z", "failed_runs": 1,
                "last_run": { "due_at": last, "status": "failed", "skip_reason": null,
                    "turn_id": null, "error": null, "finished_at": null },
            }],
        }))
        .unwrap();
        else_client::model::Conversation::from_snapshot(snapshot).unwrap()
    }

    fn runs(conversation: &else_client::model::Conversation) -> Vec<ChatLine> {
        let rows = conversation::rows(conversation);
        let mut lines: Vec<ChatLine> = rows
            .iter()
            .map(|row| ChatLine {
                key: row.key(),
                ..ChatLine::default()
            })
            .collect();
        mark_runs(&mut lines, &rows, conversation);
        lines
    }

    #[test]
    fn the_latest_failed_routine_run_shows_its_banner_with_retry_and_replies_lead_with_the_bot_once()
     {
        let lines = runs(&routine_chat("failed", "2026-12-01T09:00:00Z"));
        let keys: Vec<_> = lines.iter().map(|l| l.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "00000000-0000-0000-0000-0000000000a1",
                "00000000-0000-0000-0000-0000000000a2",
                "00000000-0000-0000-0000-0000000000a3",
                // The failed run's own line, keyed by its turn.
                "00000000-0000-0000-0000-000000000002",
            ]
        );
        let speaks: Vec<_> = lines.iter().map(|l| l.speaks).collect();
        assert_eq!(speaks, [false, true, false, false]);
        assert_eq!(
            lines[3].routine,
            Some(RoutineItem {
                label: "Scheduled routine".into(),
                name: "Inbox check".into(),
                meta: stamp(utc("2026-12-01T09:00:00Z")),
                retry: Some("00000000-0000-0000-0000-0000000000c1".into()),
                retry_label: "Retry Inbox check now".into(),
            })
        );
        assert!(lines[..3].iter().all(|l| l.routine.is_none()));
    }

    #[test]
    fn an_older_failed_run_offers_no_retry() {
        let lines = runs(&routine_chat("failed", "2026-12-02T09:00:00Z"));
        let banner = lines[3].routine.as_ref().expect("the run's banner");
        assert_eq!(banner.retry, None);
    }

    #[test]
    fn a_replys_images_read_as_unavailable_with_their_label() {
        assert_eq!(
            unavailable_images("See ![the chart](https://x.test/a.png) and **this**."),
            "See Image unavailable: the chart and **this**."
        );
        assert_eq!(
            unavailable_images("![](https://x.test/b.png)"),
            "Image unavailable: https\\:\\/\\/x\\.test\\/b\\.png"
        );
        assert_eq!(
            unavailable_images("`![not](an image)`"),
            "`![not](an image)`"
        );
    }
}
