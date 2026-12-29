//! The cards a bot waits on the owner with, for TSX: what each shows and
//! the requests that settle it. Each card's state lives in its room by the
//! card's key, so it outlives the cell that shows it, a resend after a lost
//! answer repeats the same op, and the server's update replaces the card
//! once it is settled. One file per kind of card.

mod approval;
mod connection;
mod draft;
mod markdown;
mod notice;
mod question;
mod secret;
mod skill;
mod social;

use else_client::api::SaveSecret;
use else_client::request::Request;
use else_wire::outgoing::DraftEdit;
use else_wire::questions::QuestionAnswer;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::Room;
use crate::api::Message;
use crate::conversation::{Ask, AskKey};
use crate::session;

pub use approval::ReceiptItem;
pub(crate) use approval::receipt;
pub use connection::ConnectionCard;
pub(crate) use draft::receipt as draft_receipt;
pub use draft::{DraftCard, DraftReceiptItem};
pub use notice::NoticeCard;
pub use question::QuestionCard;
pub use secret::SecretCard;
pub use skill::{SkillCard, SkillFileItem, SkillFiles};
pub use social::SocialCard;

/// What a question, draft, secret or notice card asks of the server, with
/// the id of the ask it settles.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum CardOp {
    Answer(Uuid, QuestionAnswer),
    /// Approves a draft; `true` approves its kind always.
    Approve(Uuid, DraftEdit, bool),
    /// The turn that drafted it has ended: a reply carrying it asks the bot
    /// to send it.
    SendAsIs(Message, Uuid),
    Discard(Uuid),
    Edit(Uuid, DraftEdit),
    /// The values, or none to decline.
    Secret(Uuid, Option<SaveSecret>),
    Dismiss(Uuid),
    /// A reply quoting the notice, built once and resent as is.
    Reply(Message, Uuid),
}

/// One card's state in its room, by the kind of card.
#[derive(Clone)]
pub(super) enum CardState {
    /// A secret request or notice: its request.
    Plain {
        request: Signal<Request<CardOp>>,
    },
    /// A question: its answer, the approval scope the owner picked, and
    /// whether its whole context shows.
    Question {
        request: Signal<Request<CardOp>>,
        scope: Signal<Option<String>>,
        expanded: Signal<bool>,
    },
    /// A draft: its request, and how many edits it saved, so an editor
    /// closes once its save was taken.
    Draft {
        request: Signal<Request<CardOp>>,
        saves: Signal<u32>,
    },
    Skill(skill::SkillState),
    Social(social::SocialState),
    Connection(connection::ConnectionState),
}

/// What every card shows of its request.
struct Status {
    busy: bool,
    accepted: bool,
    problem: Option<String>,
}

impl Status {
    fn of<Op>(request: &Request<Op>) -> Self {
        Self {
            busy: request.busy(),
            accepted: matches!(request, Request::Accepted(_)),
            problem: session::problem(request, session::RETRY_SAFE),
        }
    }
}

impl CardState {
    /// The state of `ask`'s card, before its first request. Runs under the
    /// room's owner.
    fn make(ask: &Ask, room: &Room) -> Self {
        let plain = || Self::Plain {
            request: signal(Request::Idle),
        };
        match ask {
            Ask::Question(question) => connection::ConnectionState::make(room, question)
                .map_or_else(
                    || Self::Question {
                        request: signal(Request::Idle),
                        scope: signal(None),
                        expanded: signal(false),
                    },
                    Self::Connection,
                ),
            Ask::Draft(_) => Self::Draft {
                request: signal(Request::Idle),
                saves: signal(0),
            },
            Ask::Secret(_) | Ask::Notice(_) => plain(),
            Ask::Skill(_) => Self::Skill(skill::SkillState::make()),
            Ask::Social(setup) => Self::Social(social::SocialState::make(room, setup)),
        }
    }

    /// Whether its request is under way or accepted, and why it failed,
    /// tracked.
    fn status(&self) -> Status {
        match self {
            Self::Plain { request }
            | Self::Question { request, .. }
            | Self::Draft { request, .. } => request.with(Status::of),
            Self::Skill(state) => state.request.with(Status::of),
            Self::Social(state) => {
                let creating = state.create.with(Request::busy);
                let status = state.request.with(Status::of);
                Status {
                    busy: status.busy || creating,
                    ..status
                }
            }
            Self::Connection(state) => Status {
                busy: state.phase.with(|phase| phase.working().is_some()),
                accepted: false,
                problem: None,
            },
        }
    }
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
    pub skill: Option<SkillCard>,
    /// A social setup's.
    pub social: Option<SocialCard>,
    /// A connection question's.
    pub connection: Option<ConnectionCard>,
}

impl Room {
    /// The state of `ask`'s card, made the first time.
    fn card_state(&self, ask: &Ask) -> CardState {
        self.cards
            .get_or_make(self.owner, ask.key(), || CardState::make(ask, self))
    }

    /// The card of `key`: its ask and its state.
    fn card(&self, key: AskKey) -> Result<(Ask, CardState), String> {
        let ask = self.ask(key)?;
        let state = self.card_state(&ask);
        Ok((ask, state))
    }

    /// The card `ask` shows, tracked.
    pub(super) fn card_item(&self, ask: &Ask) -> AskItem {
        let state = self.card_state(ask);
        let Status {
            busy,
            accepted,
            problem,
        } = state.status();
        let mut item = AskItem {
            key: ask.key().to_string(),
            busy,
            accepted,
            problem,
            ..AskItem::default()
        };
        match (ask, &state) {
            (Ask::Question(question), CardState::Connection(state)) => {
                connection::show(&mut item, question, state, &self.bot_name());
            }
            (
                Ask::Question(question),
                CardState::Question {
                    request,
                    scope,
                    expanded,
                },
            ) => {
                let picked = scope.get();
                let open = expanded.get();
                request.with(|request| {
                    question::show(
                        &mut item,
                        question,
                        &self.bot_name(),
                        (picked.as_deref(), open, request),
                    );
                });
            }
            (Ask::Draft(draft), CardState::Draft { request, saves }) => {
                item.saves = saves.get();
                draft::show(&mut item, draft, request.with(Request::unconfirmed));
            }
            (Ask::Secret(asked), _) => secret::show(&mut item, asked, &self.bot_name()),
            (Ask::Notice(notice), CardState::Plain { request }) => {
                notice::show(&mut item, notice, *request);
            }
            (Ask::Skill(install), CardState::Skill(state)) => {
                skill::show(&mut item, install, state, &self.bot_name());
            }
            (Ask::Social(setup), CardState::Social(state)) => social::show(&mut item, setup, state),
            // Each state is made for its own ask's kind.
            _ => {}
        }
        item
    }

    /// Sends a card's request; once accepted, the server's update replaces
    /// the card. An op equal to the one whose outcome is unknown resends it.
    fn submit_card(
        &self,
        request: Signal<Request<CardOp>>,
        op: CardOp,
        bot: Uuid,
        done: impl FnOnce() + 'static,
    ) -> Result<(), String> {
        self.submit_card_and_wait(request, op, bot, done).map(drop)
    }

    /// [`Room::submit_card`], resolving once the server took the request;
    /// `None` when it did not.
    fn submit_card_and_wait(
        &self,
        request: Signal<Request<CardOp>>,
        op: CardOp,
        bot: Uuid,
        done: impl FnOnce() + 'static,
    ) -> Result<impl Future<Output = Option<()>>, String> {
        let client = session::current()?.client.clone();
        let chat = self.chat;
        Ok(self.owner.run(|| {
            session::submit_and_wait(
                request,
                op,
                move |op| async move {
                    let result = match op {
                        CardOp::Answer(question, answer) => client
                            .answer_question(bot, question, answer)
                            .await
                            .map(drop),
                        CardOp::Approve(draft, edit, always) => client
                            .approve_draft(bot, draft, edit, always)
                            .await
                            .map(drop),
                        CardOp::SendAsIs(reply, request_id) | CardOp::Reply(reply, request_id) => {
                            client.send(bot, reply.request(request_id)).await.map(drop)
                        }
                        CardOp::Discard(draft) => client.discard_draft(bot, draft).await.map(drop),
                        // The saved version shows at once, without waiting
                        // for the live update (which a proxy may block).
                        CardOp::Edit(draft, edit) => {
                            client.edit_draft(bot, draft, edit).await.map(|saved| {
                                session::try_update(chat, |c| {
                                    if let Some(conversation) = c.conversation_mut() {
                                        conversation.update_draft(saved);
                                    }
                                });
                            })
                        }
                        CardOp::Secret(asked, secret) => {
                            client.answer_secret(bot, asked, secret).await.map(drop)
                        }
                        CardOp::Dismiss(notice) => {
                            client.dismiss_owner_notice(bot, notice).await.map(drop)
                        }
                    };
                    match result {
                        // The owner's message settled the notice first; its
                        // update removes the card.
                        Err(err) if err.code() == Some("owner_notice_settled") => Ok(()),
                        result => result,
                    }
                },
                move |()| done(),
            )
        }))
    }

    /// Sends again, unchanged, the card's request whose outcome is unknown,
    /// as "Retry same action" does.
    pub fn retry_card(&self, key: AskKey) -> Result<(), String> {
        let (
            _,
            CardState::Plain { request }
            | CardState::Question { request, .. }
            | CardState::Draft { request, .. },
        ) = self.card(key)?
        else {
            return Err("This card has nothing to retry.".into());
        };
        let op = request
            .with(|r| r.unconfirmed_op().cloned())
            .ok_or("Nothing is waiting to be retried.")?;
        match op {
            // Drops its values once accepted.
            CardOp::Secret(id, secret) => self.submit_secret(id, request, secret),
            op => self.submit_card(request, op, self.bot, || {}),
        }
    }

    /// Forgets a card's last request, as Cancel in its editor does. A
    /// settled card has none left to forget.
    pub fn reset_card(&self, key: AskKey) {
        if let Ok((
            _,
            CardState::Plain { request }
            | CardState::Question { request, .. }
            | CardState::Draft { request, .. },
        )) = self.card(key)
        {
            request.set(Request::Idle);
        }
    }
}
