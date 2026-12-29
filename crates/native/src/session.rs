//! The connected server, as signals on the engine thread: the bot list,
//! the live connection's state, and each open chat. One live connection
//! feeds them all; it ends with the connected screen.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use else_wire::bots::{Bot, BotList, Category};
use nsh_core::platform::Lifecycle;
use nsh_core::prelude::*;
use uuid::Uuid;

use else_client::api::{LiveCommand, LiveCommands, ReadCommand};

use else_client::request::{Request, Settle};

use crate::api::{Client, ClientError, LiveEvent, StreamMessage};
use crate::server::Profile;
use else_client::model::Conversation;

/// Whether the phone has a server, and its client when it has.
#[derive(Clone, Default)]
pub enum Link {
    #[default]
    None,
    Connected(Rc<Server>),
}

impl PartialEq for Link {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) => true,
            (Self::Connected(a), Self::Connected(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

pub struct Server {
    /// Unique to this session with the server: adding the same server
    /// again (a new key) starts a new one.
    pub id: u32,
    pub profile: Profile,
    pub client: Arc<Client>,
    /// The chats on screen, so live events reach them. They end with the
    /// server: a switch or a disconnect leaves nothing to reset.
    chats: RefCell<HashMap<Uuid, Signal<Chat>>>,
    /// The live connection's subscriptions, once it has started.
    live: RefCell<Option<LiveCommands>>,
    /// The latest page of each bot saved on disk (the desktop), shown
    /// while a chat loads.
    saved: Option<else_client::saved_conversations::SavedConversations>,
}

impl Server {
    fn chat(&self, bot: Uuid) -> Option<Signal<Chat>> {
        self.chats.borrow().get(&bot).copied()
    }

    /// Follows `bot`'s channel from `cursor`, or stops following it.
    fn follow(&self, bot: Uuid, cursor: Option<String>) {
        if let Some(commands) = &*self.live.borrow() {
            let _ = commands.send(match cursor {
                Some(cursor) => LiveCommand::Subscribe { bot, cursor },
                None => LiveCommand::Unsubscribe { bot },
            });
        }
    }
}

pub fn link() -> Signal<Link> {
    global::<Link>()
}

/// The connected server; only screens shown while connected call it.
pub fn server() -> Rc<Server> {
    match link().get_untracked() {
        Link::Connected(server) => server,
        Link::None => panic!("no server is connected"),
    }
}

/// Checks a server's address and owner key against the server, without
/// saving anything; the checked server.
pub async fn check_server(address: &str, key: &str) -> Result<Profile, String> {
    let profile = Profile::parse(address, key)?;
    let client = crate::api::connect(&profile)?;
    match client.bots().await {
        Ok(_) => Ok(profile),
        Err(ClientError::Unauthorized) => Err(
            "The server rejected this owner key. Copy it again from ~/.else/data/owner-token."
                .into(),
        ),
        // A server's error may quote the request; the key never shows.
        Err(err) => Err(err
            .to_string()
            .replace(profile.token.expose(), "<owner key>")),
    }
}

/// Saves a server already checked against it and switches to it.
pub fn connect(profile: Profile) -> Result<(), String> {
    let client = crate::api::connect(&profile)?;
    profile.save()?;
    use_server(profile, client);
    Ok(())
}

/// Switches to another saved server. The connected screen is rebuilt for
/// it: the old live connection and the old bot list end.
pub fn switch(origin: &str) -> Result<(), String> {
    let profile = Profile::saved(origin)
        .ok_or_else(|| "This server's owner key is no longer saved on this device.".to_owned())?;
    let client = crate::api::connect(&profile)?;
    profile.activate()?;
    use_server(profile, client);
    Ok(())
}

/// Ends the live connection's wait to reconnect: it tries again now.
pub fn reconnect_now() {
    if let Link::Connected(server) = link().get_untracked()
        && let Some(live) = server.live.borrow().as_ref()
    {
        live.reconnect();
    }
}

/// Opens the saved server at launch, without saving it again.
pub fn resume(profile: Profile) -> Result<(), String> {
    let client = crate::api::connect(&profile)?;
    use_server(profile, client);
    Ok(())
}

/// Makes `profile` the server in use. The previous server's live
/// connection and requests end first, so nothing of it reaches the new
/// one's state; the new one's start under an owner of their own that
/// ends with it.
fn use_server(profile: Profile, client: Arc<Client>) {
    end_server();
    remember_key(&profile);
    thread_local! {
        static SESSIONS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    let id = SESSIONS.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let saved = crate::server::saved_pages(&profile.origin);
    crate::layout::load(&profile.origin);
    let server = Rc::new(Server {
        id,
        profile,
        client,
        chats: RefCell::default(),
        live: RefCell::default(),
        saved,
    });
    // Its owner is in place before anything sees the server, so what
    // observers of the link start is held by it. No parent: a switch made
    // from a screen of the old server (a menu) would otherwise end the new
    // server's connection with that screen.
    let started = server.clone();
    Owner::detached().run(|| nsh_core::element::create_root(|| start(started)));
    batch(|| {
        bots().set(Bots::default());
        live_state().set(LiveState::Connecting);
        crate::pause::pause().set(crate::pause::Pause::Hidden);
        crate::host_disk::server_disk().set(Default::default());
        link().set(Link::Connected(server));
    });
}

/// Ends the server in use's live connection and the requests it holds.
pub(crate) fn end_server() {
    crate::room::close_all();
    crate::forms::close_all();
    crate::screens::close_all();
    held().get_untracked().0.dispose();
}

/// Removes the server in use, its downloaded files and its key from the
/// device, then opens the next saved server, or none when none is left;
/// the removed server's origin.
pub fn disconnect() -> String {
    let origin = server().profile.origin.as_str().to_owned();
    match forget_server(&origin).and_then(|next| next.map(resume).transpose()) {
        Ok(Some(())) => {}
        Ok(None) => clear(),
        Err(err) => {
            log::warn!("{err}");
            clear();
        }
    }
    origin
}

/// Removes the saved server at `origin` from this device: its downloaded
/// files, its saved pages, its entry and its key. Returns the server in
/// use afterwards, as saved. Removing the server in use and removing
/// another one both go through here.
pub(crate) fn forget_server(origin: &str) -> Result<Option<Profile>, String> {
    // The files first: once the server is forgotten nothing would find them.
    let _ = std::fs::remove_dir_all(files_dir(origin));
    crate::room::forget_sends(origin);
    Profile::forget(origin)
}

fn clear() {
    end_server();
    batch(|| {
        bots().set(Bots::default());
        live_state().set(LiveState::Connecting);
        crate::pause::pause().set(crate::pause::Pause::Hidden);
        crate::host_disk::server_disk().set(Default::default());
        link().set(Link::None);
    });
}

/// The connected screen's owner, which outlives the cards and buttons a
/// request starts from.
#[derive(Clone, Copy, PartialEq)]
struct Held(Owner);

impl Default for Held {
    fn default() -> Self {
        Self(Owner::detached())
    }
}

fn held() -> Signal<Held> {
    global::<Held>()
}

/// Runs a request the server must see through under the connected server,
/// not under the view that started it: a chat card that scrolls away or a
/// button that is rebuilt would otherwise cancel it midway. It ends with
/// the server, on a switch or a disconnect. Write the starter's signals
/// with `try_set`, since the view may be gone by then.
pub fn spawn_held<T: 'static>(future: impl std::future::Future<Output = T> + 'static) {
    held().get_untracked().0.run(|| {
        spawn(future);
    });
}

/// Sends `op` for `request`, held by the connected server (see
/// [`spawn_held`]). An op equal to the one whose outcome is unknown is a
/// resend of it, under the same request ID it carries; any other starts a
/// new request. `send` makes the call, and `done` gets the server's answer
/// once `request` accepted it. Nothing is sent while `request` is busy.
pub fn submit<Op, T, F>(
    request: Signal<Request<Op>>,
    op: Op,
    send: impl FnOnce(Op) -> F + 'static,
    done: impl FnOnce(T) + 'static,
) where
    Op: Clone + PartialEq + 'static,
    T: 'static,
    F: std::future::Future<Output = Result<T, ClientError>> + 'static,
{
    submit_settled(request, op, send, move |settle, _, result| {
        if let (Settle::Settled, Ok(value)) = (settle, result) {
            done(value);
        }
    });
}

/// [`submit`], with `settled` getting every answer: how it settled
/// `request`, the request as it settled (as it was, for a stale answer),
/// and the server's answer.
pub(crate) fn submit_settled<Op, T, F>(
    request: Signal<Request<Op>>,
    op: Op,
    send: impl FnOnce(Op) -> F + 'static,
    settled: impl FnOnce(Settle, &Request<Op>, Result<T, ClientError>) + 'static,
) where
    Op: Clone + PartialEq + 'static,
    T: 'static,
    F: std::future::Future<Output = Result<T, ClientError>> + 'static,
{
    // The view that holds `request` may be gone, such as a card a live
    // update replaced while its confirmation was open: then nothing is sent.
    let mut started = None;
    try_update(request, |r| {
        started = if r.unconfirmed_op() == Some(&op) {
            r.retry()
        } else {
            r.begin(op.clone()).map(|attempt| (attempt, op))
        };
    });
    let Some((attempt, op)) = started else {
        return;
    };
    spawn_held(async move {
        let result = send(op).await;
        let mut settle = Settle::Stale;
        let mut now = None;
        try_update(request, |r| {
            settle = r.settle(attempt, &result);
            // A rejected key leaves the request idle; say why, unless an
            // earlier unconfirmed op is kept for its resend.
            if settle == Settle::Rejected && *r == Request::Idle {
                r.reject(
                    "The server rejected the owner key. Add the server again with its current key.",
                );
            }
            now = Some(r.clone());
        });
        settled(settle, &now.unwrap_or_default(), result);
    });
}

/// [`submit`], resolving with what `done` returned once the server accepted
/// `op`; `None` when it did not (the request then says why), or when another
/// request was under way. `op` is submitted at once, before the result is
/// awaited.
pub(crate) fn submit_and_wait<Op, T, R, F>(
    request: Signal<Request<Op>>,
    op: Op,
    send: impl FnOnce(Op) -> F + 'static,
    done: impl FnOnce(T) -> R + 'static,
) -> impl std::future::Future<Output = Option<R>>
where
    Op: Clone + PartialEq + 'static,
    T: 'static,
    R: 'static,
    F: std::future::Future<Output = Result<T, ClientError>> + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    submit(request, op, send, move |value| {
        let _ = tx.send(done(value));
    });
    async move { rx.await.ok() }
}

/// Changes a signal in place unless its owner is gone; for a request that
/// may outlive the view whose signal it writes.
pub fn try_update<T: Clone + 'static>(signal: Signal<T>, f: impl FnOnce(&mut T)) -> bool {
    match signal.try_get() {
        Some(mut value) => {
            f(&mut value);
            signal.try_set(value)
        }
        None => false,
    }
}

/// The bot list, as the server last sent it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bots {
    pub loaded: bool,
    pub list: Vec<Bot>,
    pub default_bot_id: Option<Uuid>,
    /// In the owner's order.
    pub categories: Vec<Category>,
}

impl Bots {
    pub(crate) fn of(list: BotList) -> Self {
        Self {
            loaded: true,
            list: list.bots,
            default_bot_id: list.default_bot_id,
            categories: list.categories,
        }
    }
}

pub fn bots() -> Signal<Bots> {
    global::<Bots>()
}

/// The stops this app sent, by bot: the turn each stopped. The sidebar
/// says Stopping while that turn is still the bot's active one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StopsSent(pub HashMap<Uuid, Uuid>);

impl StopsSent {
    /// This app stopped `bot`'s turn at work.
    pub fn stopping(&self, bot: &Bot) -> bool {
        let active = bot.activity.as_ref().and_then(|a| a.active_turn_id);
        active.is_some() && self.0.get(&bot.id).copied() == active
    }
}

pub fn stops_sent() -> Signal<StopsSent> {
    global::<StopsSent>()
}

/// The live connection, as the owner sees it.
#[derive(Clone, Default, PartialEq)]
pub enum LiveState {
    #[default]
    Connecting,
    Live,
    /// Retrying; what is loaded stays shown.
    Offline(String),
    Unauthorized,
}

pub fn live_state() -> Signal<LiveState> {
    global::<LiveState>()
}

/// One open chat.
#[derive(Clone, PartialEq)]
pub enum Chat {
    Loading,
    Failed(String),
    Ready(Box<Conversation>),
    /// The stream moved past what is loaded; the stale page stays shown,
    /// live events wait, and a fresh page is being fetched.
    Recovering(Box<Conversation>),
}

impl Chat {
    /// The conversation on screen, current or being recovered.
    pub fn conversation(&self) -> Option<&Conversation> {
        match self {
            Self::Ready(conversation) | Self::Recovering(conversation) => Some(conversation),
            Self::Loading | Self::Failed(_) => None,
        }
    }

    pub fn conversation_mut(&mut self) -> Option<&mut Conversation> {
        match self {
            Self::Ready(conversation) | Self::Recovering(conversation) => Some(conversation),
            Self::Loading | Self::Failed(_) => None,
        }
    }

    /// Starts recovering; `false` when a load is already under way.
    fn start_recovery(&mut self) -> bool {
        match std::mem::replace(self, Chat::Loading) {
            Chat::Ready(conversation) => {
                *self = Chat::Recovering(conversation);
                true
            }
            Chat::Failed(_) => true,
            other @ (Chat::Loading | Chat::Recovering(_)) => {
                *self = other;
                false
            }
        }
    }
}

/// Starts the live connection and the first bot list, under the server's
/// own owner ([`use_server`]); both end with the server.
fn start(server: Rc<Server>) {
    held().set(Held(Owner::current()));
    cleanup(|| held().set(Held::default()));
    let live = server.client.clone().live();
    server.live.replace(Some(live.commands.clone()));
    // Back from the background, iOS has usually closed the socket: retry
    // now instead of after the backoff, and catch up on the list.
    let commands = live.commands.clone();
    let was = stored(lifecycle());
    let resumed = server.clone();
    effect(move || {
        let now = lifecycle();
        if was.replace(now) == Lifecycle::Background && now == Lifecycle::Active {
            commands.reconnect();
            refresh(resumed.clone());
        }
    });
    refresh(server.clone());
    let mut events = live.events;
    spawn(async move {
        while let Some(event) = events.recv().await {
            handle(&server, event);
        }
    });
}

/// Whether `server` is still the one in use.
pub(crate) fn is_current(server: &Rc<Server>) -> bool {
    matches!(link().get_untracked(), Link::Connected(current) if Rc::ptr_eq(&current, server))
}

fn handle(server: &Rc<Server>, event: LiveEvent) {
    if !is_current(server) {
        return;
    }
    match event {
        LiveEvent::Connected => {
            live_state().set(LiveState::Live);
            crate::room::resolve_sends();
        }
        LiveEvent::Disconnected(reason) => {
            live_state().set(LiveState::Offline(redact_keys(reason)));
        }
        LiveEvent::Unauthorized => live_state().set(LiveState::Unauthorized),
        LiveEvent::Bots(list) => bots().set(Bots::of(list)),
        LiveEvent::ServerPause(pause) => crate::pause::reported(pause.as_ref()),
        LiveEvent::ServerDisk(disk) => {
            crate::host_disk::server_disk().set(crate::host_disk::ServerDisk(disk));
        }
        LiveEvent::Bot { bot, message } => {
            let Some(chat) = server.chat(bot) else {
                return;
            };
            match message {
                StreamMessage::Frame(frame) => {
                    let mut reset = false;
                    chat.update(|chat| {
                        if let Chat::Ready(conversation) = chat {
                            reset = conversation.apply(&frame).is_err();
                        }
                    });
                    if reset {
                        recover(server, bot, chat);
                    }
                }
                StreamMessage::Reset => recover(server, bot, chat),
                StreamMessage::Deleted => {
                    server.follow(bot, None);
                    chat.set(Chat::Failed("This bot was deleted.".into()));
                    bot_deleted(bot);
                }
            }
        }
    }
}

/// Replaces one bot of the list with the server's newer copy.
/// An older copy, such as a slow answer after a live update, is ignored.
/// A bot the owner just created: in the list at once, whether or not the
/// live connection has brought it yet.
pub fn add_bot(bot: Bot) {
    bots().update(|bots| match bots.list.iter_mut().find(|b| b.id == bot.id) {
        Some(slot) => {
            if crate::bots::is_newer(slot, &bot) {
                *slot = bot;
            }
        }
        None => bots.list.push(bot),
    });
}

pub fn update_bot(bot: Bot) {
    bots().update(|bots| {
        if let Some(slot) = bots.list.iter_mut().find(|b| b.id == bot.id)
            && crate::bots::is_newer(slot, &bot)
        {
            *slot = bot;
        }
    });
}

/// Whether question `id` of `bot` still waits on the owner, as the open
/// chat last saw it. `None` while the chat is closed or loading.
pub fn question_pending(bot: Uuid, id: Uuid) -> Option<bool> {
    let chat = match link().get_untracked() {
        Link::Connected(server) => server.chat(bot)?,
        Link::None => return None,
    };
    chat.try_get()?
        .conversation()
        .map(|c| c.question(id).is_some_and(|q| q.is_pending()))
}

/// Shows `list`, a background check's copy of the server in use's bots,
/// until the server sends its own: a switch shows the bots at once.
pub(crate) fn seed_bots(list: Bots) {
    bots().update(|bots| {
        if !bots.loaded {
            *bots = list;
        }
    });
}

/// Loads the bot list again.
pub fn refresh_bots() -> Spawned<()> {
    refresh(server())
}

fn refresh(server: Rc<Server>) -> Spawned<()> {
    spawn(load_bots(server))
}

/// Fetches `server`'s bot list into the shared state, unless another
/// server is in use by then.
async fn load_bots(server: Rc<Server>) {
    let result = server.client.clone().bots().await;
    // The owner may have switched servers meanwhile.
    if !is_current(&server) {
        return;
    }
    match result {
        Ok(list) => bots().set(Bots::of(list)),
        Err(ClientError::Unauthorized) => live_state().set(LiveState::Unauthorized),
        Err(err) => live_state().set(LiveState::Offline(redact_keys(err.to_string()))),
    }
}

/// Opens `bot`'s chat: loads its newest page and follows it live until
/// the caller's owner (the chat page) goes.
pub fn open_chat(bot: Uuid) -> Signal<Chat> {
    let chat = signal(Chat::Loading);
    let server = server();
    server.chats.borrow_mut().insert(bot, chat);
    {
        let server = server.clone();
        cleanup(move || {
            server.chats.borrow_mut().remove(&bot);
            server.follow(bot, None);
        });
    }
    load(server, bot, chat);
    chat
}

/// What the app does with a deleted bot it has open.
type BotDeletedHook = Rc<dyn Fn(Uuid)>;

thread_local! {
    static ON_BOT_DELETED: RefCell<Option<BotDeletedHook>> = RefCell::default();
}

/// Sets what the app does when a bot it has open is deleted on the
/// server, such as closing that bot's screens.
pub fn on_bot_deleted(f: impl Fn(Uuid) + 'static) {
    ON_BOT_DELETED.with(|hook| *hook.borrow_mut() = Some(Rc::new(f)));
}

fn bot_deleted(bot: Uuid) {
    if let Some(hook) = ON_BOT_DELETED.with(|hook| hook.borrow().clone()) {
        hook(bot);
    }
}

/// Reads an open chat again over HTTP, for a change the live connection
/// may not deliver (a proxy can serve HTTP while it blocks WebSockets).
pub fn reload_chat(bot: Uuid) {
    if let Link::Connected(server) = link().get_untracked()
        && let Some(chat) = server.chat(bot)
    {
        recover(&server, bot, chat);
    }
}

/// Fetches a fresh page for a chat the stream moved past.
fn recover(server: &Rc<Server>, bot: Uuid, chat: Signal<Chat>) {
    let mut start = false;
    chat.update(|c| start = c.start_recovery());
    if start {
        load(server.clone(), bot, chat);
    }
}

/// Loads the newest page of `bot` into `chat` and follows it from there.
/// While the chat is open a failed load retries with backoff; a first load
/// shows its error meanwhile, a recovery keeps the stale page shown.
fn load(server: Rc<Server>, bot: Uuid, chat: Signal<Chat>) {
    show_saved(&server, bot, chat);
    spawn(async move {
        let mut delay = Duration::from_secs(1);
        let open = || server.chat(bot) == Some(chat);
        while open() {
            let result = server.client.clone().latest(bot).await;
            // The chat may have closed during the request; its signal is
            // then gone.
            if !open() {
                return;
            }
            match result {
                Ok(else_client::api::Latest { snapshot, raw }) => {
                    if let Some(saved) = &server.saved {
                        // A page that cannot be saved is only not shown
                        // before the next load.
                        let _ = saved.save(bot, &raw, saved.ticket());
                    }
                    match Conversation::from_snapshot(snapshot) {
                        Ok(conversation) => {
                            server.follow(bot, Some(conversation.cursor()));
                            chat.set(Chat::Ready(Box::new(conversation)));
                        }
                        Err(_) => chat.set(Chat::Failed(
                            "The server sent a page this app cannot read.".into(),
                        )),
                    }
                    return;
                }
                Err(err) => {
                    if chat.with_untracked(|c| matches!(c, Chat::Loading | Chat::Failed(_))) {
                        chat.set(Chat::Failed(redact_keys(err.to_string())));
                    }
                }
            }
            timer(delay).await;
            delay = (delay * 2).min(Duration::from_secs(15));
        }
    });
}

/// Shows the page saved on disk for a chat loading for the first time, as
/// a stale page being recovered: live events wait for the server's page.
fn show_saved(server: &Server, bot: Uuid, chat: Signal<Chat>) {
    if !chat.with_untracked(|c| matches!(c, Chat::Loading)) {
        return;
    }
    let Some(conversation) = server
        .saved
        .as_ref()
        .and_then(|saved| saved.load(bot))
        .and_then(|snapshot| Conversation::from_saved(snapshot).ok())
    else {
        return;
    };
    chat.set(Chat::Recovering(Box::new(conversation)));
}

/// Loads the page before the oldest loaded message.
pub fn load_older(bot: Uuid, chat: Signal<Chat>) {
    let Some(before) = chat.with_untracked(|c| match c {
        Chat::Ready(conversation) => conversation.older_before_seq,
        _ => None,
    }) else {
        return;
    };
    let client = server().client.clone();
    spawn(async move {
        if let Ok(page) = client.snapshot(bot, Some(before)).await {
            // The chat may have closed during the request.
            try_update(chat, |c| {
                if let Chat::Ready(conversation) = c {
                    conversation.merge_older(page);
                }
            });
        }
    });
}

thread_local! {
    /// The owner keys of the servers used since launch: an answer can come
    /// after a switch, and its error must not show the old server's key.
    static KEYS: RefCell<Vec<String>> = RefCell::default();
}

pub(crate) fn remember_key(profile: &Profile) {
    let key = profile.token.expose().to_owned();
    KEYS.with(|keys| {
        let mut keys = keys.borrow_mut();
        if !keys.contains(&key) {
            keys.push(key);
        }
    });
}

/// `text` without the owner key of any server used since launch, for an
/// error a server or a proxy may have quoted a request in.
pub fn redact_keys(text: String) -> String {
    KEYS.with(|keys| {
        keys.borrow()
            .iter()
            .fold(text, |text, key| text.replace(key.as_str(), "<owner key>"))
    })
}

/// What an unconfirmed request adds when resending it under its request ID
/// cannot repeat it.
pub(crate) const RETRY_SAFE: &str = "It may have gone through; trying again is safe.";

/// What a request's footnote says, without the owner key of any server used
/// since launch: why it failed, or why its outcome is unknown followed by
/// `unconfirmed`, which says what trying again does.
pub(crate) fn problem<Op>(request: &Request<Op>, unconfirmed: &str) -> Option<String> {
    match request {
        Request::Unconfirmed { error, .. } => {
            Some(format!("{} {unconfirmed}", redact_keys(error.clone())))
        }
        Request::Failed(error) => Some(redact_keys(error.clone())),
        _ => None,
    }
}

/// The folder a server's downloaded files are kept in. Attachment IDs are
/// chosen by the client that uploads, so two servers can hold the same ID
/// with different bytes: each server has its own folder.
pub fn files_dir(origin: &str) -> std::path::PathBuf {
    std::env::temp_dir()
        .join("else-files")
        .join(folder_name(origin))
}

/// `origin` as one folder name, different for each origin: letters and
/// digits stay, any other character is `_` and its code in hex.
fn folder_name(origin: &str) -> String {
    use std::fmt::Write as _;
    let mut name = String::with_capacity(origin.len());
    for c in origin.chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c);
        } else {
            let _ = write!(name, "_{:x}_", u32::from(c));
        }
    }
    name
}

/// The server in use, or why there is none.
pub(crate) fn current() -> Result<Rc<Server>, String> {
    match link().get_untracked() {
        Link::Connected(server) => Ok(server),
        Link::None => Err("No server is connected.".into()),
    }
}

/// Loads the bot list again under the server's own owner, so it outlives
/// the view or call that asked and ends with the server.
fn refresh_held(server: Rc<Server>) {
    held().get_untracked().0.run(|| drop(refresh(server)));
}

/// What marks a bot `read` (through its newest reply) or unread, from
/// where the owner is in reading it.
fn read_command(reading: crate::bots::Reading, read: bool) -> ReadCommand {
    match (read, reading) {
        (false, _) => ReadCommand::MarkUnread,
        (true, crate::bots::Reading::Unread { newest }) => {
            ReadCommand::MarkRead { position: newest }
        }
        (true, crate::bots::Reading::Read) => ReadCommand::MarkRead { position: None },
    }
}

/// Marks `bot` read, or unread; the list then loads again.
pub async fn set_read(bot: Uuid, read: bool) -> Result<(), String> {
    let server = current()?;
    let reading = bots()
        .with_untracked(|b| {
            b.list
                .iter()
                .find(|b| b.id == bot)
                .map(|b| crate::bots::BotRow::of(b).reading)
        })
        .ok_or("This bot is no longer on the server.")?;
    let result = server
        .client
        .clone()
        .read(bot, read_command(reading, read))
        .await;
    // A switch meanwhile ended the server: nothing more is asked of it.
    if is_current(&server) {
        refresh_held(server.clone());
    }
    result.map_err(|err| redact_keys(err.to_string()))
}

/// Loads the bot list again; resolves when it has loaded or failed. It runs
/// in the caller's task, not under the server's owner, so a switch meanwhile
/// cannot leave the caller waiting: the answer is then dropped.
pub async fn refresh_bots_now() -> Result<(), String> {
    load_bots(current()?).await;
    Ok(())
}

/// Mutes or unmutes `bot`.
pub async fn set_muted(bot: Uuid, muted: bool) -> Result<(), String> {
    let server = current()?;
    match server.client.clone().set_muted(bot, muted).await {
        Ok(saved) => {
            if is_current(&server) {
                update_bot(saved);
            }
            Ok(())
        }
        Err(err) => Err(redact_keys(err.to_string())),
    }
}

/// Deletes `bot` on the server: its open screens close (`on_bot_deleted`)
/// and the list loads again.
pub async fn delete_bot(bot: Uuid) -> Result<(), String> {
    let server = current()?;
    match server.client.clone().delete_bot(bot).await {
        Ok(_) => {
            if is_current(&server) {
                bot_deleted(bot);
                refresh_held(server);
            }
            Ok(())
        }
        Err(err) => Err(redact_keys(err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::Reading;
    use else_wire::bots::ReplyPosition;

    #[test]
    fn a_sent_stop_says_stopping_only_while_its_turn_is_at_work() {
        let turn = Uuid::from_u128(7);
        let bot = |active: Option<Uuid>| -> Bot {
            serde_json::from_value(serde_json::json!({
                "id": Uuid::nil(), "name": "Dev",
                "activity": { "phase": "working", "active_turn_id": active, "queued_count": 0 }
            }))
            .unwrap()
        };
        let sent = StopsSent(HashMap::from([(Uuid::nil(), turn)]));
        assert!(sent.stopping(&bot(Some(turn))));
        assert!(!sent.stopping(&bot(Some(Uuid::from_u128(8)))));
        assert!(!sent.stopping(&bot(None)));
        assert!(!StopsSent::default().stopping(&bot(Some(turn))));
    }

    #[test]
    fn problems_never_show_a_remembered_owner_key() {
        let key = "k".repeat(43);
        remember_key(&Profile::parse("https://else.example.com", &key).unwrap());
        let unconfirmed = Request::Unconfirmed {
            op: (),
            error: format!("timed out sending Bearer {key}"),
        };
        assert_eq!(
            problem(&unconfirmed, RETRY_SAFE).as_deref(),
            Some(
                "timed out sending Bearer <owner key> It may have gone through; trying again is safe."
            )
        );
        let failed = Request::<()>::Failed(format!("400: bad token {key}"));
        assert_eq!(
            problem(&failed, RETRY_SAFE).as_deref(),
            Some("400: bad token <owner key>")
        );
    }

    /// `Servers.remove` forgets the server in use (through `disconnect`)
    /// and any other one through `forget_server`.
    #[test]
    fn removing_a_saved_server_takes_its_files_and_pages_whether_in_use_or_not() {
        use std::os::unix::fs::PermissionsExt;
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("desktop.json");
        crate::server::use_registry(&path).unwrap();
        let store = crate::server::registry().unwrap();
        let run = Uuid::new_v4().simple().to_string();
        let origins = ["home", "vps", "lab"].map(|name| format!("https://{name}-{run}.example"));
        let page = r#"{"event_cursor":"srv:bot:1","items":[],"turns":[],
            "activity":{"phase":"idle","active_turn_id":null,"queued_count":0}}"#;
        let mut leftovers = Vec::new();
        for (key, origin) in ['A', 'B', 'C'].into_iter().zip(&origins) {
            let profile = Profile::parse(origin, &key.to_string().repeat(43)).unwrap();
            crate::server::desktop::save(&store, &profile).unwrap();
            let pages = crate::server::saved_pages(&profile.origin).unwrap();
            pages
                .save(Uuid::from_u128(7), page, pages.ticket())
                .unwrap();
            let files = files_dir(origin);
            std::fs::create_dir_all(&files).unwrap();
            std::fs::write(files.join("a.png"), b"png").unwrap();
            let id = store.load().unwrap().servers.last().unwrap().id;
            leftovers.push((store.saved_conversations_dir(id), files));
        }
        let saved = || -> Vec<String> {
            store
                .load()
                .unwrap()
                .servers
                .iter()
                .map(|s| s.profile.origin.as_str().to_owned())
                .collect()
        };
        let gone = |at: usize| !leftovers[at].0.exists() && !leftovers[at].1.exists();
        let lab = Profile::parse(&origins[2], &"C".repeat(43)).unwrap();
        // Another server than the one in use (lab, added last).
        assert_eq!(forget_server(&origins[0]), Ok(Some(lab)));
        assert!(gone(0));
        assert_eq!(saved(), [origins[1].clone(), origins[2].clone()]);
        // The server in use: the first one left is in use next.
        let vps = Profile::parse(&origins[1], &"B".repeat(43)).unwrap();
        assert_eq!(forget_server(&origins[2]), Ok(Some(vps.clone())));
        assert!(gone(2));
        assert!(leftovers[1].0.exists() && leftovers[1].1.exists());
        // Rejected: nothing is saved there; nothing else changes.
        assert_eq!(forget_server(&origins[0]), Ok(Some(vps)));
        assert_eq!(saved(), [origins[1].clone()]);
        assert_eq!(forget_server(&origins[1]), Ok(None));
        assert!(gone(1));
    }

    #[test]
    fn each_origin_keeps_its_files_apart() {
        assert_eq!(
            folder_name("https://home.a.example"),
            "https_3a__2f__2f_home_2e_a_2e_example"
        );
        assert_ne!(
            folder_name("https://home-a.example"),
            folder_name("https://home.a.example")
        );
    }

    #[test]
    fn marking_read_goes_through_the_newest_reply_and_unread_needs_none() {
        let newest = Some(ReplyPosition {
            item_seq: 7,
            text_bytes: 2,
        });
        assert_eq!(
            read_command(Reading::Unread { newest }, true),
            ReadCommand::MarkRead { position: newest }
        );
        // A muted bot's unread replies show no dot, but marking it unread
        // still marks it unread.
        assert_eq!(
            read_command(Reading::Unread { newest }, false),
            ReadCommand::MarkUnread
        );
        assert_eq!(read_command(Reading::Read, false), ReadCommand::MarkUnread);
        assert_eq!(
            read_command(Reading::Read, true),
            ReadCommand::MarkRead { position: None }
        );
    }
}
