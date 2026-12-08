//! What TSX imports from `else-native`: the saved servers, the connected
//! server's state as accessors, and the calls that change them. The state
//! stays in Rust ([`crate::session`]), so Rust and TSX screens read the
//! same signals.

use chrono::Utc;
use nsh_core::prelude::*;

use crate::bots::{BotRow, Status};
use crate::server::Profile;
use crate::session::{self, Link, LiveState};

/// The servers saved on this device.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Servers {
    /// Their origins, in the order they were added.
    pub origins: Vec<String>,
    /// The one in use, if any.
    pub active: Option<String>,
}

/// The server in use and its live connection.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct LinkState {
    /// The connected server's origin; none before one is added.
    pub origin: Option<String>,
    /// `"connecting"`, `"live"`, `"offline"` or `"unauthorized"`.
    pub live: String,
    /// Why it is offline.
    pub problem: Option<String>,
}

/// One bot as the bot list shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BotItem {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// The line under its name: what it waits for, "Working…", a problem or
    /// its newest reply.
    pub subtitle: String,
    /// It waits on the owner.
    pub needs_you: bool,
    /// It is replying.
    pub working: bool,
    /// Its newest reply is unread (never for a muted bot).
    pub unread: bool,
    /// The owner muted it.
    pub muted: bool,
    /// When its newest message came, as the list labels it ("09:41",
    /// "Yesterday"); empty before its first.
    pub time: String,
    /// Its avatar's shape, as the server names it (`"star"`).
    pub avatar_shape: String,
    /// Its avatar's color, as the server names it (`"blue"`).
    pub avatar_color: String,
}

impl BotItem {
    fn of(row: &BotRow) -> Self {
        Self {
            id: row.id.to_string(),
            name: row.name.clone(),
            subtitle: row.subtitle(),
            needs_you: row.needs_you(),
            working: row.status == Status::Working,
            unread: row.unread,
            muted: row.muted,
            time: row
                .last_message_at
                .map(|at| crate::bots::time_label(at, Utc::now()))
                .unwrap_or_default(),
            avatar_shape: wire_name(&row.avatar.shape),
            avatar_color: wire_name(&row.avatar.color),
        }
    }
}

/// How the server spells a unit enum such as an avatar's shape.
fn wire_name(value: &impl serde::Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

/// The connection to an else.bot server: saved servers, the live
/// connection, and the bot list. The server in use keeps its live
/// connection until another one is used or it is removed.
#[module]
pub struct Session;

#[module]
impl Session {
    /// The servers saved on this device.
    pub fn servers(cx: &mut ModuleCx) -> Servers {
        let _ = cx;
        let saved = Profile::list();
        Servers {
            origins: saved.origins,
            active: saved.active,
        }
    }

    /// Opens the saved server in use at launch; whether one was saved.
    pub fn resume(cx: &mut ModuleCx) -> Result<bool, String> {
        let _ = cx;
        match Profile::load() {
            Some(profile) => session::resume(profile).map(|()| true),
            None => Ok(false),
        }
    }

    /// Checks an address and owner key against the server without saving
    /// anything; rejects with what is wrong. Then `useServer` saves it.
    pub async fn check_server(address: String, key: String) -> Result<(), String> {
        session::check_server(&address, &key).await.map(drop)
    }

    /// Saves a server `checkServer` accepted and switches to it; its live
    /// connection starts, and the previous server's ends.
    pub fn use_server(address: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        session::connect(Profile::parse(&address, &key)?)
    }

    /// Switches to another saved server.
    pub fn switch_to(origin: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        session::switch(&origin)
    }

    /// Removes the server in use and its key, then opens the next saved
    /// server, if any; the removed server's origin. Delete what the app
    /// kept for the server first.
    pub fn disconnect(cx: &mut ModuleCx) -> Result<String, String> {
        let _ = cx;
        connected()?;
        Ok(session::disconnect())
    }

    /// Loads the bot list again.
    pub fn refresh(cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        connected()?;
        drop(session::refresh_bots());
        Ok(())
    }

    /// The server in use and its live connection, live.
    pub fn link(cx: &mut ModuleCx) -> Memo<LinkState> {
        let _ = cx;
        computed(|| {
            let origin = match session::link().get() {
                Link::Connected(server) => Some(server.profile.origin.as_str().to_owned()),
                Link::None => None,
            };
            let (live, problem) = match session::live_state().get() {
                LiveState::Connecting => ("connecting", None),
                LiveState::Live => ("live", None),
                LiveState::Offline(reason) => ("offline", Some(reason)),
                LiveState::Unauthorized => ("unauthorized", None),
            };
            LinkState {
                origin,
                live: live.to_owned(),
                problem,
            }
        })
    }

    /// The bots in the server's order, live; a bot being deleted is left
    /// out.
    pub fn bots(cx: &mut ModuleCx) -> Memo<Vec<BotItem>> {
        let _ = cx;
        computed(|| {
            session::bots().with(|bots| {
                bots.list
                    .iter()
                    .filter(|bot| bot.is_active())
                    .map(|bot| BotItem::of(&BotRow::of(bot)))
                    .collect()
            })
        })
    }
}

fn connected() -> Result<(), String> {
    match session::link().get_untracked() {
        Link::Connected(_) => Ok(()),
        Link::None => Err("No server is connected.".into()),
    }
}
