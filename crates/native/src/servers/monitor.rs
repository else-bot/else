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
    /// The version it runs, from its last answer; `None` from a server
    /// too old to say.
    pub version: Option<String>,
    /// Its turns and commands running, from its last answer; `None` while
    /// it does not answer.
    pub working: Option<u64>,
    /// When it last answered.
    pub seen: Option<chrono::DateTime<chrono::Utc>>,
}

impl Observation {
    /// Applies a check. A failed check keeps the last list and its
    /// attention; the rail dims them as stale.
    pub fn record(&mut self, result: Result<Observed, Health>) {
        match result {
            Ok(observed) => {
                self.health = Health::Online;
                self.server = observed.server;
                self.version = observed.version;
                self.working = observed.working;
                self.seen = Some(chrono::Utc::now());
                if let Some(list) = observed.list {
                    self.listed(list);
                }
            }
            Err(health) => {
                self.health = health;
                self.working = None;
            }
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
    pub version: Option<String>,
    pub working: Option<u64>,
    /// `None` when the bot list failed while the server answered.
    pub list: Option<BotList>,
}

/// Checks `client`'s server: its capabilities, readiness, version and
/// running work, and bot list, together.
async fn observe(client: &Arc<Client>) -> Result<Observed, Health> {
    let (caps, ready, report, list) = tokio::join!(
        client.clone().capabilities(),
        client.clone().ready(),
        client.clone().update_report(),
        client.clone().bots()
    );
    let caps = caps.map_err(|err| match err {
        ClientError::Unauthorized => Health::Unauthorized,
        other => Health::Offline(other.to_string()),
    })?;
    if caps.api_version.as_deref().is_some_and(|v| v != "v1") {
        return Err(Health::Incompatible);
    }
    if let Err(err) = ready {
        return Err(Health::Offline(format!(
            "Server readiness check failed. {err}"
        )));
    }
    let (version, working) = match report {
        Ok(report) if report.version.is_some() => (
            report.version,
            Some(report.active_turns.saturating_add(report.running_commands)),
        ),
        _ => (None, None),
    };
    Ok(Observed {
        server: caps.server,
        version,
        working,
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
            version: Some("0.0.24".into()),
            working: Some(3),
            list: Some(list(true)),
        }));
        assert_eq!(
            (state.health.clone(), unread(&state)),
            (Health::Online, Some(2))
        );
        assert_eq!(
            (state.version.as_deref(), state.working),
            (Some("0.0.24"), Some(3))
        );
        let seen = state.seen.expect("an answer is when it was last seen");
        // The server answered but its list failed: the list stays.
        state.record(Ok(Observed {
            server: None,
            version: Some("0.0.24".into()),
            working: Some(3),
            list: None,
        }));
        assert_eq!(unread(&state), Some(2));
        state.record(Err(Health::Offline("connection refused".into())));
        assert_eq!(state.health, Health::Offline("connection refused".into()));
        assert_eq!(unread(&state), Some(2));
        // Offline: its version and when it was last seen stay; its work
        // is unknown.
        assert_eq!(state.version.as_deref(), Some("0.0.24"));
        assert_eq!(state.working, None);
        assert!(state.seen.is_some_and(|at| at >= seen));
        assert_eq!(state.list.as_ref().map(|l| l.list.len()), Some(1));
        state.record(Err(Health::Unauthorized));
        assert_eq!(state.health, Health::Unauthorized);
        state.record(Ok(Observed {
            server: Some(ServerInfo {
                name: Some("Studio".into()),
                icon: Default::default(),
            }),
            version: None,
            working: None,
            list: None,
        }));
        assert_eq!(state.health, Health::Online);
        assert_eq!(state.server.and_then(|s| s.name).as_deref(), Some("Studio"));
    }

    use else_client::origin::{Origin, OwnerToken};
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio::io::AsyncWriteExt as _;
    use tokio_tungstenite::tungstenite::Message;

    /// A hang guard: each step settles long before it.
    async fn within<T>(step: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(20), step)
            .await
            .expect("the monitor settles")
    }

    /// A server that refuses every check (503) and keeps each live
    /// connection open: it hands over a sender for the connection's
    /// messages as it opens, and says when it closed.
    async fn serve() -> (
        Arc<Client>,
        mpsc::UnboundedReceiver<mpsc::UnboundedSender<String>>,
        mpsc::UnboundedReceiver<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Origin::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let (opened_tx, opened) = mpsc::unbounded_channel();
        let (closed_tx, closed) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let Ok((mut tcp, _)) = listener.accept().await else {
                    return;
                };
                let (opened_tx, closed_tx) = (opened_tx.clone(), closed_tx.clone());
                tokio::spawn(async move {
                    let mut head = vec![0u8; 4096];
                    let head = loop {
                        let n = tcp.peek(&mut head).await.unwrap_or(0);
                        let text = String::from_utf8_lossy(&head[..n]).to_ascii_lowercase();
                        if n == 0 || text.contains("\r\n\r\n") {
                            break text;
                        }
                        tokio::task::yield_now().await;
                    };
                    if !head.contains("upgrade: websocket") {
                        let _ = tcp
                            .write_all(
                                b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\
                                  connection: close\r\n\r\n",
                            )
                            .await;
                        return;
                    }
                    let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else {
                        return;
                    };
                    let (push, mut pushed) = mpsc::unbounded_channel::<String>();
                    if opened_tx.send(push).is_err() {
                        return;
                    }
                    loop {
                        tokio::select! {
                            text = pushed.recv() => match text {
                                Some(text) => if ws.send(Message::Text(text.into())).await.is_err() {
                                    break;
                                },
                                None => break,
                            },
                            incoming = ws.next() => if !matches!(incoming, Some(Ok(_))) {
                                break;
                            },
                        }
                    }
                    let _ = closed_tx.send(());
                });
            }
        });
        let token = OwnerToken::parse(&"T".repeat(43)).unwrap();
        let client = Client::new(origin, &token, tokio::runtime::Handle::current()).unwrap();
        (Arc::new(client), opened, closed)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_background_monitor_follows_bots_until_it_comes_to_the_foreground_or_its_handle_drops()
     {
        let (client, mut opened, mut closed) = serve().await;
        let (handle, mut snapshots) = start(client, false);
        // In the background: a live connection whose bot lists it keeps.
        let push = within(opened.recv()).await.unwrap();
        let bots = json!({"channel": "bots", "data": serde_json::to_value(list(true)).unwrap()});
        push.send(bots.to_string()).unwrap();
        within(snapshots.wait_for(|state| unread(state) == Some(2)))
            .await
            .unwrap();
        // In the foreground the session follows it: the connection ends.
        handle.set_foreground(true);
        within(closed.recv()).await.unwrap();
        // Back in the background: a new one.
        handle.set_foreground(false);
        let _push = within(opened.recv()).await.unwrap();
        // Dropping the handle ends the monitor, its connection and its
        // snapshots.
        drop(handle);
        within(closed.recv()).await.unwrap();
        within(async { while snapshots.changed().await.is_ok() {} }).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_monitor_of_the_server_in_use_opens_no_live_connection() {
        let (client, mut opened, _closed) = serve().await;
        let (handle, mut snapshots) = start(client, true);
        // Its first check (refused) comes; no live connection does.
        within(snapshots.wait_for(|state| matches!(state.health, Health::Offline(_))))
            .await
            .unwrap();
        let none = tokio::time::timeout(Duration::from_millis(300), opened.recv()).await;
        assert!(
            none.is_err(),
            "the server in use has the session's connection"
        );
        drop(handle);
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
