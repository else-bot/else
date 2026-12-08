//! The skill, social and connection cards, for TSX: what each shows and
//! the requests that settle it. Like the other cards, each one's state
//! lives in its room by the card's key, so it outlives the cell that shows
//! it, and a resend after a lost answer repeats the same request. Typed
//! secrets (keys, a bot token, a password) reach Rust only with the request
//! that sends them, and the request drops them once the server answered.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

use else_client::connect::{Consent, Flow};
use else_client::request::Request;
use else_wire::questions::Question;
use else_wire::skills::{SkillInstall, SkillScope};
use else_wire::socials::{Connection, Pairing, SocialSetup};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::cards::AskItem;
use super::{Room, room};
use crate::asks::connection::{self, Action, Phase};
use crate::asks::skill::{self, Answer};
use crate::asks::social::{self, Step, Token};
use crate::conversation::{self, Ask};
use crate::session::{self, Chat};

/// The three cards' state in a room, by card key.
#[derive(Default)]
pub(super) struct More {
    skills: RefCell<HashMap<String, SkillState>>,
    socials: RefCell<HashMap<String, SocialState>>,
    connections: RefCell<HashMap<String, ConnectionState>>,
}

#[derive(Clone, Copy)]
struct SkillState {
    request: Signal<Request<Answer>>,
    scope: Signal<SkillScope>,
}

#[derive(Clone, Copy)]
struct SocialState {
    /// Creating the connection is its own request: once it exists, a retry
    /// only finishes the setup with it and never creates it twice.
    create: Signal<Request<Token>>,
    request: Signal<Request<Step>>,
    /// The server's connections of the setup's provider, once loaded.
    existing: Signal<Option<Vec<Connection>>>,
    pairing: Signal<Option<Pairing>>,
    /// Why following the pairing failed last.
    pairing_error: Signal<Option<String>>,
}

#[derive(Clone)]
struct ConnectionState {
    phase: Signal<Phase>,
    flow: Flow,
}

/// A skill install's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillCard {
    /// What the skill does.
    pub description: String,
    /// "Why: …", what the bot gave as its reason.
    pub why: Option<String>,
    /// Where it comes from: repo / path @ commit.
    pub source: String,
    /// "3 files · 4.2 kB".
    pub files: String,
    /// How many scripts run code, when any do.
    pub scripts: Option<String>,
    /// The second scope's label: "Only <bot>".
    pub only: String,
    /// The scope picked: `"all"` or `"bot"`.
    pub scope: String,
    /// The keys it needs, one masked field each.
    pub keys: Vec<String>,
    /// What the key fields' note says, when there are any.
    pub keys_note: Option<String>,
    /// What the install button says.
    pub install_label: String,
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

/// A connection question's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ConnectionCard {
    /// What the bot adds under its question.
    pub context: Option<String>,
    /// The inbox it connects.
    pub account: Option<String>,
    /// What the card says while it works, in place of its buttons.
    pub working: Option<String>,
    /// The main button's label, when it shows.
    pub action: Option<String>,
    /// Decline shows beside it.
    pub can_decline: bool,
    /// The app-specific password field shows.
    pub password: bool,
    /// The line under the buttons.
    pub note: Option<String>,
    /// The note says what failed.
    pub note_failed: bool,
}

fn problem<Op: Clone>(request: &Request<Op>) -> Option<String> {
    match request {
        Request::Unconfirmed { error, .. } => Some(format!(
            "{error} It may have gone through; trying again is safe."
        )),
        other => other.error().map(str::to_owned),
    }
}

/// The server's error without the owner key.
fn redacted(error: impl ToString) -> String {
    match session::server_checked() {
        Ok(server) => server.redact(error.to_string()),
        Err(_) => error.to_string(),
    }
}

// ---- What the cards show -----------------------------------------------------

fn skill_state(room: &Room, key: &str) -> SkillState {
    if let Some(state) = room.more.skills.borrow().get(key) {
        return *state;
    }
    let made = room.owner.run(|| SkillState {
        request: signal(Request::Idle),
        scope: signal(SkillScope::All),
    });
    room.more.skills.borrow_mut().insert(key.to_owned(), made);
    made
}

pub(super) fn skill(item: &mut AskItem, install: &SkillInstall, bot: Uuid, room: &Room) {
    let state = skill_state(room, &item.key);
    let request = state.request.get();
    let scope = state.scope.get();
    let resend = matches!(request.unconfirmed_op(), Some(Answer::Install { .. }));
    let name = skill::bot_name(bot);
    item.busy = request.busy();
    item.accepted = matches!(request, Request::Accepted(_));
    item.problem = problem(&request);
    item.skill = Some(SkillCard {
        description: install.description.clone(),
        why: (!install.reason.trim().is_empty()).then(|| format!("Why: {}", install.reason)),
        source: install.source.label(),
        files: skill::files_line(&install.files),
        scripts: skill::scripts_line(&install.files),
        only: format!("Only {name}"),
        scope: match scope {
            SkillScope::Bot => "bot",
            SkillScope::All | SkillScope::Unknown => "all",
        }
        .into(),
        keys: install.env.clone(),
        keys_note: (!install.env.is_empty()).then(|| skill::keys_note(&install.secret)),
        install_label: skill::install_label(scope, resend, &name),
    });
}

fn social_state(room: &Room, key: &str, setup: &SocialSetup) -> SocialState {
    if let Some(state) = room.more.socials.borrow().get(key) {
        return *state;
    }
    let made = room.owner.run(|| SocialState {
        create: signal(Request::Idle),
        request: signal(Request::Idle),
        existing: signal(None),
        pairing: signal(None),
        pairing_error: signal(None),
    });
    room.more.socials.borrow_mut().insert(key.to_owned(), made);
    // First shown: load what it can reuse, and start WhatsApp's pairing.
    let (id, provider, chat, key) = (setup.id, setup.provider, room.chat, key.to_owned());
    room.owner.run(|| {
        untracked(|| {
            load_existing(made, provider);
            if provider.pairs() {
                follow(made, id, chat, key);
            }
        })
    });
    made
}

/// Loads the connections the card can use instead, under the room.
fn load_existing(state: SocialState, provider: else_wire::socials::Provider) {
    let Ok(server) = session::server_checked() else {
        return;
    };
    let client = server.client.clone();
    spawn(async move {
        if let Ok(all) = social::existing(client, provider).await {
            state.existing.try_set(Some(all));
        }
    });
}

/// Follows a WhatsApp pairing under the room while its card is asked.
fn follow(state: SocialState, setup: Uuid, chat: Signal<Chat>, key: String) {
    let Ok(server) = session::server_checked() else {
        return;
    };
    let client = server.client.clone();
    state.pairing.set(None);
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
            setup,
            move |pairing| state.pairing.try_set(Some(pairing)) && untracked(|| asked()),
            // A settled setup (declined, or finished elsewhere) stops the
            // polling, whatever its last answer was.
            move |error| {
                state.pairing_error.try_set(error.map(|e| server.redact(e)))
                    && untracked(|| still_asked())
            },
        )
        .await;
    });
}

pub(super) fn social(item: &mut AskItem, setup: &SocialSetup, room: &Room) {
    let state = social_state(room, &item.key, setup);
    let provider = setup.provider;
    let create = state.create.get();
    let request = state.request.get();
    item.eyebrow = social::eyebrow(provider).into();
    item.title = format!("Connect {}", provider.label());
    item.busy = request.busy() || create.busy();
    item.accepted = matches!(request, Request::Accepted(_));
    item.problem = problem(&request);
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
                shown.message = Some(message);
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
        create_problem: problem(&create),
        creating: create.busy(),
        pairing,
    });
}

fn connection_state(
    room: &Room,
    key: &str,
    bot: Uuid,
    question: &Question,
) -> Option<ConnectionState> {
    if let Some(state) = room.more.connections.borrow().get(key) {
        return Some(state.clone());
    }
    let consent = Consent::of(question)?;
    let client = session::server_checked().ok()?.client.clone();
    let made = ConnectionState {
        phase: room.owner.run(|| signal(Phase::Checking)),
        flow: connection::flow(client, bot, question.id, consent),
    };
    room.more
        .connections
        .borrow_mut()
        .insert(key.to_owned(), made.clone());
    // The account may be connected already, from another card or bot. The
    // phase starts as Checking, so only the read is left to start.
    recover(&made);
    Some(made)
}

pub(super) fn connection(item: &mut AskItem, bot: Uuid, question: &Question, room: &Room) {
    let Some(state) = connection_state(room, &item.key, bot, question) else {
        return;
    };
    let phase = state.phase.get();
    let copy = connection::copy(&state.flow);
    let takes_password = state.flow.takes_password();
    let note = phase.note(&copy);
    item.busy = phase.working().is_some();
    item.connection = Some(ConnectionCard {
        context: question.context.clone().filter(|c| !c.trim().is_empty()),
        account: connection::account(&state.flow.consent),
        working: phase.working().map(str::to_owned),
        action: phase
            .action(&copy, takes_password)
            .map(|(label, _)| label.to_owned()),
        can_decline: phase.can_decline(),
        password: takes_password && matches!(phase, Phase::Ready(_)),
        note_failed: note.as_ref().is_some_and(|(_, failed)| *failed),
        note: note.map(|(message, _)| message),
    });
}

// ---- What the cards do -------------------------------------------------------

/// The card of `key` in `room`, with its kind checked by `pick`.
fn asked<T>(room: &Room, key: &str, pick: impl FnOnce(Ask) -> Option<T>) -> Result<T, String> {
    let ask = room
        .chat
        .with_untracked(|c| {
            c.conversation().and_then(|conversation| {
                conversation::asks(conversation)
                    .into_iter()
                    .find(|ask| ask.key() == key)
            })
        })
        .ok_or_else(|| "This card was settled meanwhile.".to_owned())?;
    pick(ask).ok_or_else(|| "This card is another kind.".to_owned())
}

/// Picks who may use the skill: `"all"` bots or only this `"bot"`.
pub fn set_skill_scope(bot: Uuid, key: &str, scope: &str) -> Result<(), String> {
    let room = room(bot)?;
    asked(&room, key, |ask| matches!(ask, Ask::Skill(_)).then_some(()))?;
    let state = skill_state(&room, key);
    if state.request.with_untracked(Request::busy) {
        return Ok(());
    }
    state.scope.set(match scope {
        "bot" => SkillScope::Bot,
        _ => SkillScope::All,
    });
    Ok(())
}

fn answer_skill(room: &Room, key: &str, bot: Uuid, answer: Answer) -> Result<(), String> {
    let install = asked(room, key, |ask| match ask {
        Ask::Skill(install) => Some(install.id),
        _ => None,
    })?;
    let client = session::server_checked()?.client.clone();
    let request = skill_state(room, key).request;
    room.owner.run(|| {
        session::submit(
            request,
            answer,
            move |answer| async move {
                client
                    .answer_skill_install(bot, install, answer.approval())
                    .await
                    .map(drop)
            },
            // Accepted, the card keeps no copy of the keys while it waits
            // for the server's update to replace it.
            move |()| {
                session::try_update(request, |r| {
                    if let Request::Accepted(answer) = r {
                        answer.forget_keys();
                    }
                });
            },
        );
    });
    Ok(())
}

/// Installs the skill for the scope picked, with every key typed or none.
/// An install whose answer was lost goes again exactly as sent, whatever
/// the fields hold now: they were cleared with it. Whether it went: keys
/// filled in only partly stay in their fields, and the card says why.
pub fn install_skill(
    bot: Uuid,
    key: &str,
    typed: BTreeMap<String, String>,
) -> Result<bool, String> {
    let room = room(bot)?;
    let names = asked(&room, key, |ask| match ask {
        Ask::Skill(install) => Some(install.env),
        _ => None,
    })?;
    let state = skill_state(&room, key);
    let unconfirmed = state.request.with_untracked(|r| match r.unconfirmed_op() {
        Some(op @ Answer::Install { .. }) => Some(op.clone()),
        _ => None,
    });
    if let Some(op) = unconfirmed {
        return answer_skill(&room, key, bot, op).map(|()| true);
    }
    match skill::keys(&names, &typed) {
        Ok(keys) => {
            let scope = state.scope.get_untracked();
            answer_skill(&room, key, bot, Answer::Install { scope, keys }).map(|()| true)
        }
        Err(message) => {
            state.request.update(|r| r.reject(message));
            Ok(false)
        }
    }
}

/// Declines the skill.
pub fn decline_skill(bot: Uuid, key: &str) -> Result<(), String> {
    let room = room(bot)?;
    answer_skill(&room, key, bot, Answer::Decline)
}

/// One file of a skill to review.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillFileItem {
    /// Its path in the skill.
    pub path: String,
    /// Its size, and whether it runs code.
    pub detail: String,
    /// Its text, when the server fetched it: what the file's page shows.
    pub body: Option<String>,
}

/// A skill's files, as the server fetched them from its source.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillFiles {
    /// The files, in the install's order.
    pub files: Vec<SkillFileItem>,
    /// "From repo / path @ commit".
    pub footer: String,
}

/// Loads the files of the skill card `key` to review.
pub async fn skill_files(bot: Uuid, key: String) -> Result<SkillFiles, String> {
    let room = room(bot)?;
    let install = asked(&room, &key, |ask| match ask {
        Ask::Skill(install) => Some(*install),
        _ => None,
    })?;
    drop(room);
    let client = session::server_checked()?.client.clone();
    let mut contents = client
        .skill_install(bot, install.id)
        .await
        .map_err(redacted)?
        .contents;
    Ok(SkillFiles {
        files: install
            .files
            .iter()
            .map(|file| SkillFileItem {
                path: file.path.clone(),
                detail: skill::file_detail(file),
                body: contents.remove(&file.path),
            })
            .collect(),
        footer: format!("From {}", install.source.label()),
    })
}

fn setup_of(room: &Room, key: &str) -> Result<SocialSetup, String> {
    asked(room, key, |ask| match ask {
        Ask::Social(setup) => Some(*setup),
        _ => None,
    })
}

fn step(room: &Room, key: &str, setup: &SocialSetup, step: Step) -> Result<(), String> {
    let client = session::server_checked()?.client.clone();
    let request = social_state(room, key, setup).request;
    let id = setup.id;
    room.owner.run(|| {
        session::submit(request, step, move |step| step.send(client, id), |()| {});
    });
    Ok(())
}

/// Finishes the setup with connection `connection`: one already connected,
/// or WhatsApp's once linked.
pub fn use_connection(bot: Uuid, key: &str, connection: Uuid) -> Result<(), String> {
    let room = room(bot)?;
    let setup = setup_of(&room, key)?;
    step(&room, key, &setup, Step::Use(connection))
}

/// Declines the setup.
pub fn decline_social(bot: Uuid, key: &str) -> Result<(), String> {
    let room = room(bot)?;
    let setup = setup_of(&room, key)?;
    step(&room, key, &setup, Step::Cancel)
}

/// Creates a Telegram or Discord connection with `token`, then finishes
/// the setup with it. The request drops the token once the server answered.
pub fn connect_social(bot: Uuid, key: &str, token: String) -> Result<(), String> {
    let room = room(bot)?;
    let setup = setup_of(&room, key)?;
    let token = token.trim().to_owned();
    if token.is_empty() {
        return Err("Paste the bot token first.".into());
    }
    let client = session::server_checked()?.client.clone();
    let state = social_state(&room, key, &setup);
    let (id, provider) = (setup.id, setup.provider);
    let key = key.to_owned();
    room.owner.run(|| {
        session::submit(
            state.create,
            Token(token),
            move |typed| async move {
                match social::connect(client, id, provider, typed).await {
                    // The bot is already connected under another request:
                    // list it so the owner can use it.
                    Err(err) if social::is_conflict(&err) => {
                        load_existing(state, provider);
                        Err(err)
                    }
                    result => result,
                }
            },
            move |connection: Connection| {
                state.create.try_set(Request::Idle);
                load_existing(state, provider);
                // The room may have closed meanwhile; its card is gone.
                if let Ok(room) = super::room(bot) {
                    let _ = step(&room, &key, &setup, Step::Use(connection.id));
                }
            },
        );
    });
    Ok(())
}

/// Asks WhatsApp for a new code, after one expired or the pairing failed.
pub fn new_pairing(bot: Uuid, key: &str) -> Result<(), String> {
    let room = room(bot)?;
    let setup = setup_of(&room, key)?;
    let state = social_state(&room, key, &setup);
    let (id, chat, key) = (setup.id, room.chat, key.to_owned());
    room.owner.run(|| follow(state, id, chat, key));
    Ok(())
}

fn connection_of(room: &Room, key: &str, bot: Uuid) -> Result<ConnectionState, String> {
    let question = asked(room, key, |ask| match ask {
        Ask::Question(question) => Some(*question),
        _ => None,
    })?;
    connection_state(room, key, bot, &question).ok_or_else(|| "This card is another kind.".into())
}

/// Reads back whether the account is connected.
fn check(state: &ConnectionState) {
    state.phase.set(Phase::Checking);
    recover(state);
}

fn recover(state: &ConnectionState) {
    let (phase, flow) = (state.phase, state.flow.clone());
    session::spawn_held(async move {
        let result = flow.recover().await;
        phase.try_set(Phase::of(result, None));
    });
}

/// Does what the connection card's main button says: signs in, saves the
/// app-specific password typed, confirms, or checks again. The password
/// leaves with the request.
pub fn connection_press(bot: Uuid, key: &str, password: String) -> Result<(), String> {
    let room = room(bot)?;
    let state = connection_of(&room, key, bot)?;
    let (phase, flow) = (state.phase, state.flow.clone());
    let copy = connection::copy(&flow);
    let Some((_, action)) = phase.get_untracked().action(&copy, flow.takes_password()) else {
        return Ok(());
    };
    match action {
        Action::Check => check(&state),
        Action::Confirm => {
            phase.set(Phase::Confirming);
            session::spawn_held(async move {
                phase.try_set(connection::confirm(&flow).await);
            });
        }
        Action::SignIn => {
            phase.set(Phase::SigningIn);
            session::spawn_held(async move {
                let exchanging = move || {
                    phase.try_set(Phase::Exchanging);
                };
                let confirming = move || {
                    phase.try_set(Phase::Confirming);
                };
                phase.try_set(connection::sign_in(&flow, exchanging, confirming).await);
            });
        }
        Action::SavePassword => {
            let typed = password.trim().to_owned();
            if typed.is_empty() {
                phase.set(Phase::Ready(Some(
                    "Paste the app-specific password first.".into(),
                )));
                return Ok(());
            }
            phase.set(Phase::Exchanging);
            session::spawn_held(async move {
                let confirming = move || {
                    phase.try_set(Phase::Confirming);
                };
                phase.try_set(connection::save_password(&flow, typed, confirming).await);
            });
        }
    }
    Ok(())
}

/// Declines the connection.
pub fn decline_connection(bot: Uuid, key: &str) -> Result<(), String> {
    let room = room(bot)?;
    let state = connection_of(&room, key, bot)?;
    if !state.phase.with_untracked(Phase::can_decline) {
        return Ok(());
    }
    let (phase, flow) = (state.phase, state.flow);
    phase.set(Phase::Cancelling);
    session::spawn_held(async move {
        phase.try_set(Phase::of(flow.cancel().await, None));
    });
    Ok(())
}
