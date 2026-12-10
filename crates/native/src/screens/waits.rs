//! What a bot waits on, docked above the composer: background jobs on MCP
//! servers, its computer or the owner's machine, and tasks it handed to other bots. Each can be
//! stopped on its own; the turn's update removes it.

use std::cell::RefCell;
use std::collections::HashMap;

use else_client::model::Wait;
use else_client::request::Request;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::ids::parse_id;
use crate::scopes::Lease;
use crate::session::{self, Chat};

/// The tray's title: "<name> is waiting on <what>", while it waits.
pub fn header(chat: &Chat, name: &str) -> Option<String> {
    let conversation = chat.conversation()?;
    let waits = conversation.waiting_on();
    (!waits.is_empty()).then(|| format!("{name} is waiting on {}", Wait::summary(&waits)))
}

/// One wait as the tray shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WaitItem {
    /// What `stop` takes.
    pub id: String,
    /// What it is.
    pub title: String,
    /// Where it is, when known.
    pub status: Option<String>,
    /// The last lines its job printed.
    pub output: Option<String>,
    /// The owner can still stop it.
    pub stoppable: bool,
    /// Its stop is under way.
    pub stopping: bool,
    /// Why its stop failed.
    pub problem: Option<String>,
}

/// The tray above the composer.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WaitTray {
    /// "<name> is waiting on …"; none hides the tray.
    pub header: Option<String>,
    /// Its waits, oldest first.
    pub waits: Vec<WaitItem>,
}

/// Each wait's stop, by wait.
type Requests = Signal<HashMap<Uuid, Signal<Request<Uuid>>>>;

/// The stops asked of an open chat, under that chat's owner.
struct Stops {
    owner: Owner,
    requests: Requests,
}

thread_local! {
    static STOPS: RefCell<HashMap<Uuid, Stops>> = RefCell::default();
}

/// The stops of `bot`'s open chat, made again for a chat opened anew.
fn stops(bot: Uuid) -> Result<(Owner, Signal<Chat>, Requests), String> {
    let (owner, chat) = crate::room::chat(bot)?;
    let requests = STOPS.with(|stops| {
        let mut stops = stops.borrow_mut();
        match stops.get(&bot) {
            Some(kept) if kept.owner == owner => kept.requests,
            _ => {
                let requests = owner.run(|| signal(HashMap::new()));
                stops.insert(bot, Stops { owner, requests });
                requests
            }
        }
    });
    Ok((owner, chat, requests))
}

/// The tray of what an open chat's bot waits on.
#[module]
pub struct Waits;

#[module]
impl Waits {
    /// The tray of the chat `lease` holds (`Chats.open`), live; `name`
    /// names the bot until the list has it.
    pub fn tray(lease: Lease, name: String, _cx: &mut ModuleCx) -> Result<Memo<WaitTray>, String> {
        let (room, page) = crate::room::leased(lease)?;
        let bot = room.bot();
        let (_, chat, requests) = stops(bot)?;
        Ok(page.run(move || {
            computed(move || {
                // Follows a rename.
                let name = session::bots().with(|b| {
                    b.list
                        .iter()
                        .find(|it| it.id == bot)
                        .map_or_else(|| name.clone(), |it| it.name.clone())
                });
                let requests = requests.get();
                chat.with(|chat| WaitTray {
                    header: header(chat, &name),
                    waits: chat
                        .conversation()
                        .map(|conversation| {
                            conversation
                                .waiting_on()
                                .iter()
                                .map(|wait| {
                                    let request = requests
                                        .get(&wait.id())
                                        .and_then(|r| r.try_get())
                                        .unwrap_or(Request::Idle);
                                    WaitItem {
                                        id: wait.id().to_string(),
                                        title: wait.title(),
                                        status: wait.status(),
                                        output: wait.output().map(str::to_owned),
                                        stoppable: wait.stoppable(),
                                        stopping: request.busy(),
                                        problem: super::problem(&request),
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
            })
        }))
    }

    /// Stops wait `wait` of `bot`'s open chat; a stop whose answer was
    /// lost is sent again.
    pub fn stop(bot: String, wait: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let wait = Uuid::parse_str(&wait).map_err(|_| format!("{wait} is not a wait id."))?;
        let (owner, _, requests) = stops(bot)?;
        let client = session::current()?.client.clone();
        let request = match requests.with_untracked(|r| r.get(&wait).copied()) {
            Some(request) => request,
            None => {
                let made = owner.run(|| signal(Request::Idle));
                requests.update(|r| {
                    r.insert(wait, made);
                });
                made
            }
        };
        owner.run(|| {
            session::submit(
                request,
                wait,
                move |wait| async move {
                    match client.cancel_wait(bot, wait).await {
                        // It ended first; its update says how.
                        Err(err) if err.code() == Some("wait_ended") => Ok(()),
                        result => result,
                    }
                },
                // Read the chat again: the live update that removes the row
                // may not come (a proxy can serve HTTP while it blocks
                // WebSockets).
                move |()| {
                    // Ready again: a snapshot read before the server stopped it
                    // may still list it, and Stop must not stay disabled.
                    request.try_set(Request::Idle);
                    session::reload_chat(bot);
                },
            );
        });
        Ok(())
    }
}
