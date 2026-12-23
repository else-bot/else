//! What the phone shows of a bot's conversation: the transcript rows, the
//! asks waiting on the owner, and whether the bot is replying. The
//! conversation itself, its pages and the live events applied on top, is
//! the shared `else_client::model::Conversation` the desktop uses too.

use std::collections::HashMap;

use else_client::model::{Conversation, GapSize};
use else_wire::bots::Phase;
use else_wire::email::TurnMail;
use else_wire::items::{Attachment, BotReplyStatus, Item, ItemKind, MessagePart, ReactionKind};
use else_wire::notices::{OwnerNotice, OwnerNoticeStatus};
use else_wire::outgoing::{DraftStatus, OutgoingDraft};
use else_wire::questions::{Question, QuestionStatus};
use else_wire::secrets::{SecretRequest, SecretRequestStatus};
use else_wire::skills::{SkillInstall, SkillInstallStatus, SkillScope};
use else_wire::socials::{SetupStatus, SocialSetup};
use else_wire::turns::{Turn, TurnStatus};
use uuid::Uuid;

pub mod exchange;
pub use exchange::Activity;

/// A message's text and its files. A message with files keeps its text
/// parts; the markers its plain text spells the files with are left out,
/// since the files show on their own.
fn message_parts(item: &Item) -> (String, Vec<Attachment>) {
    if item.parts.is_empty() {
        return (item.text.clone(), Vec::new());
    }
    let mut text = String::new();
    let mut files = Vec::new();
    for part in &item.parts {
        match part {
            MessagePart::Text { text: t } => text.push_str(t),
            MessagePart::File { file } => files.push(file.clone()),
        }
    }
    (text.trim().to_owned(), files)
}

/// One row of the transcript, as the phone shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Owner {
        id: Uuid,
        /// Its text without the files' markers.
        text: String,
        files: Vec<Attachment>,
        /// What became of the reply to it, when it did not complete.
        outcome: Option<Outcome>,
    },
    Bot {
        id: Uuid,
        /// Its text without the files' markers.
        text: String,
        /// Pictures, visuals and other files it attached.
        files: Vec<Attachment>,
        streaming: bool,
        /// The owner's latest reaction to it.
        reaction: Option<ReactionKind>,
    },
    /// A receipt or notice, centered and quiet.
    Note { id: Uuid, text: String },
    /// The bot renamed a routine, or created a bot.
    Event(Event),
    /// The bot changed one of its rules.
    Rule {
        id: Uuid,
        update: Box<else_wire::rules::RulesUpdate>,
    },
    /// Work handed between bots: a task another bot sent this one, or the
    /// answer to a task this one sent.
    Exchange(Box<Exchange>),
    /// Email that woke the bot, before what it did with it.
    Mail { turn: Uuid, mails: Vec<TurnMail> },
    /// Messages not loaded, just below the loaded item `above`; a press
    /// loads them.
    Gap { above: i64, size: GapSize },
    /// Routine runs that completed with no news, folded to one line
    /// (`fold::quiet`): one run, or consecutive runs of one routine.
    Quiet {
        /// The runs' turns, oldest first.
        runs: Vec<Uuid>,
        /// Their messages show below it.
        open: bool,
    },
}

/// A change the bot made, as one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: Uuid,
    pub change: Change,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// It renamed a routine (`routine_update`).
    RoutineUpdated { name: String },
    /// It created a bot (`bot_created`).
    BotCreated(else_wire::items::BotCreated),
}

/// One side of a task between bots, as a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exchange {
    pub id: Uuid,
    /// The other bot: who sent the task, or who answered it.
    pub peer: Uuid,
    pub peer_name: String,
    /// The task's short name, when the sender gave one.
    pub title: Option<String>,
    pub prompt: String,
    pub kind: ExchangeKind,
    /// Where the task stands.
    pub activity: Activity,
    /// The one line the task wrote for the owner, when it declared one.
    pub owner_line: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExchangeKind {
    /// A task another bot sent this one.
    Received {
        /// This bot's reply to it, so far.
        answer: String,
        /// Why it failed or stopped, from the turn that ran it.
        reason: Option<String>,
    },
    /// The answer to a task this bot sent.
    Answered {
        status: BotReplyStatus,
        answer: String,
        /// Why a failed task failed.
        reason: Option<String>,
    },
}

/// Something the bot waits on the owner to settle, shown as a card.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Question(Box<Question>),
    Draft(Box<OutgoingDraft>),
    Secret(Box<SecretRequest>),
    /// The bot is blocked or needs a decision, in its own words.
    Notice(Box<OwnerNotice>),
    /// The bot wants a skill installed.
    Skill(Box<SkillInstall>),
    /// The bot wants a Telegram, Discord or WhatsApp connection.
    Social(Box<SocialSetup>),
}

/// What kind of ask a card key names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AskKind {
    Question,
    Draft,
    Secret,
    Notice,
    Skill,
    Social,
}

impl AskKind {
    const ALL: [Self; 6] = [
        Self::Question,
        Self::Draft,
        Self::Secret,
        Self::Notice,
        Self::Skill,
        Self::Social,
    ];

    fn prefix(self) -> &'static str {
        match self {
            Self::Question => "q",
            Self::Draft => "d",
            Self::Secret => "s",
            Self::Notice => "n",
            Self::Skill => "k",
            Self::Social => "c",
        }
    }
}

/// A card's key: its ask's kind and id. TSX holds it as a string,
/// `"q-<id>"` for a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AskKey {
    pub kind: AskKind,
    pub id: Uuid,
}

impl std::fmt::Display for AskKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", self.kind.prefix(), self.id)
    }
}

impl std::str::FromStr for AskKey {
    type Err = String;

    /// Only the form `to_string` writes: a key in another spelling of the
    /// same id (compact, braced, URN, upper case) is refused.
    fn from_str(key: &str) -> Result<Self, String> {
        key.split_once('-')
            .and_then(|(prefix, id)| {
                let kind = AskKind::ALL.into_iter().find(|k| k.prefix() == prefix)?;
                let id = Uuid::parse_str(id).ok()?;
                Some(Self { kind, id })
            })
            .filter(|parsed| parsed.to_string() == key)
            .ok_or_else(|| format!("{key} is not a card key."))
    }
}

impl Ask {
    pub fn key(&self) -> AskKey {
        let (kind, id) = match self {
            Self::Question(question) => (AskKind::Question, question.id),
            Self::Draft(draft) => (AskKind::Draft, draft.id),
            Self::Secret(request) => (AskKind::Secret, request.id),
            Self::Notice(notice) => (AskKind::Notice, notice.id),
            Self::Skill(install) => (AskKind::Skill, install.id),
            Self::Social(setup) => (AskKind::Social, setup.id),
        };
        AskKey { kind, id }
    }
}

/// What the owner's message says under it: its turn's status line, as the
/// desktop words it (else_client::turn_status), and a retry when the server
/// can run it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub label: String,
    /// The line reports a failure.
    pub failed: bool,
    pub retry: Option<Retry>,
    /// It failed because the bot's model cannot run now (a CLI signed out
    /// on the server): another model may.
    pub switch_model: bool,
}

/// The API's code for a turn whose bot's provider cannot run now.
const PROVIDER_UNAVAILABLE: &str = "provider_unavailable";

/// Running a failed turn again: the attempt that failed is the request's
/// stable ID, so a repeat queues one new attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    pub turn: Uuid,
    pub attempt: i64,
}

impl Row {
    pub fn key(&self) -> String {
        match self {
            Self::Owner { id, .. }
            | Self::Bot { id, .. }
            | Self::Note { id, .. }
            | Self::Rule { id, .. }
            | Self::Event(Event { id, .. }) => id.to_string(),
            Self::Exchange(exchange) => exchange.id.to_string(),
            Self::Mail { turn, .. } => format!("mail-{turn}"),
            Self::Gap { above, .. } => format!("gap-{above}"),
            Self::Quiet { runs, .. } => match runs.as_slice() {
                [run] => format!("quiet-{run}"),
                runs => format!("quiet-runs-{}", runs.first().copied().unwrap_or_default()),
            },
        }
    }
}

/// The bot's current turn, while it works or waits (on the owner, a job or
/// another bot): what Stop stops. None while a turn only waits in the queue.
fn active_turn(conversation: &Conversation) -> Option<&Turn> {
    let turn = conversation.activity.as_ref()?.active_turn_id?;
    conversation
        .turn(turn)
        .filter(|turn| turn.status.is_working() || turn.status == TurnStatus::Waiting)
}

/// The turn Stop stops.
pub fn active_turn_id(conversation: &Conversation) -> Option<Uuid> {
    active_turn(conversation).map(|turn| turn.id)
}

/// The request of the turn Stop stops.
pub fn active_request(conversation: &Conversation) -> Option<Uuid> {
    active_turn(conversation).map(|turn| turn.request_id)
}

/// The transcript, oldest first.
pub fn rows(conversation: &Conversation) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut previous: Option<Uuid> = None;
    let mut settled = receipts(conversation);
    for item in conversation.items() {
        let first_of_turn = previous != Some(item.turn_id);
        previous = Some(item.turn_id);
        if let Some(size) = conversation.gap_below(item.seq) {
            rows.push(Row::Gap {
                above: item.seq,
                size,
            });
        }
        item_rows(conversation, item, first_of_turn, &mut rows);
        rows.extend(settled.remove(&item.id).into_iter().flatten());
    }
    // Mail that woke a turn which ended before writing anything (failed,
    // stopped, unknown) still shows, with what became of the turn.
    for turn in conversation.turns_in_order() {
        if turn.mail.is_empty()
            || rows
                .iter()
                .any(|row| matches!(row, Row::Mail { turn: t, .. } if *t == turn.id))
        {
            continue;
        }
        rows.push(Row::Mail {
            turn: turn.id,
            mails: turn.mail.clone(),
        });
        let (label, _) = else_client::turn_status::label(turn);
        if !label.is_empty() {
            rows.push(Row::Note {
                id: turn.id,
                text: label,
            });
        }
    }
    // A routine's run that failed before writing anything shows how it
    // ended, in its turn's place.
    for turn in conversation.turns_in_order() {
        let Some(note) = routine_failure(turn) else {
            continue;
        };
        if !turn.mail.is_empty() || rows.iter().any(|row| row.key() == note.key()) {
            continue;
        }
        // Before the first row of a later turn.
        let at = rows.iter().position(|row| {
            fold::turn_of(row, conversation)
                .and_then(|t| conversation.turn(t))
                .is_some_and(|t| t.turn_no > turn.turn_no)
        });
        rows.insert(at.unwrap_or(rows.len()), note);
    }
    rows
}

/// How a routine's run that did not succeed ended, as a note keyed by its
/// turn: no owner message carries it.
fn routine_failure(turn: &Turn) -> Option<Row> {
    if turn.routine.is_none() || !turn.status.is_unsuccessful() {
        return None;
    }
    let (label, _) = else_client::turn_status::label(turn);
    (!label.is_empty()).then(|| Row::Note {
        id: turn.id,
        // A failed turn's error may quote a request.
        text: crate::session::redact_keys(label),
    })
}

/// The rows of one item, after `rows`: none for one that says nothing.
fn item_rows(conversation: &Conversation, item: &Item, first_of_turn: bool, rows: &mut Vec<Row>) {
    let turn = conversation.turn(item.turn_id);
    // A turn new mail woke opens with that mail.
    if first_of_turn
        && let Some(turn) = turn.filter(|turn| !turn.mail.is_empty())
        && !rows
            .iter()
            .any(|row| matches!(row, Row::Mail { turn: t, .. } if *t == turn.id))
    {
        rows.push(Row::Mail {
            turn: turn.id,
            mails: turn.mail.clone(),
        });
    }
    match item.kind {
        // A reaction shows as its mark on the message it is about.
        ItemKind::User if item.reaction.is_some() => {}
        ItemKind::User => {
            if let Some(task) = &item.bot_task {
                rows.push(Row::Exchange(Box::new(Exchange {
                    id: item.id,
                    peer: task.sender_bot_id,
                    peer_name: task.sender_name.clone(),
                    title: task.title.clone(),
                    prompt: task.prompt.clone(),
                    kind: ExchangeKind::Received {
                        answer: exchange::answer(item, conversation),
                        reason: exchange::turn_reason(item, conversation),
                    },
                    activity: exchange::activity(item, conversation),
                    owner_line: exchange::owner_line(item),
                })));
                return;
            }
            let (text, files) = message_parts(item);
            rows.push(Row::Owner {
                id: item.id,
                text,
                files,
                outcome: turn.and_then(outcome),
            });
        }
        ItemKind::Assistant => {
            // The bot's "Thanks, noted" to a reaction says nothing new.
            if item.text.trim().is_empty() || conversation.is_feedback_acknowledgement(item) {
                return;
            }
            let streaming = turn.is_some_and(|turn| turn.status.is_working())
                && conversation
                    .activity
                    .as_ref()
                    .is_some_and(|a| a.active_turn_id == Some(item.turn_id));
            let (text, files) = message_parts(item);
            rows.push(Row::Bot {
                id: item.id,
                text,
                files,
                streaming,
                reaction: conversation.reaction_for(item.id),
            });
        }
        ItemKind::Status | ItemKind::Routine => {
            // A task another bot sent arrives as a status item.
            if let Some(task) = &item.bot_task {
                rows.push(Row::Exchange(Box::new(Exchange {
                    id: item.id,
                    peer: task.sender_bot_id,
                    peer_name: task.sender_name.clone(),
                    title: task.title.clone(),
                    prompt: task.prompt.clone(),
                    kind: ExchangeKind::Received {
                        answer: exchange::answer(item, conversation),
                        reason: exchange::turn_reason(item, conversation),
                    },
                    activity: exchange::activity(item, conversation),
                    owner_line: exchange::owner_line(item),
                })));
            } else if let Some(reply) = &item.bot_reply {
                rows.push(Row::Exchange(Box::new(Exchange {
                    id: item.id,
                    peer: reply.sender_bot_id,
                    peer_name: reply.sender_name.clone(),
                    title: reply.title.clone(),
                    prompt: reply.prompt.clone(),
                    kind: ExchangeKind::Answered {
                        status: reply.status.clone(),
                        answer: item.text.clone(),
                        // A server may quote a request in it.
                        reason: reply.reason.clone().map(crate::session::redact_keys),
                    },
                    activity: exchange::activity(item, conversation),
                    owner_line: exchange::owner_line(item),
                })));
            } else if let Some(update) = &item.routine_update {
                rows.push(Row::Event(Event {
                    id: item.id,
                    change: Change::RoutineUpdated {
                        name: update.name.clone(),
                    },
                }));
            } else if let Some(created) = &item.bot_created {
                rows.push(Row::Event(Event {
                    id: item.id,
                    change: Change::BotCreated(created.clone()),
                }));
            } else if let Some(update) = &item.rules_update {
                rows.push(Row::Rule {
                    id: item.id,
                    update: Box::new(update.clone()),
                });
            } else if !item.text.trim().is_empty() {
                rows.push(Row::Note {
                    id: item.id,
                    text: item.text.clone(),
                });
            }
        }
        ItemKind::Connector | ItemKind::Unknown => {}
    }
}

/// The settled asks of every turn, by the message each settled after: a
/// turn's messages may come between another's, and each ask shows once. One
/// that settled among messages not loaded is not shown.
fn receipts(conversation: &Conversation) -> HashMap<Uuid, Vec<Row>> {
    let mut settled = HashMap::<Uuid, Vec<Row>>::new();
    for turn in conversation.turns_in_order() {
        turn_receipts(conversation, turn, |anchor, row| {
            if let Some(anchor) = anchor {
                settled.entry(anchor).or_default().push(row);
            }
        });
    }
    settled
}

/// Gives `put` each settled ask of `turn` with the item it follows.
fn turn_receipts(conversation: &Conversation, turn: &Turn, mut put: impl FnMut(Option<Uuid>, Row)) {
    let last = conversation.question_anchor(turn.id, None);
    if let Some(note) = routine_failure(turn) {
        put(last, note);
    }
    for question in &turn.questions {
        let text = match (&question.status, &question.answer) {
            (QuestionStatus::Answered, Some(answer)) => {
                let labels: Vec<&str> = question
                    .choices
                    .iter()
                    .filter(|choice| answer.contains(&choice.id))
                    .map(|choice| choice.label.as_str())
                    .collect();
                format!("You answered “{}”: {}", question.title, labels.join(", "))
            }
            (QuestionStatus::Skipped | QuestionStatus::Cancelled, _) => {
                format!("“{}” was closed without an answer", question.title)
            }
            _ => continue,
        };
        put(
            conversation.question_anchor(turn.id, question.settled_at),
            Row::Note {
                id: question.id,
                text,
            },
        );
    }
    for request in &turn.secret_requests {
        let text = match request.status {
            SecretRequestStatus::Stored => format!("You saved {}", request.name),
            // Declined by the owner or withdrawn with its turn.
            SecretRequestStatus::Cancelled => format!("{} was not saved", request.name),
            // The owner sent a message instead of answering.
            SecretRequestStatus::Skipped => format!("{} was skipped", request.name),
            SecretRequestStatus::Pending | SecretRequestStatus::Unknown => continue,
        };
        put(
            conversation.question_anchor(turn.id, request.settled_at),
            Row::Note {
                id: request.id,
                text,
            },
        );
    }
    for notice in &turn.owner_notices {
        let label = match notice.status {
            OwnerNoticeStatus::Replied => "You replied",
            OwnerNoticeStatus::Dismissed => "Handled",
            // Pending is a card; a superseded one gave way to another card.
            OwnerNoticeStatus::Pending
            | OwnerNoticeStatus::Superseded
            | OwnerNoticeStatus::Other(_) => continue,
        };
        put(
            last,
            Row::Note {
                id: notice.id,
                text: format!("{label} · {}", notice.summary),
            },
        );
    }
    for install in &turn.skill_installs {
        let text = match install.status {
            SkillInstallStatus::Installed => format!(
                "Installed {} for {} · {}",
                install.name,
                if install.scope == Some(SkillScope::Bot) {
                    "this bot"
                } else {
                    "all bots"
                },
                if install.key_stored {
                    "key saved"
                } else if install.env.is_empty() {
                    "no key needed"
                } else {
                    "key not set"
                }
            ),
            SkillInstallStatus::Declined => format!("You declined {}", install.name),
            SkillInstallStatus::Cancelled => format!("{} was not installed", install.name),
            SkillInstallStatus::Pending | SkillInstallStatus::Unknown => continue,
        };
        put(
            conversation.question_anchor(turn.id, install.settled_at),
            Row::Note {
                id: install.id,
                text,
            },
        );
    }
    for setup in &turn.social_setups {
        let text = match setup.status {
            SetupStatus::Connected => format!("{} connected", setup.provider.label()),
            SetupStatus::Cancelled => {
                format!("{} connection request cancelled", setup.provider.label())
            }
            SetupStatus::Pending | SetupStatus::Unknown => continue,
        };
        put(last, Row::Note { id: setup.id, text });
    }
    for draft in &turn.outgoing_drafts {
        if !draft.is_open() && draft.status != DraftStatus::Superseded {
            put(
                conversation.draft_anchor(turn.id, draft.created_at, draft.settled_at),
                Row::Note {
                    id: draft.id,
                    text: format!("{}: {}", draft.content.title(), draft.label()),
                },
            );
        }
    }
}

/// What waits on the owner, oldest turn first, then what the tasks this
/// bot sent ask of the owner, as their answers carry it.
pub fn asks(conversation: &Conversation) -> Vec<Ask> {
    let mut asks = Vec::new();
    let mut from_tasks: Vec<Ask> = conversation
        .items()
        .filter_map(|item| item.bot_reply.as_ref())
        .flat_map(|reply| &reply.asks)
        .filter(|ask| ask.status == OwnerNoticeStatus::Pending)
        .map(|ask| Ask::Notice(Box::new(OwnerNotice::from(ask))))
        .collect();
    for turn in conversation.turns_in_order() {
        asks.extend(
            turn.questions
                .iter()
                .filter(|q| q.is_pending())
                .cloned()
                .map(|q| Ask::Question(Box::new(q))),
        );
        asks.extend(
            turn.outgoing_drafts
                .iter()
                .filter(|d| d.is_open())
                .cloned()
                .map(|d| Ask::Draft(Box::new(d))),
        );
        asks.extend(
            turn.secret_requests
                .iter()
                .filter(|r| r.is_pending())
                .cloned()
                .map(|r| Ask::Secret(Box::new(r))),
        );
        asks.extend(
            turn.owner_notices
                .iter()
                .filter(|n| n.status == OwnerNoticeStatus::Pending)
                .cloned()
                .map(|n| Ask::Notice(Box::new(n))),
        );
        asks.extend(
            turn.skill_installs
                .iter()
                .filter(|i| i.status == SkillInstallStatus::Pending)
                .cloned()
                .map(|i| Ask::Skill(Box::new(i))),
        );
        asks.extend(
            turn.social_setups
                .iter()
                .filter(|s| s.is_pending())
                .cloned()
                .map(|s| Ask::Social(Box::new(s))),
        );
    }
    // A notice also on this bot's own turns shows once.
    from_tasks.retain(|ask| !asks.iter().any(|a| a.key() == ask.key()));
    asks.append(&mut from_tasks);
    asks
}

/// The composer's Stop button, as the desktop shows it: only while a turn
/// is at work. A turn parked on the owner, its tasks or its jobs runs no
/// attempt, so the owner steers it by sending; Stop Work in the menu still
/// stops it (`active_request`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopButton {
    Hidden,
    Ready,
    /// The server is cancelling the turn.
    Stopping,
}

impl StopButton {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hidden => "hidden",
            Self::Ready => "ready",
            Self::Stopping => "stopping",
        }
    }
}

/// The composer's Stop button for the conversation now.
pub fn stop_button(conversation: &Conversation) -> StopButton {
    let Some(activity) = conversation.activity.as_ref() else {
        return StopButton::Hidden;
    };
    let parked = !asks(conversation).is_empty()
        || activity
            .active_turn_id
            .and_then(|id| conversation.turn(id))
            .is_some_and(|turn| turn.status == TurnStatus::Waiting);
    match activity.phase {
        Phase::Cancelling => StopButton::Stopping,
        Phase::Working | Phase::Queued if !parked => StopButton::Ready,
        _ => StopButton::Hidden,
    }
}

/// The Stop button with the stop this app sent: Stopping while the turn
/// it stopped (`stopping`, its request) is still the one at work, as the
/// GPUI desktop's own stopping set.
pub fn stop_with_sent(
    button: StopButton,
    stopping: Option<Uuid>,
    active: Option<Uuid>,
) -> StopButton {
    match (stopping, active) {
        (Some(sent), Some(now)) if sent == now => StopButton::Stopping,
        _ => button,
    }
}

/// Whether the newest item is the owner's and the bot has not started
/// writing: shown as a typing indicator.
pub fn thinking(conversation: &Conversation) -> bool {
    // Only a turn at work types: a queued one says Queued, a waiting one
    // what it waits for.
    if !active_turn(conversation).is_some_and(|turn| turn.status.is_working()) {
        return false;
    }
    conversation
        .items()
        .next_back()
        .is_none_or(|item| item.kind != ItemKind::Assistant)
}

fn outcome(turn: &Turn) -> Option<Outcome> {
    let (label, failed) = else_client::turn_status::label(turn);
    let retry = turn
        .attempt
        .filter(|_| turn.status == TurnStatus::Failed && turn.retryable)
        .map(|attempt| Retry {
            turn: turn.id,
            attempt,
        });
    (!label.is_empty() || retry.is_some()).then_some(Outcome {
        // A failed turn's error may quote a request.
        label: crate::session::redact_keys(label),
        failed,
        retry,
        switch_model: turn.status == TurnStatus::Failed
            && turn
                .error
                .as_ref()
                .is_some_and(|error| error.code == PROVIDER_UNAVAILABLE),
    })
}

pub mod fold;

#[cfg(test)]
mod tests;
