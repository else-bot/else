//! An open chat for TSX screens: the conversation the session loads and
//! follows, the composer's message, its files and the reply it quotes,
//! reactions and retries. Everything stays in Rust under the room's own
//! owner; TSX reads it as one `ChatState` and calls the room's actions.
//!
//! A room is opened per bot, each page with a lease of its own
//! ([`crate::scopes`]): two pages of one bot share it, and it closes with
//! the last lease. Switching servers closes every room.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use else_client::api::ReadCommand;
use else_client::request::Request;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::conversation::{self, Ask, AskKey, Row};
use crate::scopes::{Lease, Registry, Scopes};
use crate::session::{self, Chat};

mod cards;
mod composer;
mod paste;
mod quoted;
mod quotes;
mod reading;
mod sends;
pub(crate) use sends::{forget as forget_sends, resolve_all as resolve_sends};
mod tsx;
mod turns;
mod view;
mod warm;
mod window;
pub use cards::{SkillFileItem, SkillFiles};
pub use tsx::{Cards, Chats, SecretValue};
pub(crate) use view::FileItem;

use cards::AskItem;
use view::ChatState;

use composer::{Outgoing, Pending};
use quotes::Quote;
use reading::{Policy, Reading};
use turns::RetryRequest;

/// Values of a room by key, each made under the room's owner the first
/// time its key is asked for.
struct Keyed<K, V>(RefCell<HashMap<K, V>>);

impl<K, V> Default for Keyed<K, V> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<K: Eq + Hash, V: Clone> Keyed<K, V> {
    /// The value of `key`, made by `make` under `owner` the first time.
    /// `make` runs untracked, so a memo that asks does not follow what it
    /// reads.
    fn get_or_make(&self, owner: Owner, key: K, make: impl FnOnce() -> V) -> V {
        if let Some(value) = self.0.borrow().get(&key) {
            return value.clone();
        }
        let made = owner.run(|| untracked(make));
        self.0.borrow_mut().entry(key).or_insert(made).clone()
    }
}

/// One open chat.
pub(crate) struct Room {
    bot: Uuid,
    owner: Owner,
    chat: Signal<Chat>,
    outbox: Signal<Request<Outgoing>>,
    /// A question card's typed answer, kept apart from the composer's
    /// message so neither replaces the other's request ID.
    answers: Signal<Request<Outgoing>>,
    pending: Signal<Vec<Pending>>,
    /// The file the owner last took out of the next message, for Undo.
    removed: Signal<Option<composer::Removed>>,
    attach_notice: Signal<Option<String>>,
    /// What the next message quotes: one reply at most, then the cited
    /// passages, in order.
    quotes: Signal<Vec<Quote>>,
    /// Retries of failed turns, by turn and the attempt that failed.
    retries: Keyed<(Uuid, i64), RetryRequest>,
    /// Each card's state, by the card's key.
    cards: Keyed<AskKey, cards::CardState>,
    /// What the owner has seen of it.
    reading: Signal<reading::Reading>,
    /// The no-news routine runs the owner opened.
    unfolded: Signal<crate::conversation::fold::Unfolded>,
    /// Loading a stretch of messages not loaded yet.
    gap: Signal<window::GapLoad>,
    /// The turn whose stop the owner sent here, by its request: Stop says
    /// Stopping until that turn is no longer the one at work.
    stopping: Signal<Option<Uuid>>,
}

thread_local! {
    static ROOMS: Scopes<Uuid, Rc<Room>> = Scopes::new("This chat is closed.");
}

/// `bot`'s open chat.
pub(crate) fn room(bot: Uuid) -> Result<Rc<Room>, String> {
    Ok(Rc::clone(&**ROOMS.get(&bot)?))
}

/// The chat `lease` holds and the page's owner for what it reads, while
/// that lease is open.
pub(crate) fn leased(lease: Lease) -> Result<(Rc<Room>, Owner), String> {
    let lent = ROOMS.leased(lease)?;
    Ok((Rc::clone(&**lent), lent.page()))
}

/// The chat `lease` holds and the page's owner, for a screen that reads
/// the chat itself (a computer's take-over request).
pub(crate) fn leased_chat(lease: Lease) -> Result<(Signal<Chat>, Owner), String> {
    let (room, page) = leased(lease)?;
    Ok((room.chat, page))
}

/// Whether `room` is still `bot`'s open chat, not closed or replaced.
fn is_open(bot: Uuid, room: &Room) -> bool {
    ROOMS
        .get(&bot)
        .is_ok_and(|open| std::ptr::eq(Rc::as_ptr(&**open), room))
}

impl Room {
    /// The bot it is the chat of.
    pub(crate) fn bot(&self) -> Uuid {
        self.bot
    }

    /// The ask of the chat whose card key is `key`.
    fn ask(&self, key: AskKey) -> Result<Ask, String> {
        self.chat
            .with_untracked(|c| {
                c.conversation().and_then(|conversation| {
                    conversation::asks(conversation)
                        .into_iter()
                        .find(|ask| ask.key() == key)
                })
            })
            .ok_or_else(|| "This card was settled meanwhile.".to_owned())
    }

    /// The first row of the loaded chat that `pick` takes.
    fn find_row<T>(&self, pick: impl FnMut(Row) -> Option<T>) -> Option<T> {
        self.chat.with_untracked(|c| {
            c.conversation().and_then(|conversation| {
                conversation::rows(conversation).into_iter().find_map(pick)
            })
        })
    }

    /// The request retrying attempt `attempt` of `turn`.
    fn retry_request(&self, turn: Uuid, attempt: i64) -> RetryRequest {
        self.retries
            .get_or_make(self.owner, (turn, attempt), || signal(Request::Idle))
    }
}

/// `bot`'s open chat and the owner it lives under, for the screens built
/// on it (`crate::screens`).
pub(crate) fn chat(bot: Uuid) -> Result<(Owner, Signal<Chat>), String> {
    let room = room(bot)?;
    Ok((room.owner, room.chat))
}

/// Opens `bot`'s chat, or shares it when it is open; the page's lease.
/// The chat keeps its bot read while it is open.
pub fn open(bot: Uuid) -> Result<Lease, String> {
    open_with(bot, Policy::WhileOpen)
}

/// Opens `bot`'s chat read by sight: a reply is read once its end shows
/// (`Room::seeing`). A chat open already reads by sight from now on.
pub fn open_read_when_seen(bot: Uuid) -> Result<Lease, String> {
    let lease = open_with(bot, Policy::WhenSeen)?;
    room(bot)?.read_when_seen();
    Ok(lease)
}

fn open_with(bot: Uuid, policy: Policy) -> Result<Lease, String> {
    if ROOMS.get(&bot).is_err() {
        session::current()?;
    }
    ROOMS.open(bot, || {
        let chat = session::open_chat(bot);
        let reading = signal(Reading::of(policy, reading::unread_since(bot)));
        keep_read(bot, chat, reading);
        prune_confirmed(bot, chat);
        resolve_on_reconnect(bot);
        Ok(Rc::new(Room {
            bot,
            owner: Owner::current(),
            chat,
            outbox: signal(Request::Idle),
            answers: signal(Request::Idle),
            pending: signal(Vec::new()),
            removed: signal(None),
            attach_notice: signal(None),
            quotes: signal(Vec::new()),
            retries: Keyed::default(),
            cards: Keyed::default(),
            reading,
            unfolded: signal(Default::default()),
            gap: signal(Default::default()),
            stopping: signal(None),
        }))
        .inspect(|room| reading::keep_read_when_seen(room))
    })
}

/// Closes the page's `lease`; the last closes the chat. A lease closed
/// already, or from before a switch of servers, closes nothing.
pub fn close(lease: Lease) {
    ROOMS.release(lease);
}

/// Closes every chat, as a switch of servers does.
pub fn close_all() {
    turns::forget_reactions();
    reading::forget();
    warm::forget();
    ROOMS.close_all();
}

/// Drops the bot's unconfirmed sends as its conversation gains them.
fn prune_confirmed(bot: Uuid, chat: Signal<Chat>) {
    effect(move || {
        chat.with(|c| {
            if let Some(conversation) = c.conversation() {
                untracked(|| sends::prune(bot, conversation));
            }
        });
    });
}

/// Looks up the bot's sends whose outcome is unknown each time the live
/// connection is back, and once when its chat opens live.
fn resolve_on_reconnect(bot: Uuid) {
    effect(move || {
        if session::live_state().get() == session::LiveState::Live {
            untracked(|| sends::resolve(bot));
        }
    });
}

/// Marks the bot read through its newest reply while its loaded chat is
/// open and read while open. Repeating a read is harmless, so a newer
/// position simply sends again.
fn keep_read(bot: Uuid, chat: Signal<Chat>, reading: Signal<Reading>) {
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
        if reading.get() != Reading::WhileOpen {
            return;
        }
        let Some(position) = unread_through.get().filter(|_| loaded.get()) else {
            return;
        };
        let Ok(server) = session::current() else {
            return;
        };
        let client = server.client.clone();
        spawn(async move {
            // The bots channel brings the updated read state.
            let _ = client.read(bot, ReadCommand::Through { position }).await;
        });
    });
}
