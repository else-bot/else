//! System notifications on Linux, where NSH 0.8.1 posts none: sent over
//! the session bus to `org.freedesktop.Notifications`, naming the installed
//! desktop entry (`else-bot`) so notification centres draw the app's icon.
//! A notification posted again under its tag replaces the one showing, and
//! a click reports its tag. On macOS NSH's `Notifications` does all this.

#[cfg(any(target_os = "linux", test))]
use std::collections::HashMap;

/// The installed desktop entry, and the app's name in the notification.
#[cfg(target_os = "linux")]
pub const APP_ID: &str = "else-bot";
#[cfg(target_os = "linux")]
pub const APP_NAME: &str = "else.bot";

/// What the notification server shows for each tag: its ID, and where on
/// the connection the post that got it was answered. Posting a tag again
/// replaces that notification instead of adding another.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug)]
pub struct Showing<At> {
    by_tag: HashMap<String, (u32, At)>,
}

#[cfg(any(target_os = "linux", test))]
impl<At: Ord + Copy> Default for Showing<At> {
    fn default() -> Self {
        Self {
            by_tag: HashMap::new(),
        }
    }
}

#[cfg(any(target_os = "linux", test))]
impl<At: Ord + Copy> Showing<At> {
    /// The ID a post under `tag` replaces; 0 asks for a new one.
    pub fn replaces(&self, tag: &str) -> u32 {
        self.by_tag.get(tag).map_or(0, |(id, _)| *id)
    }

    pub fn posted(&mut self, tag: String, id: u32, at: At) {
        self.by_tag.insert(tag, (id, at));
    }

    pub fn take(&mut self, tag: &str) -> Option<u32> {
        self.by_tag.remove(tag).map(|(id, _)| id)
    }

    pub fn tag(&self, id: u32) -> Option<&String> {
        self.by_tag
            .iter()
            .find(|(_, (shown, _))| *shown == id)
            .map(|(tag, _)| tag)
    }

    /// The server closed `id`: the owner dismissed it, or it expired. A
    /// close sent before a later post reused the ID ended the old card,
    /// not the one now showing.
    pub fn closed(&mut self, id: u32, at: At) {
        self.by_tag
            .retain(|_, (shown, posted)| *shown != id || *posted > at);
    }

    /// Another server took over; its IDs mean nothing to the old ones.
    pub fn restarted(&mut self) {
        self.by_tag.clear();
    }
}

#[cfg(target_os = "linux")]
pub use linux::{close, on_press, show};

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    use futures_util::StreamExt;
    use tokio::sync::{Mutex, mpsc};
    use zbus::zvariant::Value;

    use super::{APP_ID, APP_NAME, Showing};

    const OPEN: &str = "default";
    /// Clicks; a full queue drops the extra ones.
    const PENDING_OPENS: usize = 16;
    /// Posts and take-downs; the app never waits, so a full queue drops one.
    const PENDING_COMMANDS: usize = 64;

    enum Command {
        Show {
            tag: String,
            title: String,
            body: String,
        },
        Close(String),
    }

    struct Notifier {
        commands: mpsc::Sender<Command>,
        /// The clicks' tags, taken by the app's listener.
        opened: Mutex<mpsc::Receiver<String>>,
    }

    /// The bus connection's thread, started with the first use.
    fn notifier() -> &'static Notifier {
        static NOTIFIER: OnceLock<Notifier> = OnceLock::new();
        NOTIFIER.get_or_init(|| {
            let (commands, received) = mpsc::channel(PENDING_COMMANDS);
            let (opened_tx, opened) = mpsc::channel(PENDING_OPENS);
            std::thread::Builder::new()
                .name("else-notifications".into())
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build();
                    match runtime {
                        Ok(runtime) => {
                            if let Err(error) = runtime.block_on(post(received, opened_tx)) {
                                log::warn!("system notifications stopped: {error}");
                            }
                        }
                        Err(error) => log::warn!("system notifications cannot start: {error}"),
                    }
                })
                .expect("the notifications thread starts");
            Notifier {
                commands,
                opened: Mutex::new(opened),
            }
        })
    }

    fn send(command: Command) {
        if let Err(mpsc::error::TrySendError::Full(_)) = notifier().commands.try_send(command) {
            log::warn!("dropped a system notification: too many pending");
        }
    }

    /// Posts a notification, replacing the one still showing under `tag`.
    pub fn show(tag: String, title: String, body: String) {
        send(Command::Show { tag, title, body });
    }

    /// Takes down the notification showing under `tag`, if any.
    pub fn close(tag: String) {
        send(Command::Close(tag));
    }

    /// The next notification the owner clicked, by its tag; one listener
    /// at a time takes them.
    pub async fn on_press() -> Option<String> {
        notifier().opened.lock().await.recv().await
    }

    /// Owns the session bus connection and what it has showing. Commands
    /// and the server's signals are handled one at a time, the signals in
    /// the order the server sent them, so a click is routed before its
    /// close.
    async fn post(
        mut commands: mpsc::Receiver<Command>,
        opened: mpsc::Sender<String>,
    ) -> zbus::Result<()> {
        let connection = zbus::Connection::session().await?;
        let server = zbus::Proxy::new(
            &connection,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )
        .await?;
        let mut signals = server.receive_all_signals().await?;
        let mut owners = server.receive_owner_changed().await?;
        let mut showing = Showing::default();
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Show { tag, title, body }) => {
                        let replaces = showing.replaces(&tag);
                        let hints = HashMap::from([("desktop-entry", Value::from(APP_ID))]);
                        let call = (
                            APP_NAME,
                            replaces,
                            APP_ID,
                            title.as_str(),
                            body.as_str(),
                            vec![OPEN, OPEN],
                            hints,
                            -1i32,
                        );
                        let reply = server.call_method("Notify", &call).await;
                        match reply.and_then(|reply| Ok((reply.body().deserialize::<u32>()?, reply))) {
                            Ok((id, reply)) => showing.posted(tag, id, reply.recv_position()),
                            Err(error) => log::warn!("failed to show a system notification: {error}"),
                        }
                    }
                    Some(Command::Close(tag)) => {
                        if let Some(id) = showing.take(&tag)
                            && let Err(error) = server.call_method("CloseNotification", &id).await
                        {
                            log::warn!("failed to close a system notification: {error}");
                        }
                    }
                    None => return Ok(()),
                },
                Some(signal) = signals.next() => {
                    let body = signal.body();
                    match signal.header().member().map(|member| member.as_str()) {
                        Some("ActionInvoked") => {
                            if let Ok((id, action)) = body.deserialize::<(u32, String)>()
                                && action == OPEN
                                && let Some(tag) = showing.tag(id)
                            {
                                let _ = opened.try_send(tag.clone());
                            }
                        }
                        Some("NotificationClosed") => {
                            if let Ok((id, _reason)) = body.deserialize::<(u32, u32)>() {
                                showing.closed(id, signal.recv_position());
                            }
                        }
                        _ => {}
                    }
                }
                Some(_) = owners.next() => showing.restarted(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Showing;

    #[test]
    fn a_tag_posted_again_replaces_its_notification_until_it_closes() {
        let mut showing = Showing::default();
        assert_eq!(showing.replaces("bot-a"), 0);
        showing.posted("bot-a".into(), 7, 1);
        showing.posted("bot-b".into(), 8, 2);
        assert_eq!(showing.replaces("bot-a"), 7);
        assert_eq!(showing.tag(8).map(String::as_str), Some("bot-b"));

        showing.closed(7, 3);
        assert_eq!(showing.replaces("bot-a"), 0, "closed by the owner");
        assert_eq!(showing.tag(7), None);

        assert_eq!(showing.take("bot-b"), Some(8));
        assert_eq!(showing.take("bot-b"), None, "taken down once");
    }

    #[test]
    fn a_close_sent_before_a_replacement_keeps_the_replacement() {
        let mut showing = Showing::default();
        showing.posted("bot-a".into(), 7, 1);
        // The old card expired while the server handled the replacement,
        // which kept its ID.
        showing.posted("bot-a".into(), 7, 3);
        showing.closed(7, 2);
        assert_eq!(showing.replaces("bot-a"), 7);
    }

    #[test]
    fn a_new_server_forgets_the_old_servers_notifications() {
        let mut showing = Showing::default();
        showing.posted("bot-a".into(), 1, 1);
        showing.restarted();
        assert_eq!(showing.replaces("bot-a"), 0);
        assert_eq!(showing.tag(1), None, "ID 1 is another app's now");
    }
}
