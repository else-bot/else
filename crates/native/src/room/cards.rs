//! The cards a bot waits on the owner with, for TSX: what each shows and
//! the requests that settle it. Each card's request lives in its room by
//! the card's key, so a resend after a lost answer repeats the same op, and
//! the server's update replaces the card once it is settled.

use std::collections::BTreeMap;

use else_client::api::{SaveSecret, validate_secret_metadata};
use else_client::request::Request;
use else_wire::notices::OwnerNoticeKind;
use else_wire::outgoing::{DraftAttachment, DraftContent, DraftEdit, OutgoingDraft};
use else_wire::questions::{QuestionAnswer, QuestionKind};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::{Room, room};
use crate::api::Message;
use crate::conversation::{self, Ask};
use crate::session;

/// What a card asks of the server.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum CardOp {
    Answer(QuestionAnswer),
    Approve(DraftEdit),
    /// The turn that drafted it has ended: a reply carrying it asks the bot
    /// to send it.
    SendAsIs(Message, Uuid),
    Discard,
    Edit(DraftEdit),
    /// The values, or none to decline.
    Secret(Option<SaveSecret>),
    Dismiss,
    /// A reply quoting the notice, built once and resent as is.
    Reply(Message, Uuid),
}

/// A choice of a question.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ChoiceItem {
    /// What `answerQuestion` takes.
    pub id: String,
    /// What it says.
    pub label: String,
    /// `"prominent"`, `"prominent-destructive"` or `"plain"`.
    pub fill: String,
}

/// A question's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct QuestionCard {
    /// What the bot adds under its question.
    pub context: Option<String>,
    /// Its choices.
    pub choices: Vec<ChoiceItem>,
    /// Several may be picked, then Submit.
    pub multiple: bool,
}

/// A draft's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DraftCard {
    /// A warning about where it came from.
    pub provenance: Option<String>,
    /// "To …".
    pub to: Option<String>,
    /// Copies, joined.
    pub cc: Option<String>,
    /// Hidden copies, joined.
    pub bcc: Option<String>,
    /// An email's subject, when the title does not already say it.
    pub subject: Option<String>,
    /// Its text.
    pub body: String,
    /// The files it carries, by name.
    pub files: Vec<String>,
    /// Send approves it; else the turn has ended and Send asks the bot in the
    /// chat to send it as it is.
    pub can_approve: bool,
    /// Who Send's confirmation says it goes to.
    pub confirm_to: String,
    /// The version shown, which Send's confirmation approves and no other.
    pub version: f64,
    /// It has a subject to edit.
    pub has_subject: bool,
    /// The subject being edited starts from this.
    pub edit_subject: String,
    /// The text being edited starts from this.
    pub edit_body: String,
}

/// A secret request's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SecretCard {
    /// Why the bot needs it.
    pub reason: String,
    /// What the bot says the secret is.
    pub detail: Option<String>,
    /// The site it is for.
    pub site: Option<String>,
    /// The variables it asks for, one masked field each.
    pub env: Vec<String>,
}

/// A notice's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct NoticeCard {
    /// What the bot tried.
    pub tried: Option<String>,
    /// A reply whose answer was lost: shown with Send again.
    pub unconfirmed_reply: Option<String>,
}

/// The card a line of the transcript shows for an ask.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct AskItem {
    /// `"question"`, `"connection"`, `"draft"`, `"secret"`, `"notice"`,
    /// `"skill"` or `"social"`.
    pub kind: String,
    /// The ask's id.
    pub id: String,
    /// The card's key, for its actions.
    pub key: String,
    /// The line above the title ("QUESTION", "DRAFT TO REVIEW").
    pub eyebrow: String,
    /// Its title: the question, the draft's, the secret's name, the
    /// notice's summary.
    pub title: String,
    /// A request of the card is under way.
    pub busy: bool,
    /// The server accepted the card's request; its update settles the card.
    pub accepted: bool,
    /// Edits of the draft saved so far: its editor closes when this grows.
    pub saves: u32,
    /// Why the card's last request did not go through.
    pub problem: Option<String>,
    /// A question's.
    pub question: Option<QuestionCard>,
    /// A draft's.
    pub draft: Option<DraftCard>,
    /// A secret request's.
    pub secret: Option<SecretCard>,
    /// A notice's.
    pub notice: Option<NoticeCard>,
    /// A skill install's.
    pub skill: Option<super::SkillCard>,
    /// A social setup's.
    pub social: Option<super::SocialCard>,
    /// A connection question's.
    pub connection: Option<super::ConnectionCard>,
}

/// The card's request, made under the room's owner the first time.
fn request(room: &Room, key: &str) -> Signal<Request<CardOp>> {
    if let Some(signal) = room.cards.borrow().get(key) {
        return *signal;
    }
    let made = room.owner.run(|| signal(Request::Idle));
    room.cards.borrow_mut().insert(key.to_owned(), made);
    made
}

pub(super) fn item(ask: &Ask, room: &Room) -> AskItem {
    let key = ask.key();
    let key_saved = key.clone();
    let state = request(room, &key).get();
    let problem = match &state {
        Request::Unconfirmed { error, .. } => Some(format!(
            "{} It may have gone through; trying again is safe.",
            session::redact_keys(error.clone())
        )),
        other => other.error().map(|e| session::redact_keys(e.to_owned())),
    };
    let mut item = AskItem {
        key,
        busy: state.busy(),
        accepted: matches!(state, Request::Accepted(_)),
        saves: room
            .card_saves
            .with(|s| s.get(&key_saved).copied().unwrap_or(0)),
        problem,
        ..AskItem::default()
    };
    match ask {
        Ask::Question(question) if else_client::connect::Consent::of(question).is_some() => {
            item.kind = "connection".into();
            item.id = question.id.to_string();
            item.eyebrow = "CONNECT AN ACCOUNT".into();
            item.title = question.title.clone();
            super::cards_more::connection(&mut item, room.bot, question, room);
        }
        Ask::Question(question) => {
            let approval = question.kind != QuestionKind::Choice;
            item.kind = "question".into();
            item.id = question.id.to_string();
            item.eyebrow = if approval {
                "NEEDS YOUR APPROVAL"
            } else {
                "QUESTION"
            }
            .into();
            item.title = question.title.clone();
            item.question = Some(QuestionCard {
                context: question.context.clone().filter(|c| !c.trim().is_empty()),
                choices: question
                    .choices
                    .iter()
                    .enumerate()
                    .map(|(index, choice)| ChoiceItem {
                        id: choice.id.clone(),
                        label: choice.label.clone(),
                        fill: match (
                            approval && index == 0 && !question.multiple,
                            question.kind == QuestionKind::Destructive,
                        ) {
                            (true, true) => "prominent-destructive",
                            (true, false) => "prominent",
                            (false, _) => "plain",
                        }
                        .into(),
                    })
                    .collect(),
                multiple: question.multiple,
            });
        }
        Ask::Draft(draft) => {
            item.kind = "draft".into();
            item.id = draft.id.to_string();
            item.eyebrow = "DRAFT TO REVIEW".into();
            item.title = draft.content.title();
            item.draft = Some(draft_card(draft));
        }
        Ask::Secret(asked) => {
            item.kind = "secret".into();
            item.id = asked.id.to_string();
            item.eyebrow = "NEEDS A SECRET".into();
            item.title = asked.name.clone();
            item.secret = Some(SecretCard {
                reason: asked.reason.clone(),
                detail: asked.description.clone().filter(|d| !d.trim().is_empty()),
                site: asked.website.clone(),
                env: asked.env.clone(),
            });
        }
        Ask::Notice(notice) => {
            item.kind = "notice".into();
            item.id = notice.id.to_string();
            item.eyebrow = match notice.kind {
                OwnerNoticeKind::Blocked => "BLOCKED, NEEDS YOU",
                OwnerNoticeKind::Decision => "NEEDS A DECISION",
                OwnerNoticeKind::Other(_) => "NEEDS YOU",
            }
            .into();
            item.title = notice.summary.clone();
            item.notice = Some(NoticeCard {
                tried: notice.tried.clone().filter(|t| !t.trim().is_empty()),
                unconfirmed_reply: match state.unconfirmed_op() {
                    Some(CardOp::Reply(message, _)) => Some(message.text.clone()),
                    _ => None,
                },
            });
        }
        Ask::Skill(install) => {
            item.kind = "skill".into();
            item.id = install.id.to_string();
            item.eyebrow = "WANTS TO INSTALL A SKILL".into();
            item.title = install.name.clone();
            super::cards_more::skill(&mut item, install, room.bot, room);
        }
        Ask::Social(setup) => {
            item.kind = "social".into();
            item.id = setup.id.to_string();
            item.eyebrow = "WANTS A CONNECTION".into();
            item.title = setup.reason.clone();
            super::cards_more::social(&mut item, setup, room);
        }
    }
    item
}

fn draft_card(draft: &OutgoingDraft) -> DraftCard {
    let (cc, bcc) = match &draft.content {
        DraftContent::Email { cc, bcc, .. } => (cc.join(", "), bcc.join(", ")),
        _ => (String::new(), String::new()),
    };
    let title = draft.content.title();
    let recipient = draft.content.recipient();
    let edit = draft.edit();
    DraftCard {
        provenance: draft.provenance_note().map(str::to_owned),
        confirm_to: recipient.clone().unwrap_or_else(|| "its recipient".into()),
        to: recipient,
        cc: (!cc.is_empty()).then_some(cc),
        bcc: (!bcc.is_empty()).then_some(bcc),
        // An email's title is its subject, so it is not repeated below.
        subject: draft
            .content
            .subject()
            .map(str::to_owned)
            .filter(|s| !s.is_empty() && *s != title),
        body: draft.content.body().to_owned(),
        files: draft
            .content
            .attachments()
            .iter()
            .map(|file| file.name.clone())
            .collect(),
        can_approve: draft.can_approve,
        version: draft.version as f64,
        has_subject: edit.subject.is_some(),
        edit_subject: edit.subject.clone().unwrap_or_default(),
        edit_body: edit.body,
    }
}

/// The ask of `bot`'s open chat whose key is `key`.
fn ask(room: &Room, key: &str) -> Result<Ask, String> {
    room.chat
        .with_untracked(|c| {
            c.conversation().and_then(|conversation| {
                conversation::asks(conversation)
                    .into_iter()
                    .find(|ask| ask.key() == key)
            })
        })
        .ok_or_else(|| "This card was settled meanwhile.".to_owned())
}

/// Sends a card's request; once accepted, the server's update replaces the
/// card. An op equal to the one whose outcome is unknown resends it.
fn submit(
    room: &Room,
    key: &str,
    op: CardOp,
    bot: Uuid,
    done: impl FnOnce() + 'static,
) -> Result<(), String> {
    let client = session::server_checked()?.client.clone();
    let request = request(room, key);
    let key_owned = key.to_owned();
    let chat = room.chat;
    room.owner.run(|| {
        session::submit(
            request,
            op,
            move |op| async move {
                let id = |prefix: char| {
                    key_owned
                        .strip_prefix(prefix)
                        .and_then(|k| k.strip_prefix('-'))
                        .and_then(|k| Uuid::parse_str(k).ok())
                        .unwrap_or_default()
                };
                let result = match op {
                    CardOp::Answer(answer) => {
                        client.answer_question(bot, id('q'), answer).await.map(drop)
                    }
                    CardOp::Approve(edit) => client
                        .approve_draft(bot, id('d'), edit, false)
                        .await
                        .map(drop),
                    CardOp::SendAsIs(reply, request_id) | CardOp::Reply(reply, request_id) => {
                        client.send(bot, reply.request(request_id)).await.map(drop)
                    }
                    CardOp::Discard => client.discard_draft(bot, id('d')).await.map(drop),
                    // The saved version shows at once, without waiting for
                    // the live update (which a proxy may block).
                    CardOp::Edit(edit) => {
                        client.edit_draft(bot, id('d'), edit).await.map(|saved| {
                            session::try_update(chat, |c| {
                                if let Some(conversation) = c.conversation_mut() {
                                    conversation.update_draft(saved);
                                }
                            });
                        })
                    }
                    CardOp::Secret(secret) => {
                        client.answer_secret(bot, id('s'), secret).await.map(drop)
                    }
                    CardOp::Dismiss => client.dismiss_owner_notice(bot, id('n')).await.map(drop),
                };
                match result {
                    // The owner's message settled the notice first; its
                    // update removes the card.
                    Err(err) if err.code() == Some("owner_notice_settled") => Ok(()),
                    result => result,
                }
            },
            move |()| done(),
        );
    });
    Ok(())
}

/// Answers a question with the choices picked (one, unless it takes
/// several).
pub fn answer_question(bot: Uuid, key: &str, choices: Vec<String>) -> Result<(), String> {
    let room = room(bot)?;
    let Ask::Question(question) = ask(&room, key)? else {
        return Err("This card is not a question.".into());
    };
    let answer = if question.multiple {
        QuestionAnswer::Multiple(choices)
    } else {
        QuestionAnswer::Single(choices.into_iter().next().ok_or("Pick a choice first.")?)
    };
    submit(&room, key, CardOp::Answer(answer), bot, || {})
}

/// Sends a draft as it is: approves it, or once its turn has ended asks the
/// bot in the chat to send it. Confirm with the owner first: `version` is
/// the one the confirmation showed, and a draft changed since is refused.
pub fn send_draft(bot: Uuid, key: &str, version: i64) -> Result<(), String> {
    let room = room(bot)?;
    let Ask::Draft(draft) = ask(&room, key)? else {
        return Err("This card is not a draft.".into());
    };
    if draft.version != version {
        return Err(
            "The draft changed while you were confirming. Review it and send it again.".into(),
        );
    }
    let op = if draft.can_approve {
        CardOp::Approve(draft.edit())
    } else {
        // One ID per version: a repeat or a retry posts it once.
        let reply = Message {
            text: "Send it as it is.".into(),
            files: Vec::new(),
            draft: Some(DraftAttachment {
                id: draft.id,
                edit: draft.edit(),
            }),
            answers_notice: None,
            reaction: None,
        };
        let id = format!("send-as-is:{}", draft.version);
        CardOp::SendAsIs(reply, Uuid::new_v5(&draft.id, id.as_bytes()))
    };
    submit(&room, key, op, bot, || {})
}

/// Discards a draft.
pub fn discard_draft(bot: Uuid, key: &str) -> Result<(), String> {
    let room = room(bot)?;
    submit(&room, key, CardOp::Discard, bot, || {})
}

/// Saves the owner's edits to a draft at the version shown; the card then
/// shows the new version. Nothing is sent when nothing changed.
pub fn edit_draft(
    bot: Uuid,
    key: &str,
    version: i64,
    subject: Option<String>,
    body: String,
) -> Result<bool, String> {
    let room = room(bot)?;
    let Ask::Draft(draft) = ask(&room, key)? else {
        return Err("This card is not a draft.".into());
    };
    // Edits apply to the version the editor opened on; one changed since
    // (another device edited it) is not overwritten with older text.
    if draft.version != version {
        return Err(
            "The draft changed while you were editing. Cancel to see it, then edit it again."
                .into(),
        );
    }
    let original = draft.edit();
    let edit = DraftEdit {
        subject: original.subject.as_ref().and(subject),
        body,
        ..original.clone()
    };
    if edit == original {
        return Ok(false);
    }
    let request = request(&room, key);
    let saves = room.card_saves;
    let saved_key = key.to_owned();
    submit(&room, key, CardOp::Edit(edit), bot, move || {
        // Ready for the next action at once, as the Rust card is.
        request.try_set(Request::Idle);
        session::try_update(saves, |s| *s.entry(saved_key).or_insert(0) += 1);
    })?;
    Ok(true)
}

/// Forgets a card's last request, as Cancel in its editor does.
pub fn reset(bot: Uuid, key: &str) -> Result<(), String> {
    let room = room(bot)?;
    request(&room, key).set(Request::Idle);
    Ok(())
}

/// Saves the secret's values in the server's vault, or declines it
/// (`None`). The card keeps no copy of them.
pub fn answer_secret(
    bot: Uuid,
    key: &str,
    values: Option<BTreeMap<String, String>>,
) -> Result<(), String> {
    let room = room(bot)?;
    let Ask::Secret(asked) = ask(&room, key)? else {
        return Err("This card is not a secret request.".into());
    };
    // Saved with the description and website the bot gave, as the desktop
    // saves them; the phone does not edit them.
    let description = asked.description.clone().unwrap_or_default();
    let website = asked.website.clone().unwrap_or_default();
    let secret = match values {
        Some(env) => {
            if !asked
                .env
                .iter()
                .all(|name| env.get(name).is_some_and(|v| !v.is_empty()))
            {
                return Err("Fill in every value first.".into());
            }
            let website = validate_secret_metadata(&description, &website)?;
            Some(SaveSecret {
                env,
                description,
                website,
            })
        }
        None => None,
    };
    let request = request(&room, key);
    submit(&room, key, CardOp::Secret(secret), bot, move || {
        // Once accepted, the card keeps no copy of the values while it
        // waits for the server's update to remove it.
        request.try_set(Request::Accepted(CardOp::Secret(None)));
    })
}

/// Marks a notice handled.
pub fn dismiss_notice(bot: Uuid, key: &str) -> Result<(), String> {
    let room = room(bot)?;
    let Ask::Notice(notice) = ask(&room, key)? else {
        return Err("This card is not a notice.".into());
    };
    // The bot that raised it settles it.
    submit(&room, key, CardOp::Dismiss, notice.bot_id, || {})
}

/// Replies to a notice with `words`, quoting it, and settles only this
/// notice where the server can. A reply whose answer was lost is sent again
/// as it was, whatever `words` holds now.
pub async fn reply_notice(bot: Uuid, key: String, words: String) -> Result<bool, String> {
    let room = room(bot)?;
    let Ask::Notice(notice) = ask(&room, &key)? else {
        return Err("This card is not a notice.".into());
    };
    // The reply goes to the bot that raised it.
    let bot = notice.bot_id;
    if let Some(op @ CardOp::Reply(..)) =
        request(&room, &key).with_untracked(|r| r.unconfirmed_op().cloned())
    {
        let (taken, answer) = tokio::sync::oneshot::channel();
        submit(&room, &key, op, bot, move || {
            let _ = taken.send(());
        })?;
        return Ok(answer.await.is_ok());
    }
    let words = words.trim().to_owned();
    if words.is_empty() {
        return Err("Write an answer first.".into());
    }
    let text = else_client::reply::replying_to("your earlier message", &notice.summary, &words);
    let server = session::server_checked()?;
    // Servers that cannot settle one ask refuse the field; the quote still
    // tells the bot which ask.
    let settles = server
        .client
        .clone()
        .capabilities()
        .await
        .map_err(|err| server.redact(err.to_string()))?
        .answers_notice;
    // From the text, so a double tap while this loads posts once.
    let request_id = Uuid::new_v5(&notice.id, text.as_bytes());
    let message = Message {
        text,
        files: Vec::new(),
        draft: None,
        answers_notice: settles.then_some(notice.id),
        reaction: None,
    };
    let (taken, answer) = tokio::sync::oneshot::channel();
    submit(
        &room,
        &key,
        CardOp::Reply(message, request_id),
        bot,
        move || {
            let _ = taken.send(());
        },
    )?;
    // Settled when the server took it; dropped when it did not.
    Ok(answer.await.is_ok())
}
