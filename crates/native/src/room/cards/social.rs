//! A social setup's card: a Telegram or Discord bot token, a connection
//! already made, or WhatsApp's pairing. A typed token reaches Rust only
//! with the request that sends it, and the request drops it once the
//! server answered.

use else_client::request::Request;
use else_wire::socials::{Connection, Pairing, Provider, SocialSetup};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::{AskItem, CardState};
use crate::asks::social::{self, Step, Token};
use crate::conversation::{self, Ask, AskKey};
use crate::room::Room;
use crate::session::{self, Chat};

#[derive(Clone, Copy)]
pub(in crate::room) struct SocialState {
    /// Creating the connection is its own request: once it exists, a retry
    /// only finishes the setup with it and never creates it twice.
    pub(super) create: Signal<Request<Token>>,
    pub(super) request: Signal<Request<Step>>,
    /// The server's connections of the setup's provider, once loaded.
    existing: Signal<Option<Vec<Connection>>>,
    pairing: Signal<Option<Pairing>>,
    /// Why following the pairing failed last.
    pairing_error: Signal<Option<String>>,
}

impl SocialState {
    /// The card's state, first shown: it loads what it can reuse and starts
    /// WhatsApp's pairing. Runs under the room's owner.
    pub(super) fn make(room: &Room, setup: &SocialSetup) -> Self {
        let state = Self {
            create: signal(Request::Idle),
            request: signal(Request::Idle),
            existing: signal(None),
            pairing: signal(None),
            pairing_error: signal(None),
        };
        state.load_existing(setup.provider);
        if setup.provider.pairs() {
            state.follow(setup.id, room.chat);
        }
        state
    }

    /// Loads the connections the card can use instead, under the room.
    fn load_existing(self, provider: Provider) {
        let Ok(server) = session::current() else {
            return;
        };
        let client = server.client.clone();
        spawn(async move {
            if let Ok(all) = social::existing(client, provider).await {
                self.existing.try_set(Some(all));
            }
        });
    }

    /// Follows setup `setup`'s WhatsApp pairing under the room while its
    /// card is asked.
    fn follow(self, setup: Uuid, chat: Signal<Chat>) {
        let Ok(server) = session::current() else {
            return;
        };
        let client = server.client.clone();
        self.pairing.set(None);
        let key = AskKey {
            kind: conversation::AskKind::Social,
            id: setup,
        };
        let asked = std::rc::Rc::new(move || {
            chat.try_get().is_some_and(|chat| {
                chat.conversation().is_some_and(|conversation| {
                    conversation::asks(conversation)
                        .iter()
                        .any(|ask| ask.key() == key)
                })
            })
        });
        let still_asked = asked.clone();
        spawn(async move {
            social::follow_pairing(
                client,
                else_client::api::socials::PairingTarget::Setup(setup),
                move |pairing| self.pairing.try_set(Some(pairing)) && untracked(|| asked()),
                // A settled setup (declined, or finished elsewhere) stops
                // the polling, whatever its last answer was.
                move |error| {
                    self.pairing_error.try_set(error.map(session::redact_keys))
                        && untracked(|| still_asked())
                },
            )
            .await;
        });
    }
}

/// One connection a social card can use instead.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ReuseItem {
    /// What `useConnection` takes.
    pub id: String,
    /// "Use Ops (@ops_bot)".
    pub label: String,
}

/// A WhatsApp pairing, as the card shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct PairingItem {
    /// `"starting"`, `"code"`, `"paired"`, `"expired"`, `"failed"` or
    /// `"unsupported"`.
    pub state: String,
    /// The code to scan, while there is one.
    pub code: Option<String>,
    /// How to scan it, with the code.
    pub help: Option<String>,
    /// "Linked …", once paired.
    pub linked: Option<String>,
    /// What `useConnection` takes to finish, once paired.
    pub connection: Option<String>,
    /// Why it failed.
    pub message: Option<String>,
    /// Why following it failed last.
    pub error: Option<String>,
}

/// A social setup's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SocialCard {
    /// Why the bot asks.
    pub reason: String,
    /// What the token is and where it comes from.
    pub help: String,
    /// WhatsApp links a device instead of taking a token.
    pub pairs: bool,
    /// The token field's accessibility label.
    pub token_label: String,
    /// The button that opens where the token comes from.
    pub portal_label: Option<String>,
    /// Where it opens.
    pub portal_url: Option<String>,
    /// Connections it can use instead.
    pub reuse: Vec<ReuseItem>,
    /// Why creating the connection did not go through.
    pub create_problem: Option<String>,
    /// Creating the connection is under way.
    pub creating: bool,
    /// WhatsApp's pairing.
    pub pairing: Option<PairingItem>,
}

pub(super) fn show(item: &mut AskItem, setup: &SocialSetup, state: &SocialState) {
    let provider = setup.provider;
    let create = state.create.get();
    item.kind = "social".into();
    item.id = setup.id.to_string();
    item.eyebrow = social::eyebrow(provider).into();
    item.title = format!("Connect {}", provider.label());
    let pairing = provider.pairs().then(|| {
        let mut shown = PairingItem {
            error: state.pairing_error.get(),
            ..PairingItem::default()
        };
        shown.state = match state.pairing.get() {
            None | Some(Pairing::Starting) => "starting".into(),
            Some(Pairing::Code { code, .. }) => {
                shown.code = Some(code);
                shown.help = Some(social::SCAN_HELP.into());
                "code".into()
            }
            Some(Pairing::Paired { connection }) => {
                shown.linked = Some(format!("Linked {}", connection.display_name));
                shown.connection = Some(connection.id.to_string());
                "paired".into()
            }
            Some(Pairing::Expired) => "expired".into(),
            Some(Pairing::Failed { message }) => {
                shown.message = Some(session::redact_keys(message));
                "failed".into()
            }
            Some(_) => "unsupported".into(),
        };
        shown
    });
    item.social = Some(SocialCard {
        reason: setup.reason.clone(),
        help: provider.token_help().into(),
        pairs: provider.pairs(),
        token_label: format!("{} bot token", provider.label()),
        portal_label: provider.portal().map(|(label, _)| label.to_owned()),
        portal_url: provider.portal().map(|(_, url)| url.to_owned()),
        reuse: state
            .existing
            .get()
            .unwrap_or_default()
            .iter()
            .map(|connection| ReuseItem {
                id: connection.id.to_string(),
                label: social::use_label(connection),
            })
            .collect(),
        create_problem: session::problem(&create, session::RETRY_SAFE),
        creating: create.busy(),
        pairing,
    });
}

impl Room {
    fn social(&self, key: AskKey) -> Result<(Box<SocialSetup>, SocialState), String> {
        match self.card(key)? {
            (Ask::Social(setup), CardState::Social(state)) => Ok((setup, state)),
            _ => Err("This card is another kind.".into()),
        }
    }

    fn step(&self, setup: Uuid, state: SocialState, step: Step) -> Result<(), String> {
        let client = session::current()?.client.clone();
        self.owner.run(|| {
            session::submit(
                state.request,
                step,
                move |step| step.send(client, setup),
                |()| {},
            );
        });
        Ok(())
    }

    /// Finishes the setup with connection `connection`: one already
    /// connected, or WhatsApp's once linked.
    pub fn use_connection(&self, key: AskKey, connection: Uuid) -> Result<(), String> {
        let (setup, state) = self.social(key)?;
        self.step(setup.id, state, Step::Use(connection))
    }

    /// Declines the setup.
    pub fn decline_social(&self, key: AskKey) -> Result<(), String> {
        let (setup, state) = self.social(key)?;
        self.step(setup.id, state, Step::Cancel)
    }

    /// Creates a Telegram or Discord connection with `token`, then finishes
    /// the setup with it. The request drops the token once the server
    /// answered.
    pub fn connect_social(&self, key: AskKey, token: String) -> Result<(), String> {
        let (setup, state) = self.social(key)?;
        let token = token.trim().to_owned();
        if token.is_empty() {
            return Err("Paste the bot token first.".into());
        }
        let client = session::current()?.client.clone();
        let (bot, id, provider) = (self.bot, setup.id, setup.provider);
        self.owner.run(|| {
            session::submit(
                state.create,
                Token(token),
                move |typed| async move {
                    match social::connect(client, id, provider, typed).await {
                        // The bot is already connected under another
                        // request: list it so the owner can use it.
                        Err(err) if social::is_conflict(&err) => {
                            state.load_existing(provider);
                            Err(err)
                        }
                        result => result,
                    }
                },
                move |connection: Connection| {
                    state.create.try_set(Request::Idle);
                    state.load_existing(provider);
                    // The room may have closed meanwhile; its card is gone.
                    if let Ok(room) = crate::room::room(bot)
                        && let Ok((setup, state)) = room.social(key)
                    {
                        let _ = room.step(setup.id, state, Step::Use(connection.id));
                    }
                },
            );
        });
        Ok(())
    }

    /// Asks WhatsApp for a new code, after one expired or the pairing
    /// failed.
    pub fn new_pairing(&self, key: AskKey) -> Result<(), String> {
        let (setup, state) = self.social(key)?;
        let chat = self.chat;
        self.owner.run(|| state.follow(setup.id, chat));
        Ok(())
    }
}
