//! One bot's open data while a page of it shows (its details, rules,
//! routines): its chat's room, its model and rules as loaded, and the
//! requests its pages make (mute, delete, restores, routine changes).
//! Pages of one bot share it, each with a lease of its own
//! ([`crate::scopes`]); it keeps the bot's chat open for its lists.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use else_client::request::Request;
use else_wire::rules::RulesFile;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::model::{self, ProfileInfo};
use super::routine::Change;
use crate::scopes::{Lease, Lent, Registry, Scope, Scopes};
use crate::session::{self, Chat};

/// Requests by what they act on.
type Requests<K, Op> = RefCell<HashMap<K, Signal<Request<Op>>>>;

/// A bot's open data. Each state handed to TSX is a memo made per call
/// under the owner of the lease that asked, so it goes when that page
/// closes, not when the last page of the bot does.
pub struct OpenBot {
    pub bot: Uuid,
    /// The room's owner, live until every room closes (a server switch).
    room: Owner,
    chat: Signal<Chat>,
    /// The details page is the top of the stack: coming back reads the
    /// model and rules again.
    pub on_top: Signal<bool>,
    pub model: Resource<ProfileInfo, String>,
    pub rules: Resource<RulesFile, String>,
    pub mute: Signal<Request<bool>>,
    pub delete: Signal<Request<()>>,
    restores: Requests<i64, (i64, i64)>,
    changes: Requests<Uuid, Change>,
}

thread_local! {
    static OPEN: Scopes<Uuid, OpenBot> = Scopes::new("These details are closed.");
}

/// `bot`'s open data, while a page of it shows.
pub fn get(bot: Uuid) -> Result<Rc<Scope<OpenBot>>, String> {
    OPEN.get(&bot)
}

/// The open data `lease` holds, with the page's owner for what it reads,
/// while that lease is open.
pub fn leased(lease: Lease) -> Result<Lent<OpenBot>, String> {
    OPEN.leased(lease)
}

/// Opens `bot`'s data, which keeps its chat open, or shares it when it is
/// open; the page's lease.
pub fn open(bot: Uuid) -> Result<Lease, String> {
    OPEN.open(bot, || {
        // One lease on the chat for as long as the data is open; closed
        // with it, or nothing once a server switch closed the chat first.
        let room_lease = crate::room::open(bot)?;
        cleanup(move || crate::room::close(room_lease));
        let (room, chat) = crate::room::chat(bot)?;
        Ok(OpenBot::new(bot, room, chat))
    })
}

/// Closes the page's `lease`; the last closes the bot's data. A lease
/// closed already, or from before a switch of servers, closes nothing.
pub fn close(lease: Lease) {
    OPEN.release(lease);
}

/// Closes every bot's data, as a switch of servers does. Their TSX pages
/// close with the old server's screens; a late `close` then finds nothing.
pub fn close_all() {
    OPEN.close_all();
}

impl OpenBot {
    fn new(bot: Uuid, room: Owner, chat: Signal<Chat>) -> Self {
        let on_top = signal(true);
        let live = move || room.is_live();
        // Reconnecting reads again. The first read does not wait for
        // the socket: a proxy may serve HTTP while it blocks WebSockets.
        let reachable = computed(move || {
            !matches!(
                session::live_state().get(),
                session::LiveState::Offline(_) | session::LiveState::Unauthorized
            )
        });
        // The model is read again after each bot.updated: the bot may
        // have changed its own model.
        let updates = computed(move || {
            if live() {
                chat.with(|c| c.conversation().map_or(0, |c| c.bot_updates()))
            } else {
                0
            }
        });
        let model = resource(
            move || on_top.get().then(|| (updates.get(), reachable.get())),
            move |_, _| async move {
                let server = session::current()?;
                model::load_profile(server.client.clone(), bot)
                    .await
                    .map_err(session::redact_keys)
            },
        );
        // The rules are read again whenever the bot saves a new
        // version, also while the Rules page shows them.
        let version = computed(move || {
            live()
                .then(|| chat.with(|c| c.conversation().and_then(|c| c.extras().rules_version)))
                .flatten()
        });
        let rules = resource(
            move || Some((version.get(), on_top.get(), reachable.get())),
            move |_, _| async move {
                let server = session::current()?;
                server
                    .client
                    .clone()
                    .rules(bot)
                    .await
                    // The first read of a bot's rules counts as seen.
                    .inspect(|file| crate::layout::rules_read(bot, file.version))
                    .map_err(|err| session::redact_keys(err.to_string()))
            },
        );
        OpenBot {
            bot,
            room,
            chat,
            on_top,
            model,
            rules,
            mute: signal(Request::Idle),
            delete: signal(Request::Idle),
            restores: RefCell::default(),
            changes: RefCell::default(),
        }
    }

    /// `f` of the open chat; none once its room has closed.
    pub fn chat<R>(&self, f: impl FnOnce(&Chat) -> R) -> Option<R> {
        self.room.is_live().then(|| self.chat.with(f))
    }
}

impl Scope<OpenBot> {
    fn request<K: Hash + Eq, Op: Clone + PartialEq + 'static>(
        &self,
        map: &Requests<K, Op>,
        key: K,
    ) -> Signal<Request<Op>> {
        *map.borrow_mut()
            .entry(key)
            .or_insert_with(|| self.owner().run(|| signal(Request::Idle)))
    }

    /// The restore of rules version `version`.
    pub fn restore(&self, version: i64) -> Signal<Request<(i64, i64)>> {
        self.request(&self.restores, version)
    }

    /// The change of routine `id`.
    pub fn change(&self, id: Uuid) -> Signal<Request<Change>> {
        self.request(&self.changes, id)
    }
}
