//! An open chat for TSX screens: the conversation the session loads and
//! follows, the composer's message, its files and the reply it quotes,
//! reactions and retries. Everything stays in Rust under the room's own
//! owner; TSX reads it as one `ChatState` and calls the room's actions.
//!
//! A room is opened per bot and counted: two pages of one bot share it, and
//! it closes with the last. Switching servers closes every room.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;

use else_client::api::ReadCommand;
use else_client::request::Request;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::conversation::{self, Ask, AskKey, Row};
use crate::session::{self, Chat};

mod cards;
mod composer;
mod turns;
mod view;
pub use cards::{AskItem, SkillFiles};
pub use composer::{attach, edited, remove_file, reply_to, retry_upload, send};
pub use turns::{load_older, local_file, react, retry, stop};
pub use view::{ChatState, FileItem, state};

use composer::{Outgoing, Pending, Quote};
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
    /// Pages of this bot open now; the room closes with the last.
    open: Cell<u32>,
    owner: Owner,
    chat: Signal<Chat>,
    outbox: Signal<Request<Outgoing>>,
    pending: Signal<Vec<Pending>>,
    attach_notice: Signal<Option<String>>,
    quote: Signal<Option<Quote>>,
    /// Retries of failed turns, by turn and the attempt that failed.
    retries: Keyed<(Uuid, i64), RetryRequest>,
    /// Each card's state, by the card's key.
    cards: Keyed<AskKey, cards::CardState>,
}

thread_local! {
    static ROOMS: RefCell<HashMap<Uuid, std::rc::Rc<Room>>> = RefCell::default();
}

pub(crate) fn room(bot: Uuid) -> Result<std::rc::Rc<Room>, String> {
    ROOMS
        .with(|rooms| rooms.borrow().get(&bot).cloned())
        .ok_or_else(|| "This chat is closed.".to_owned())
}

impl Room {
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

/// Opens `bot`'s chat, or counts one more page of it.
pub fn open(bot: Uuid) -> Result<(), String> {
    if let Ok(room) = room(bot) {
        room.open.set(room.open.get() + 1);
        return Ok(());
    }
    session::current()?;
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
                retries: Keyed::default(),
                cards: Keyed::default(),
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
    turns::forget_reactions();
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
