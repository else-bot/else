//! Each saved server's health, checked in the background every 30 seconds
//! or on request, and its bot list, kept live from its `bots` channel while
//! the server is in the background. The server in use has its own live
//! connection ([`crate::session`]), so its monitor only checks it: one live
//! connection per server, never two.
//!
//! A monitor runs on the network runtime and owns its state; the engine
//! thread reads snapshots of it through a `watch` channel, and asks for a
//! check or a move to the foreground through bounded channels. Dropping a
//! monitor's [`Handle`] ends it.

use std::sync::Arc;
use std::time::Duration;

use else_client::api::{Client, ClientError, Live, LiveEvent};
use else_wire::bots::BotList;
use else_wire::settings::ServerInfo;
use tokio::sync::{mpsc, watch};

use super::attention::Attention;

/// How often a monitor checks its server.
pub const INTERVAL: Duration = Duration::from_secs(30);

/// A saved server's health, as its last check found it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Health {
    /// Not checked yet.
    #[default]
    Checking,
    Online,
    /// It did not answer, or answered with an error: why.
    Offline(String),
    /// It rejected the saved owner key.
    Unauthorized,
    /// It speaks an API this app does not.
    Incompatible,
}

/// What the rail knows of a saved server.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Observation {
    pub health: Health,
    /// The name and icon the server keeps for every desktop, from its last
    /// answer; `None` from a server too old to keep them.
    pub server: Option<ServerInfo>,
    /// The last bot list that loaded, kept while the server is offline or
    /// its list fails, so a switch shows it at once.
    pub list: Option<crate::session::Bots>,
    /// What its bots want from the owner, from that list.
    pub attention: Option<Attention>,
}

impl Observation {
    /// Applies a check. A failed check keeps the last list and its
    /// attention; the rail dims them as stale.
    pub fn record(&mut self, result: Result<Observed, Health>) {
        match result {
            Ok(observed) => {
                self.health = Health::Online;
                self.server = observed.server;
                if let Some(list) = observed.list {
                    self.listed(list);
                }
            }
            Err(health) => self.health = health,
        }
    }

    /// A newer bot list: a `bots` channel update, so a read or a settled
    /// request on another client shows without waiting for the next check.
    pub fn listed(&mut self, list: BotList) {
        self.attention = Some(Attention::of(&list.bots, |bot| {
            crate::bots::BotRow::of(bot).unread
        }));
        self.list = Some(crate::session::Bots::of(list));
    }
}

/// What one check of a server found.
#[derive(Debug, Clone)]
pub struct Observed {
    pub server: Option<ServerInfo>,
    /// `None` when the bot list failed while the server answered.
    pub list: Option<BotList>,
}

/// Checks `client`'s server: its capabilities and bot list, together.
async fn observe(client: &Arc<Client>) -> Result<Observed, Health> {
    let (caps, list) = tokio::join!(client.clone().capabilities(), client.clone().bots());
    let caps = caps.map_err(|err| match err {
        ClientError::Unauthorized => Health::Unauthorized,
        other => Health::Offline(other.to_string()),
    })?;
    if caps.api_version.as_deref().is_some_and(|v| v != "v1") {
        return Err(Health::Incompatible);
    }
    Ok(Observed {
        server: caps.server,
        list: list.ok(),
    })
}

/// A background monitor's live connection.
enum Feed {
    /// The server is in use: the session follows it instead.
    Foreground,
    Following(Live),
    /// The live connection ended; polling carries on until the server goes
    /// to the background again.
    Ended,
}

impl Feed {
    async fn next(&mut self) -> Option<LiveEvent> {
        match self {
            Self::Following(live) => live.events.recv().await,
            Self::Foreground | Self::Ended => std::future::pending().await,
        }
    }
}

/// The engine thread's end of a monitor.
pub struct Handle {
    recheck: mpsc::Sender<()>,
    foreground: watch::Sender<bool>,
}

impl Handle {
    /// Checks again now instead of at the next interval. A check already
    /// asked for covers this one.
    pub fn recheck(&self) {
        let _ = self.recheck.try_send(());
    }

    /// Moves the server to the foreground (in use) or the background.
    pub fn set_foreground(&self, foreground: bool) {
        self.foreground.send_if_modified(|now| {
            let changed = *now != foreground;
            *now = foreground;
            changed
        });
    }
}

/// Starts monitoring `client`'s server; its snapshots arrive on the
/// receiver until the handle is dropped.
pub fn start(client: Arc<Client>, foreground: bool) -> (Handle, watch::Receiver<Observation>) {
    let (recheck, requests) = mpsc::channel(1);
    let (foreground_tx, foreground_rx) = watch::channel(foreground);
    let (states, snapshots) = watch::channel(Observation::default());
    client
        .runtime()
        .clone()
        .spawn(run(client, requests, foreground_rx, states));
    (
        Handle {
            recheck,
            foreground: foreground_tx,
        },
        snapshots,
    )
}

async fn run(
    client: Arc<Client>,
    mut requests: mpsc::Receiver<()>,
    mut foreground: watch::Receiver<bool>,
    states: watch::Sender<Observation>,
) {
    let follow = |foreground: bool| {
        if foreground {
            Feed::Foreground
        } else {
            Feed::Following(client.clone().live())
        }
    };
    let mut feed = follow(*foreground.borrow_and_update());
    let mut timer = tokio::time::interval(INTERVAL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = states.closed() => break,
            request = requests.recv() => if request.is_none() { break },
            _ = timer.tick() => {}
            changed = foreground.changed() => {
                if changed.is_err() {
                    break;
                }
                feed = follow(*foreground.borrow_and_update());
                continue;
            }
            event = feed.next() => {
                match event {
                    Some(LiveEvent::Bots(list)) => states.send_modify(|state| state.listed(list)),
                    Some(_) => {}
                    None => feed = Feed::Ended,
                }
                continue;
            }
        }
        let result = tokio::select! {
            _ = states.closed() => break,
            result = observe(&client) => result,
        };
        states.send_modify(|state| state.record(result));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(unread: bool) -> BotList {
        serde_json::from_value(json!({
            "default_bot_id": null,
            "bots": [{
                "id": uuid::Uuid::nil(),
                "name": "Writer",
                "read_state": {
                    "latest": null,
                    "read_through": {"item_seq": 0, "text_bytes": 0},
                    "marked_unread": unread,
                    "unread": unread,
                    "unread_replies": if unread { json!(2) } else { json!(null) },
                },
            }],
        }))
        .unwrap()
    }

    fn unread(state: &Observation) -> Option<u32> {
        state.attention.as_ref().map(|a| a.unread)
    }

    #[test]
    fn a_failed_check_keeps_the_last_list_and_a_later_one_comes_back_online() {
        let mut state = Observation::default();
        assert_eq!(state.health, Health::Checking);
        state.record(Ok(Observed {
            server: None,
            list: Some(list(true)),
        }));
        assert_eq!(
            (state.health.clone(), unread(&state)),
            (Health::Online, Some(2))
        );
        // The server answered but its list failed: the list stays.
        state.record(Ok(Observed {
            server: None,
            list: None,
        }));
        assert_eq!(unread(&state), Some(2));
        state.record(Err(Health::Offline("connection refused".into())));
        assert_eq!(state.health, Health::Offline("connection refused".into()));
        assert_eq!(unread(&state), Some(2));
        assert_eq!(state.list.as_ref().map(|l| l.list.len()), Some(1));
        state.record(Err(Health::Unauthorized));
        assert_eq!(state.health, Health::Unauthorized);
        state.record(Ok(Observed {
            server: Some(ServerInfo {
                name: Some("Studio".into()),
                icon: Default::default(),
            }),
            list: None,
        }));
        assert_eq!(state.health, Health::Online);
        assert_eq!(state.server.and_then(|s| s.name).as_deref(), Some("Studio"));
    }

    #[test]
    fn a_bots_update_clears_what_another_client_read() {
        let mut state = Observation::default();
        state.listed(list(true));
        assert_eq!(unread(&state), Some(2));
        state.listed(list(false));
        assert_eq!(unread(&state), Some(0));
    }
}
