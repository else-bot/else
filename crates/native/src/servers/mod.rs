//! Several saved servers on the desktop: one in use with its full session
//! ([`crate::session`]), and a background monitor for each saved server
//! ([`monitor`]) that checks its health every 30 seconds and keeps its bot
//! list, so the server rail and the Dock badge show what every server's
//! bots want from the owner without opening their chats. A switch shows
//! the target's last list at once while its own connection starts.
//!
//! The servers live in the desktop's registry (`desktop.servers.json`),
//! their icons beside it (`desktop.icons.json`), and the quick switcher's
//! memory in `desktop.switcher.json`, all as the GPUI desktop app keeps
//! them. Everything here runs on the engine thread; monitors run on the
//! network runtime and send snapshots back.

mod alerts;
mod attention;
mod badge;
pub mod icons;
mod monitor;
mod switcher;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use else_client::api::Client;
use else_client::registry::{Profile as Saved, ProfileStore, ServerId, ServerRegistry};
use else_wire::bots::Bot;
use else_wire::settings::{LetterStyle, Stored};
use nsh_core::prelude::*;
use tokio::sync::watch;
use uuid::Uuid;

use self::alerts::Announcer;
use self::attention::Attention;
use self::icons::{Face, Icons, ServerIcon, Sync};
use self::monitor::{Health, Observation};
use self::switcher::{Index, Key, Memory, Outcome, Picker, Target};
use crate::ids::parse_id;
use crate::server::Profile;
use crate::session::{self, Link, LiveState};

// ---- State on the engine thread ----

/// The last switch of servers, until the server it opened goes live: a
/// failure to reach it says so, with Retry and the way back.
#[derive(Clone, Copy, Default, PartialEq)]
struct Switched(Option<Switch>);

#[derive(Clone, Copy, PartialEq, Debug)]
struct Switch {
    to: ServerId,
    from: Option<ServerId>,
}

fn switched() -> Signal<Switched> {
    global::<Switched>()
}

/// The registry as last read or written here.
#[derive(Clone, Default, PartialEq)]
struct Registry(ServerRegistry);

fn registry() -> Signal<Registry> {
    global::<Registry>()
}

/// Each saved server's last snapshot from its monitor.
#[derive(Clone, Default, PartialEq)]
struct Observations(HashMap<ServerId, Observation>);

fn observations() -> Signal<Observations> {
    global::<Observations>()
}

/// The icons the owner chose, and why the icons file could not be read.
#[derive(Clone, Default, PartialEq)]
struct IconCache {
    icons: Icons,
    problem: Option<String>,
}

fn icon_cache() -> Signal<IconCache> {
    global::<IconCache>()
}

/// The address of the server this computer's installation runs
/// (`127.0.0.1:7878`), as the desktop found it at launch; none on a phone
/// or without an installation.
#[derive(Clone, Default, PartialEq)]
struct ThisComputer(Option<String>);

fn this_computer() -> Signal<ThisComputer> {
    global::<ThisComputer>()
}

/// The bot whose conversation shows, and whether the window has the
/// keyboard: its new replies need no notification.
#[derive(Clone, Copy, Default, PartialEq)]
struct Viewing {
    bot: Option<Uuid>,
    focused: bool,
}

fn viewing() -> Signal<Viewing> {
    global::<Viewing>()
}

/// The quick switcher while it is open.
#[derive(Clone, Default, PartialEq)]
enum SwitcherState {
    #[default]
    Closed,
    Open {
        query: String,
        picker: Picker,
    },
}

fn switcher_state() -> Signal<SwitcherState> {
    global::<SwitcherState>()
}

/// A running monitor, with the profile it checks and a client for that
/// server's other requests (its name and icon).
struct Running {
    profile: Saved,
    client: Arc<Client>,
    handle: monitor::Handle,
}

thread_local! {
    static MONITORS: RefCell<HashMap<ServerId, Running>> = RefCell::default();
    static ANNOUNCERS: RefCell<HashMap<ServerId, Announcer>> = RefCell::default();
    static LISTENERS: RefCell<Vec<(u32, Callback<AlertEvent>)>> = RefCell::default();
    static NEXT_LISTENER: Cell<u32> = const { Cell::new(0) };
    static MEMORY: RefCell<Option<Memory>> = const { RefCell::new(None) };
    /// Once per launch: the names and icons offered to servers without one,
    /// and the pictures being fetched.
    static OFFERED: RefCell<HashSet<(ServerId, String)>> = RefCell::default();
    static STARTED: Cell<bool> = const { Cell::new(false) };
}

fn store() -> Result<ProfileStore, String> {
    crate::server::registry()
        .ok_or_else(|| "This app keeps no servers in the desktop registry.".to_owned())
}

fn profile(saved: &Saved) -> Profile {
    Profile {
        origin: saved.origin.clone(),
        token: saved.token.clone(),
    }
}

/// The server in use's registry id, untracked.
fn active_id() -> Option<ServerId> {
    let Link::Connected(server) = session::link().get_untracked() else {
        return None;
    };
    registry().with_untracked(|r| find_origin(&r.0, server.profile.origin.as_str()))
}

fn find_origin(registry: &ServerRegistry, origin: &str) -> Option<ServerId> {
    registry
        .servers
        .iter()
        .find(|s| s.profile.origin.as_str() == origin)
        .map(|s| s.id)
}

/// Reads the registry again and brings the monitors in line with it.
fn reload() {
    let Ok(store) = store() else { return };
    match store.load() {
        Ok(loaded) => {
            registry().set(Registry(loaded));
            sync_monitors();
        }
        Err(err) => log::warn!("{err}"),
    }
}

/// Changes the registry as the file holds it now, saves it, and brings
/// the monitors in line with it.
fn commit<T>(change: impl FnOnce(&mut ServerRegistry) -> Result<T, String>) -> Result<T, String> {
    let store = store()?;
    let mut loaded = store.load()?;
    let out = change(&mut loaded)?;
    store.save(&loaded)?;
    registry().set(Registry(loaded));
    sync_monitors();
    Ok(out)
}

/// What bringing the monitors in line with the registry does.
#[derive(Debug, Default, PartialEq)]
struct Plan {
    /// Monitors to end: their server was removed, or its address or key
    /// changed.
    end: Vec<ServerId>,
    /// Monitors that go on, each in the foreground or not.
    keep: Vec<(ServerId, bool)>,
    /// Servers to start a monitor for, in rail order, each in the
    /// foreground or not.
    start: Vec<(ServerId, bool)>,
}

/// One monitor per saved server, a new one when its address or key
/// changed; the server in use's in the foreground. `running` is each
/// running monitor's profile.
fn plan(
    saved: &ServerRegistry,
    running: &HashMap<ServerId, Saved>,
    active: Option<ServerId>,
) -> Plan {
    let mut plan = Plan::default();
    for (id, profile) in running {
        if saved.find(*id).is_none_or(|s| s.profile != *profile) {
            plan.end.push(*id);
        }
    }
    plan.end.sort();
    for server in &saved.servers {
        let foreground = Some(server.id) == active;
        if plan.end.contains(&server.id) || !running.contains_key(&server.id) {
            plan.start.push((server.id, foreground));
        } else {
            plan.keep.push((server.id, foreground));
        }
    }
    plan
}

fn sync_monitors() {
    let saved = registry().get_untracked().0;
    let active = active_id();
    let mut failed = Vec::new();
    MONITORS.with(|monitors| {
        let mut monitors = monitors.borrow_mut();
        let running = monitors
            .iter()
            .map(|(id, running)| (*id, running.profile.clone()))
            .collect();
        let plan = plan(&saved, &running, active);
        // Dropping a monitor's handle ends it.
        for id in &plan.end {
            monitors.remove(id);
        }
        for (id, foreground) in plan.keep {
            if let Some(running) = monitors.get(&id) {
                running.handle.set_foreground(foreground);
            }
        }
        for (id, foreground) in plan.start {
            let Some(server) = saved.find(id) else {
                continue;
            };
            let profile = profile(&server.profile);
            let client = match crate::api::connect(&profile) {
                Ok(client) => client,
                Err(err) => {
                    failed.push((server.id, err));
                    continue;
                }
            };
            session::remember_key(&profile);
            let (handle, snapshots) = monitor::start(client.clone(), foreground);
            forward(server.id, server.profile.clone(), snapshots);
            monitors.insert(
                server.id,
                Running {
                    profile: server.profile.clone(),
                    client,
                    handle,
                },
            );
        }
    });
    observations().update(|o| {
        o.0.retain(|id, _| saved.find(*id).is_some());
        for (id, err) in failed {
            o.0.insert(
                id,
                Observation {
                    health: Health::Offline(err),
                    ..Observation::default()
                },
            );
        }
    });
    // A removed server's notifications go with it: pressing one would name
    // a server no longer saved.
    let removed: Vec<(ServerId, Announcer)> = ANNOUNCERS.with(|a| {
        let mut a = a.borrow_mut();
        let gone: Vec<ServerId> = a
            .keys()
            .filter(|id| saved.find(**id).is_none())
            .copied()
            .collect();
        gone.into_iter()
            .filter_map(|id| a.remove(&id).map(|announcer| (id, announcer)))
            .collect()
    });
    for (server, announcer) in removed {
        for bot in announcer.dismiss() {
            close_alert(server, bot);
        }
    }
}

/// The key an edit checks and saves: the one typed, or the saved one when
/// none was.
fn kept_key(key: &str, saved: &Saved) -> String {
    match key.trim() {
        "" => saved.token.expose().to_owned(),
        key => key.to_owned(),
    }
}

/// Takes a monitor's snapshots until it ends or its server changed.
fn forward(id: ServerId, profile: Saved, mut snapshots: watch::Receiver<Observation>) {
    Owner::detached().run(|| {
        spawn(async move {
            while snapshots.changed().await.is_ok() {
                let snapshot = snapshots.borrow_and_update().clone();
                let current = MONITORS.with(|m| {
                    m.borrow()
                        .get(&id)
                        .is_some_and(|running| running.profile == profile)
                });
                if !current {
                    break;
                }
                observed(id, snapshot);
            }
        });
    });
}

fn observed(id: ServerId, snapshot: Observation) {
    if let Some(list) = &snapshot.list {
        remember_bots(id, &list.list);
        // The server in use announces from its own live list.
        if active_id() != Some(id) {
            announce(id, &list.list);
        }
    }
    adopt_name(id, &snapshot);
    adopt_icon(id, &snapshot);
    observations().update(|o| {
        o.0.insert(id, snapshot);
    });
}

fn client(id: ServerId) -> Option<Arc<Client>> {
    MONITORS.with(|m| m.borrow().get(&id).map(|running| running.client.clone()))
}

/// Offers `key` once per launch: whether it was not offered yet.
fn offer_once(id: ServerId, key: String) -> bool {
    OFFERED.with(|offered| offered.borrow_mut().insert((id, key)))
}

/// Follows the name a server keeps when this desktop has only made one up,
/// and offers this desktop's name to a server nobody named.
fn adopt_name(id: ServerId, snapshot: &Observation) {
    let Some(info) = &snapshot.server else { return };
    let Some(saved) = registry().with_untracked(|r| r.0.find(id).cloned()) else {
        return;
    };
    match &info.name {
        Some(name) if saved.has_default_name() && *name != saved.name => {
            if let Err(err) = commit(|r| r.rename(id, name)) {
                log::warn!("{err}");
            }
        }
        None if !saved.has_default_name() && offer_once(id, "name".into()) => {
            push_name(id, saved.name, true);
        }
        _ => {}
    }
}

fn push_name(id: ServerId, name: String, only_if_unnamed: bool) {
    let Some(client) = client(id) else { return };
    spawn(async move {
        if let Err(err) = client.name_server(name, only_if_unnamed).await {
            log::warn!("{}", session::redact_keys(err.to_string()));
        }
    });
}

/// Follows the icon a server keeps, fetching its picture, and offers this
/// desktop's icon to a server nobody gave one.
fn adopt_icon(id: ServerId, snapshot: &Observation) {
    let Some(info) = &snapshot.server else { return };
    let cached = icon_cache().with_untracked(|c| c.icons.get(id).clone());
    match Sync::of(&cached, &info.icon) {
        Sync::Keep => {}
        Sync::Adopt(icon) => {
            if let Err(err) = save_icon(id, icon) {
                log::warn!("{err}");
            }
        }
        Sync::Fetch(digest) => {
            if !offer_once(id, digest.clone()) {
                return;
            }
            let Some(client) = client(id) else { return };
            spawn(async move {
                match client.server_picture(digest).await {
                    Ok(Some(png)) if icons::is_picture(&png) => {
                        if let Err(err) = save_icon(id, ServerIcon::Picture(png)) {
                            log::warn!("{err}");
                        }
                    }
                    Ok(_) => {}
                    Err(err) => log::warn!("{}", session::redact_keys(err.to_string())),
                }
            });
        }
        Sync::Carry => {
            if offer_once(id, "icon".into()) {
                push_icon(id, &cached, true);
            }
        }
    }
}

/// Saves `icon` in this desktop's cache.
fn save_icon(id: ServerId, icon: ServerIcon) -> Result<(), String> {
    let store = store()?;
    let mut cache = icon_cache().get_untracked();
    cache.icons.set(&store, id, icon)?;
    icon_cache().set(cache);
    Ok(())
}

/// Gives the server `icon` for every desktop.
fn push_icon(id: ServerId, icon: &ServerIcon, only_if_unset: bool) {
    let Some(client) = client(id) else { return };
    let picture = match icon {
        ServerIcon::Picture(png) => Some(png.clone()),
        _ => None,
    };
    let stored = Stored::from(icon);
    spawn(async move {
        if let Err(err) = client.set_server_icon(stored, picture, only_if_unset).await {
            log::warn!("{}", session::redact_keys(err.to_string()));
        }
    });
}

// ---- Notifications ----

/// A notification to show or take down; `tag` names it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct AlertEvent {
    /// `"show"` or `"close"`.
    pub kind: String,
    /// Its tag (`else-bot:<server>:<bot>`): a newer one with the same tag
    /// replaces it.
    pub tag: String,
    /// Its title, to show.
    pub title: String,
    /// Its text, to show.
    pub body: String,
}

fn post(event: AlertEvent) {
    LISTENERS.with(|listeners| {
        for (_, listener) in listeners.borrow().iter() {
            listener.post(event.clone());
        }
    });
}

/// Hands `server`'s new bot list to its announcer.
fn announce(server: ServerId, bots: &[Bot]) {
    let now = viewing().get_untracked();
    let shown_here = active_id() == Some(server) && now.focused;
    let changes = ANNOUNCERS.with(|a| {
        a.borrow_mut()
            .entry(server)
            .or_default()
            .observe(bots, |bot| shown_here && now.bot == Some(bot))
    });
    for alert in changes.show {
        post(AlertEvent {
            kind: "show".into(),
            tag: alerts::tag(server, alert.bot),
            title: alert.title,
            body: alert.body,
        });
    }
    for bot in changes.close {
        close_alert(server, bot);
    }
}

fn close_alert(server: ServerId, bot: Uuid) {
    post(AlertEvent {
        kind: "close".into(),
        tag: alerts::tag(server, bot),
        ..AlertEvent::default()
    });
}

// ---- The quick switcher's memory ----

fn with_memory<T>(f: impl FnOnce(&mut Memory) -> T) -> T {
    MEMORY.with(|memory| {
        let mut memory = memory.borrow_mut();
        let memory = memory.get_or_insert_with(|| {
            store()
                .map(|store| Memory::load(&store.quick_switcher_path()))
                .unwrap_or_default()
        });
        f(memory)
    })
}

fn remember_bots(server: ServerId, bots: &[Bot]) {
    let listed = switcher::Bot::listed(bots);
    with_memory(|memory| {
        memory.bots.insert(server, listed);
    });
}

fn save_memory() {
    let Ok(store) = store() else { return };
    let path = store.quick_switcher_path();
    if let Err(err) = with_memory(|memory| {
        let saved = registry().with_untracked(|r| r.0.clone());
        memory.bots.retain(|id, _| saved.find(*id).is_some());
        memory.save(&path)
    }) {
        log::warn!("{err}");
    }
}

/// Every saved server in rail order with the bots last seen on it.
fn switcher_index() -> Index {
    let saved = registry().get_untracked().0;
    let active = active_id();
    let live = session::bots().get_untracked();
    let observed = observations().get_untracked();
    let servers = saved
        .servers
        .iter()
        .map(|server| {
            let bots = if Some(server.id) == active && live.loaded {
                switcher::Bot::listed(&live.list)
            } else if let Some(list) = observed.0.get(&server.id).and_then(|o| o.list.as_ref()) {
                switcher::Bot::listed(&list.list)
            } else {
                with_memory(|m| m.bots.get(&server.id).cloned().unwrap_or_default())
            };
            switcher::Server {
                id: server.id,
                name: server.name.clone(),
                bots,
            }
        })
        .collect();
    Index { servers }
}

// ---- What TSX reads ----

/// How the rail draws a server's icon, colours worked out.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct IconFace {
    /// `"device"` (a laptop), `"letters"`, `"pattern"`, `"emoji"` or
    /// `"picture"`.
    pub kind: String,
    /// The letters or the emoji.
    pub text: String,
    /// The tile's fill, a CSS colour.
    pub background: Option<String>,
    /// A CSS gradient drawn over the fill.
    pub gradient: Option<String>,
    /// The text's colour.
    pub foreground: Option<String>,
    /// The border's colour, for a monogram.
    pub border: Option<String>,
    /// The pattern's cells' colour.
    pub cell: Option<String>,
    /// The 5×5 pattern, row by row; empty when none shows.
    pub grid: Vec<bool>,
    /// The picture's file, for a picture.
    pub picture: Option<String>,
}

impl IconFace {
    fn of(face: Face) -> Self {
        Self {
            kind: face.kind.into(),
            text: face.text,
            background: face.background,
            gradient: face.gradient,
            foreground: face.foreground,
            border: face.border,
            cell: face.cell,
            grid: face.grid,
            picture: face.picture.map(|p| p.display().to_string()),
        }
    }
}

/// An icon the owner picks, or the one chosen now.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct IconChoice {
    /// `"default"`, `"letters"`, `"pattern"`, `"emoji"` or `"picture"`.
    pub kind: String,
    /// For letters: `"gradient"` or `"monogram"`.
    pub style: Option<String>,
    /// For letters: one or two, or none to follow the name.
    pub letters: Option<String>,
    /// The colour's hue (0–359), or none to follow the name.
    pub hue: Option<u32>,
    /// For an emoji.
    pub emoji: Option<String>,
}

impl IconChoice {
    fn of(icon: &ServerIcon) -> Self {
        let hue = |hue: &Option<u16>| hue.map(u32::from);
        match icon {
            ServerIcon::Default => Self {
                kind: "default".into(),
                ..Self::default()
            },
            ServerIcon::Letters {
                style,
                letters,
                hue: h,
            } => Self {
                kind: "letters".into(),
                style: Some(
                    match style {
                        LetterStyle::Monogram => "monogram",
                        _ => "gradient",
                    }
                    .into(),
                ),
                letters: letters.clone(),
                hue: hue(h),
                emoji: None,
            },
            ServerIcon::Pattern { hue: h } => Self {
                kind: "pattern".into(),
                hue: hue(h),
                ..Self::default()
            },
            ServerIcon::Emoji { emoji, hue: h } => Self {
                kind: "emoji".into(),
                emoji: Some(emoji.clone()),
                hue: hue(h),
                ..Self::default()
            },
            ServerIcon::Picture(_) => Self {
                kind: "picture".into(),
                ..Self::default()
            },
        }
    }

    /// The icon it names; a picture keeps the one cached as `current`.
    fn icon(&self, current: &ServerIcon) -> Result<ServerIcon, String> {
        let hue = match self.hue {
            Some(hue) if hue >= 360 => return Err(format!("{hue} is not a hue.")),
            hue => hue.map(|h| h as u16),
        };
        Ok(match self.kind.as_str() {
            "default" => ServerIcon::Default,
            "letters" => ServerIcon::Letters {
                style: match self.style.as_deref() {
                    Some("monogram") => LetterStyle::Monogram,
                    _ => LetterStyle::Gradient,
                },
                letters: match self.letters.as_deref().map(str::trim) {
                    None | Some("") => None,
                    Some(raw) => Some(icons::letters(raw).ok_or("Use one or two letters.")?),
                },
                hue,
            },
            "pattern" => ServerIcon::Pattern { hue },
            "emoji" => {
                let emoji = self.emoji.clone().unwrap_or_default();
                icons::cached_icon(Stored::Emoji { emoji, hue }, || None).ok_or("Pick an emoji.")?
            }
            "picture" => match current {
                ServerIcon::Picture(_) => current.clone(),
                _ => return Err("Choose a picture first.".into()),
            },
            other => return Err(format!("{other} is not an icon.")),
        })
    }
}

/// One saved server, as the rail and the Settings pane show it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ServerEntry {
    /// Its id in the registry.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its origin (`https://else.example.com`).
    pub origin: String,
    /// Its host and port, as the app shows its address.
    pub host: String,
    /// It is the server in use.
    pub active: bool,
    /// It is the server this computer's installation runs
    /// (`Servers.setThisComputer`): its default icon is a laptop.
    pub device: bool,
    /// `"checking"`, `"connecting"`, `"online"`, `"offline"`,
    /// `"unauthorized"` or `"incompatible"`.
    pub health: String,
    /// The health in words ("Online", "Sign in needed").
    pub status: String,
    /// Why it is offline.
    pub problem: Option<String>,
    /// Unread replies from bots that are not muted.
    pub unread: u32,
    /// The unread badge's text ("3", "99+"); none without unread replies.
    pub unread_label: Option<String>,
    /// Requests waiting on the owner.
    pub waiting: u32,
    /// Bots whose last task failed or may not have finished.
    pub failed: u32,
    /// The counts are the last known of a server that does not answer.
    pub stale: bool,
    /// "4 unread from 2 bots".
    pub unread_line: Option<String>,
    /// "1 waiting on you".
    pub waiting_line: Option<String>,
    /// Both lines in one, for screen readers.
    pub summary: Option<String>,
    /// Each waiting request ("Writer needs approval"), in bot order.
    pub requests: Vec<String>,
    /// Its number for Primary+1…9, from 1; none past the ninth.
    pub slot: Option<u32>,
    /// How its icon looks.
    pub icon: IconFace,
    /// The icon chosen for it, for the icon editor.
    pub choice: IconChoice,
    /// The version it runs, from its last answer.
    pub version: Option<String>,
    /// Its turns and commands running now; none while it does not answer
    /// or does not say.
    pub working: Option<u32>,
    /// When it last answered, in local time (`Dec 23, 14:05`).
    pub last_seen: Option<String>,
}

/// Why a saved server's address or key may not change from `saved` to
/// `next`: drafts on it would be left on the old one. A new name alone is
/// fine.
fn move_refusal(saved: &Saved, next: &Saved, unsent: bool) -> Option<&'static str> {
    (unsent && saved != next).then_some(
        "This server has unsent drafts or pending messages. Finish them before changing its address or owner token. You can still rename it.",
    )
}

/// Why a saved server may not be removed: drafts on a server not in use,
/// which nothing would show again. The server in use may go; its drafts
/// are on screen and the confirmation names what goes with it.
fn removal_refusal(active: bool, unsent: bool) -> Option<&'static str> {
    (unsent && !active).then_some(
        "This server has unsent drafts or pending messages. Open it and finish them before removing the connection.",
    )
}

/// Why the server a switch opened can't be reached, with the way back.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SwitchFailure {
    /// "Can't reach Studio. Connection refused."
    pub message: String,
    /// The server switched from, to go back to.
    pub back: Option<String>,
    /// "Switch back to Home".
    pub back_label: Option<String>,
}

/// The failure to show for `switch` while `active` is in use and its
/// live connection is `live`; `name` names a saved server.
fn switch_failure(
    switch: Option<Switch>,
    active: Option<ServerId>,
    live: &LiveState,
    name: impl Fn(ServerId) -> Option<String>,
) -> Option<SwitchFailure> {
    let switch = switch.filter(|switch| Some(switch.to) == active)?;
    let error = match live {
        LiveState::Offline(why) => why.clone(),
        LiveState::Unauthorized => "The server rejected the saved owner token.".to_owned(),
        LiveState::Connecting | LiveState::Live => return None,
    };
    let back = switch
        .from
        .filter(|from| *from != switch.to)
        .and_then(|from| Some((from, name(from)?)));
    Some(SwitchFailure {
        message: format!("Can't reach {}. {error}", name(switch.to)?),
        back: back.as_ref().map(|(id, _)| id.to_string()),
        back_label: back.map(|(_, name)| format!("Switch back to {name}")),
    })
}

/// `at` in local time, as a server row says when it was last seen.
fn seen_words(at: chrono::DateTime<chrono::Utc>) -> String {
    at.with_timezone(&chrono::Local)
        .format("%b %d, %H:%M")
        .to_string()
}

/// Whether `host` (`127.0.0.1:7878`) is a loopback address.
fn is_loopback(host: &str) -> bool {
    host.starts_with("127.") || host.starts_with("localhost") || host.starts_with("[::1]")
}

/// Whether the server at `host` is the one this computer's installation
/// runs (`installed`), however its loopback address is spelled: its
/// default icon is a laptop, as on the GPUI desktop. Any other server,
/// a development server on this computer too, shows its initials.
fn is_device(host: &str, installed: Option<&str>) -> bool {
    let port = |host: &str| host.rsplit_once(':').map(|(_, port)| port.to_owned());
    installed.is_some_and(|installed| {
        host == installed
            || (is_loopback(host)
                && is_loopback(installed)
                && port(host).is_some()
                && port(host) == port(installed))
    })
}

fn health_words(health: &Health) -> (&'static str, &'static str, Option<String>) {
    match health {
        Health::Checking => ("checking", "Checking…", None),
        Health::Online => ("online", "Online", None),
        Health::Offline(why) => (
            "offline",
            "Offline",
            Some(session::redact_keys(why.clone())),
        ),
        Health::Unauthorized => ("unauthorized", "Sign in needed", None),
        Health::Incompatible => (
            "incompatible",
            "Unsupported API",
            Some("Unsupported API version. Update the desktop app.".into()),
        ),
    }
}

fn unread(bot: &Bot) -> bool {
    crate::bots::BotRow::of(bot).unread
}

/// The server in use's attention from its live list, once it has one.
fn live_attention() -> Option<Attention> {
    session::bots().with(|bots| bots.loaded.then(|| Attention::of(&bots.list, unread)))
}

fn entries() -> Vec<ServerEntry> {
    let saved = registry().get().0;
    let observed = observations().get();
    let cache = icon_cache().get();
    let active_origin = match session::link().get() {
        Link::Connected(server) => Some(server.profile.origin.as_str().to_owned()),
        Link::None => None,
    };
    let live = session::live_state().get();
    let store = store().ok();
    let installed = this_computer().get().0;
    saved
        .servers
        .iter()
        .enumerate()
        .map(|(at, server)| {
            let active = active_origin.as_deref() == Some(server.profile.origin.as_str());
            let entry = observed.0.get(&server.id);
            let (health, status, problem, online) = if active {
                match &live {
                    LiveState::Connecting => ("connecting", "Connecting…", None, false),
                    LiveState::Live => ("online", "Online", None, true),
                    LiveState::Offline(why) => ("offline", "Offline", Some(why.clone()), false),
                    LiveState::Unauthorized => ("unauthorized", "Sign in needed", None, false),
                }
            } else {
                let health = entry.map(|e| e.health.clone()).unwrap_or_default();
                let (name, words, why) = health_words(&health);
                (name, words, why, health == Health::Online)
            };
            let attention = active
                .then(live_attention)
                .flatten()
                .or_else(|| entry.and_then(|e| e.attention.clone()))
                .unwrap_or_default();
            let host = server.profile.origin.display().to_owned();
            let device = is_device(&host, installed.as_deref());
            let icon = cache.icons.get(server.id);
            let picture = store
                .as_ref()
                .map(|s| s.server_picture_path(server.id))
                .unwrap_or_default();
            ServerEntry {
                id: server.id.to_string(),
                name: server.name.clone(),
                origin: server.profile.origin.as_str().to_owned(),
                host,
                active,
                device,
                health: health.into(),
                status: status.into(),
                problem,
                unread: attention.unread,
                unread_label: (attention.unread > 0)
                    .then(|| Attention::badge(attention.unread as usize)),
                waiting: attention.requests.len() as u32,
                failed: attention.failed,
                stale: !online && !active,
                unread_line: attention.unread_line(),
                waiting_line: attention.waiting_line(),
                summary: attention.summary(),
                requests: attention
                    .requests
                    .iter()
                    .map(|r| format!("{} {}", r.bot, r.ask.phrase()))
                    .collect(),
                slot: (at < 9).then_some(at as u32 + 1),
                icon: IconFace::of(Face::of(icon, &server.name, device, picture)),
                choice: IconChoice::of(icon),
                version: entry.and_then(|e| e.version.clone()),
                working: entry
                    .and_then(|e| e.working)
                    .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
                last_seen: entry.and_then(|e| e.seen).map(seen_words),
            }
        })
        .collect()
}

/// The Dock badge's label across every server that answers.
/// The app icon's badge: the Dock's label on macOS, and the unread count a
/// Linux dock shows (the Unity launcher API has no `!`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DockBadge {
    /// `"3"`, `"99+!"`, `"!"`; none clears it.
    pub label: Option<String>,
    /// Unread replies; 0 clears it.
    pub unread: u32,
}

fn dock_badge() -> DockBadge {
    let saved = registry().get().0;
    let observed = observations().get();
    let active = match session::link().get() {
        Link::Connected(server) => {
            registry().with(|r| find_origin(&r.0, server.profile.origin.as_str()))
        }
        Link::None => None,
    };
    let live = live_attention();
    let counts: Vec<Attention> = saved
        .servers
        .iter()
        .filter_map(|server| {
            if Some(server.id) == active && live.is_some() {
                return live.clone();
            }
            let entry = observed.0.get(&server.id)?;
            (entry.health == Health::Online).then(|| entry.attention.clone())?
        })
        .collect();
    let badge = badge::Badge::of(&counts);
    DockBadge {
        label: badge.label(),
        unread: badge.unread(),
    }
}

/// One row of the quick switcher.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SwitcherRow {
    /// `"server"` or `"bot"`.
    pub kind: String,
    /// The server's id.
    pub server: String,
    /// The bot's id, for a bot.
    pub bot: Option<String>,
    /// The bot's or the server's name.
    pub name: String,
    /// The server's name, for a bot.
    pub server_name: String,
    /// The characters of `name` the query matched, by index.
    pub marks: Vec<u32>,
    /// After the name: "Bot · Home", "Server · Offline".
    pub detail: String,
    /// Its server is in trouble (offline, signed out): the row dims.
    pub dim: bool,
    /// The bot's avatar, as the server names its shape and colour.
    pub avatar_shape: String,
    pub avatar_color: String,
    /// It is selected.
    pub selected: bool,
}

/// The quick switcher, as it shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SwitcherView {
    /// It shows.
    pub open: bool,
    /// What the search holds.
    pub query: String,
    /// The server the search is narrowed to (Tab on a server), by name.
    pub scope: Option<String>,
    /// The search field's placeholder: "Search bots on Studio…" within
    /// a server.
    pub placeholder: String,
    /// Its rows, best first.
    pub rows: Vec<SwitcherRow>,
    /// Over the rows: "Recent" while nothing is typed outside a server.
    pub heading: Option<String>,
    /// What shows in place of rows.
    pub empty: String,
    /// The selected row's index.
    pub selected: u32,
}

/// What a key or a pick in the switcher did.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SwitcherOutcome {
    /// The switcher took the key; the search field must not.
    pub handled: bool,
    /// The switcher closed.
    pub closed: bool,
    /// The server to open, when a row was picked.
    pub server: Option<String>,
    /// The bot to open there, when a bot's row was picked.
    pub bot: Option<String>,
}

fn switcher_view() -> SwitcherView {
    let SwitcherState::Open { query, picker } = switcher_state().get() else {
        return SwitcherView::default();
    };
    let index = untracked(switcher_index);
    let health: HashMap<String, String> = entries()
        .into_iter()
        .map(|entry| (entry.id, entry.health))
        .collect();
    let scoped = picker.scope.is_some();
    let rows: Vec<SwitcherRow> = picker
        .hits
        .iter()
        .enumerate()
        .filter_map(|(at, hit)| {
            let selected = at == picker.selected;
            let marks = hit.name.iter().map(|m| *m as u32).collect();
            let server = index.server(hit.target.server())?;
            let trouble = health
                .get(&server.id.to_string())
                .and_then(|h| switcher::trouble(h));
            let detail = switcher::row_detail(hit.target, &server.name, scoped, trouble);
            Some(match hit.target {
                Target::Server { server: id } => SwitcherRow {
                    kind: "server".into(),
                    server: id.to_string(),
                    name: server.name.clone(),
                    marks,
                    detail,
                    dim: trouble.is_some(),
                    selected,
                    ..SwitcherRow::default()
                },
                Target::Bot { server: id, bot } => {
                    let (s, b) = index.bot(id, bot)?;
                    SwitcherRow {
                        kind: "bot".into(),
                        server: id.to_string(),
                        bot: Some(bot.to_string()),
                        name: b.name.clone(),
                        server_name: s.name.clone(),
                        marks,
                        detail,
                        dim: trouble.is_some(),
                        avatar_shape: crate::tsx::wire_name(&b.avatar.shape),
                        avatar_color: crate::tsx::wire_name(&b.avatar.color),
                        selected,
                    }
                }
            })
        })
        .collect();
    let scope = picker
        .scope
        .and_then(|id| index.server(id).map(|s| s.name.clone()));
    SwitcherView {
        open: true,
        heading: switcher::heading(&query, scoped, rows.len()).map(str::to_owned),
        empty: switcher::empty_text(&query, scoped),
        query,
        placeholder: switcher::placeholder(scope.as_deref()),
        scope,
        rows,
        selected: picker.selected as u32,
    }
}

/// Opens `target`: remembers it among the recents and closes the switcher.
fn pick(target: Target) -> SwitcherOutcome {
    if with_memory(|memory| switcher::remember(&mut memory.recents, target)) {
        save_memory();
    }
    switcher_state().set(SwitcherState::Closed);
    let (server, bot) = match target {
        Target::Server { server } => (server, None),
        Target::Bot { server, bot } => (server, Some(bot.to_string())),
    };
    SwitcherOutcome {
        handled: true,
        closed: true,
        server: Some(server.to_string()),
        bot,
    }
}

/// Starts following the registry, the server in use and its bot list, once.
fn start() {
    if STARTED.replace(true) {
        return;
    }
    if let Ok(store) = store() {
        let cache = match Icons::load(&store) {
            Ok(icons) => IconCache {
                icons,
                problem: None,
            },
            Err(problem) => IconCache {
                icons: Icons::default(),
                problem: Some(problem),
            },
        };
        icon_cache().set(cache);
    }
    Owner::detached().run(|| {
        nsh_core::element::create_root(|| {
            // Each server in use: the registry again (the session saved
            // it) and the monitors' foreground.
            effect(|| {
                let _ = session::link().get();
                untracked(reload);
            });
            // A switch is done once its server goes live.
            effect(|| {
                if session::live_state().get() == LiveState::Live {
                    untracked(|| switched().set(Switched(None)));
                }
            });
            // The server in use announces from its live list.
            effect(|| {
                let bots = session::bots().get();
                if !bots.loaded {
                    return;
                }
                untracked(|| {
                    if let Some(id) = active_id() {
                        remember_bots(id, &bots.list);
                        announce(id, &bots.list);
                    }
                });
            });
        })
    });
}

/// The servers saved on this desktop: the rail, the quick switcher, the
/// Dock badge and the Settings pane.
#[module]
pub struct Servers;

#[module]
impl Servers {
    /// Starts the background monitors of the saved servers and follows the
    /// registry. Call it after `Session.useRegistry`; calling it again does
    /// nothing.
    pub fn start(_cx: &mut ModuleCx) {
        start();
    }

    /// The saved servers in rail order, with each one's health and what
    /// its bots want from the owner, live.
    pub fn list(_cx: &mut ModuleCx) -> Memo<Vec<ServerEntry>> {
        computed(entries)
    }

    /// The app icon's badge, live: unread replies across the servers that
    /// answer, its label with `!` while any has a request waiting or a
    /// failed task.
    pub fn dock_badge(_cx: &mut ModuleCx) -> Memo<DockBadge> {
        computed(dock_badge)
    }

    /// Why the icons file could not be read, live; the rail then shows
    /// generated icons.
    pub fn icons_problem(_cx: &mut ModuleCx) -> Memo<Option<String>> {
        computed(|| icon_cache().with(|c| c.problem.clone()))
    }

    /// Names the server this computer's installation runs (its address,
    /// `127.0.0.1:7878`), as the desktop found it at launch: its default
    /// icon is a laptop. None for no installation.
    pub fn set_this_computer(address: Option<String>, _cx: &mut ModuleCx) {
        this_computer().set(ThisComputer(address.filter(|a| !a.trim().is_empty())));
    }

    /// Checks a saved server again now instead of at its next interval.
    pub fn recheck(id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let id = parse_id(&id, "server")?;
        MONITORS.with(|m| {
            if let Some(running) = m.borrow().get(&id) {
                running.handle.recheck();
            }
        });
        Ok(())
    }

    /// Why the server a switch opened can't be reached, live; none once
    /// it is live, or while it connects.
    pub fn switch_failure(_cx: &mut ModuleCx) -> Memo<Option<SwitchFailure>> {
        computed(|| {
            let live = session::live_state().get();
            let switch = switched().get().0;
            let names = registry().with(|r| {
                r.0.servers
                    .iter()
                    .map(|s| (s.id, s.name.clone()))
                    .collect::<HashMap<_, _>>()
            });
            switch_failure(switch, active_id(), &live, |id| names.get(&id).cloned())
        })
    }

    /// Tries the server a switch could not reach again now.
    pub fn retry_switch(_cx: &mut ModuleCx) {
        session::reconnect_now();
        if let Some(id) = active_id() {
            MONITORS.with(|m| {
                if let Some(running) = m.borrow().get(&id) {
                    running.handle.recheck();
                }
            });
        }
    }

    /// Switches to a saved server: it shows at once, with its last bot list
    /// while its own connection starts. The previous server's drafts stay
    /// in the app.
    pub fn select(id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let id = parse_id(&id, "server")?;
        if active_id() == Some(id) {
            return Ok(());
        }
        let saved = registry()
            .with_untracked(|r| r.0.find(id).cloned())
            .ok_or("This server is no longer saved here.")?;
        let from = active_id();
        session::switch(saved.profile.origin.as_str())?;
        switched().set(Switched(Some(Switch { to: id, from })));
        crate::tsx::reset_list_view();
        let seeded = observations().with_untracked(|o| o.0.get(&id).and_then(|e| e.list.clone()));
        if let Some(list) = seeded {
            session::seed_bots(list);
        }
        Ok(())
    }

    /// Renames a saved server, for every desktop the server tells.
    pub fn rename(id: String, name: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let id = parse_id(&id, "server")?;
        commit(|r| r.rename(id, &name))?;
        let saved = registry().with_untracked(|r| r.0.find(id).map(|s| s.name.clone()));
        if let Some(name) = saved {
            push_name(id, name, false);
        }
        Ok(())
    }

    /// Moves `dragged` to `target`'s place in the rail: after it when moving
    /// down, before it when moving up.
    pub fn reorder(dragged: String, target: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let dragged = parse_id(&dragged, "server")?;
        let target = parse_id(&target, "server")?;
        if dragged == target {
            return Ok(());
        }
        commit(|r| r.reorder(dragged, target))
    }

    /// Moves a server one place up (`by` −1) or down (1) in the rail; at an
    /// end it stays.
    pub fn shift(id: String, by: i32, _cx: &mut ModuleCx) -> Result<(), String> {
        let id = parse_id(&id, "server")?;
        commit(|r| {
            let at = r
                .servers
                .iter()
                .position(|s| s.id == id)
                .ok_or("This saved server no longer exists.")?;
            let to = at
                .checked_add_signed(by as isize)
                .filter(|to| *to < r.servers.len());
            match to {
                Some(to) => {
                    let target = r.servers[to].id;
                    r.reorder(id, target)
                }
                None => Ok(()),
            }
        })
    }

    /// Changes a saved server's name, address or owner key, checking the
    /// address and key against the server first. An empty key keeps the
    /// saved one. The server in use reconnects with them. `unsent` says
    /// the owner has drafts on it, which a new address or key would
    /// strand: then only its name may change.
    pub async fn edit(
        id: String,
        name: String,
        address: String,
        key: String,
        unsent: bool,
    ) -> Result<(), String> {
        let id = parse_id(&id, "server")?;
        let saved = registry()
            .with_untracked(|r| r.0.find(id).cloned())
            .ok_or("This saved server no longer exists.")?;
        let key = kept_key(&key, &saved.profile);
        let checked = session::check_server(&address, &key).await?;
        let next = Saved {
            origin: checked.origin.clone(),
            token: checked.token.clone(),
        };
        if let Some(why) = move_refusal(&saved.profile, &next, unsent) {
            return Err(why.into());
        }
        let was_active = active_id() == Some(id);
        commit(|r| {
            r.upsert(
                Saved {
                    origin: checked.origin.clone(),
                    token: checked.token.clone(),
                },
                Some(name.clone()),
                Some(id),
            )
            .map(drop)
        })?;
        if was_active {
            session::switch(checked.origin.as_str())?;
            crate::tsx::reset_list_view();
        }
        if name.trim() != saved.name {
            push_name(id, name.trim().to_owned(), false);
        }
        Ok(())
    }

    /// Adds a server after checking its address and owner key, and switches
    /// to it; `name` names it (empty: from its address).
    pub async fn add(address: String, key: String, name: String) -> Result<(), String> {
        let checked = session::check_server(&address, &key).await?;
        session::connect(checked.clone())?;
        crate::tsx::reset_list_view();
        reload();
        if !name.trim().is_empty() {
            let id = registry()
                .with_untracked(|r| find_origin(&r.0, checked.origin.as_str()))
                .ok_or("The server was not saved.")?;
            commit(|r| r.rename(id, &name))?;
            push_name(id, name.trim().to_owned(), false);
        }
        Ok(())
    }

    /// Removes a saved server, its downloaded files, its icon and its key.
    /// Removing the server in use opens the next one, if any. `unsent`
    /// says the owner has drafts on it: another server's are refused, as
    /// nothing would show them again.
    pub fn remove(id: String, unsent: bool, _cx: &mut ModuleCx) -> Result<(), String> {
        let id = parse_id(&id, "server")?;
        let saved = registry()
            .with_untracked(|r| r.0.find(id).cloned())
            .ok_or("This saved server no longer exists.")?;
        let active = active_id() == Some(id);
        if let Some(why) = removal_refusal(active, unsent) {
            return Err(why.into());
        }
        if active {
            session::disconnect();
            crate::tsx::reset_list_view();
        } else {
            session::forget_server(saved.profile.origin.as_str())?;
        }
        let store = store()?;
        let mut cache = icon_cache().get_untracked();
        cache.icons.forget(&store, id)?;
        icon_cache().set(cache);
        reload();
        Ok(())
    }

    /// Gives a saved server another icon, for every desktop the server
    /// tells.
    pub fn set_icon(id: String, choice: IconChoice, _cx: &mut ModuleCx) -> Result<(), String> {
        let id = parse_id(&id, "server")?;
        let current = icon_cache().with_untracked(|c| c.icons.get(id).clone());
        let icon = choice.icon(&current)?;
        save_icon(id, icon.clone())?;
        push_icon(id, &icon, false);
        Ok(())
    }

    /// How `choice` would look for saved server `id`, for the icon
    /// editor's preview; `picture`, a picked picture not saved yet (a
    /// 128-pixel square PNG), shows instead.
    pub fn preview(
        id: String,
        choice: IconChoice,
        picture: Option<Vec<u8>>,
    ) -> Result<IconFace, String> {
        use base64::Engine as _;
        let id = parse_id(&id, "server")?;
        if let Some(png) = picture {
            return Ok(IconFace {
                kind: "picture".into(),
                picture: Some(format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(png)
                )),
                ..IconFace::default()
            });
        }
        let saved = registry()
            .with_untracked(|r| r.0.find(id).cloned())
            .ok_or("This saved server no longer exists.")?;
        let current = icon_cache().with_untracked(|c| c.icons.get(id).clone());
        let icon = choice.icon(&current)?;
        let device = is_device(
            saved.profile.origin.display(),
            this_computer().get_untracked().0.as_deref(),
        );
        let path = store()
            .map(|s| s.server_picture_path(id))
            .unwrap_or_default();
        Ok(IconFace::of(Face::of(&icon, &saved.name, device, path)))
    }

    /// Gives a saved server a picture: a 128-pixel square PNG.
    pub fn set_picture(id: String, png: Vec<u8>, _cx: &mut ModuleCx) -> Result<(), String> {
        let id = parse_id(&id, "server")?;
        let icon = ServerIcon::Picture(png);
        save_icon(id, icon.clone())?;
        push_icon(id, &icon, false);
        Ok(())
    }

    /// The colours the icon editor offers besides the name's, as hues.
    pub fn hues() -> Vec<u32> {
        icons::HUES.iter().map(|h| u32::from(*h)).collect()
    }

    /// A hue's colour as the icon editor's swatch shows it.
    pub fn swatch(hue: u32) -> String {
        icons::hsla((hue % 360) as u16, 0.68, 0.58, 1.)
    }

    /// The emoji the icon editor offers.
    pub fn emoji() -> Vec<String> {
        icons::EMOJI.iter().map(|e| (*e).to_owned()).collect()
    }

    /// Says which bot's conversation shows (none for none) and whether the
    /// window has the keyboard: replies the owner is reading need no
    /// notification.
    pub fn set_viewing(
        bot: Option<String>,
        focused: bool,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let bot = bot.map(|b| parse_id(&b, "bot")).transpose()?;
        viewing().set(Viewing { bot, focused });
        Ok(())
    }

    /// Calls `listener` with each notification to show or take down, for
    /// new replies and asks on every saved server.
    pub fn on_alert(#[args(event)] listener: Callback<AlertEvent>) -> Stop {
        let id = NEXT_LISTENER.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        LISTENERS.with(|l| l.borrow_mut().push((id, listener)));
        Stop::new(move || LISTENERS.with(|l| l.borrow_mut().retain(|(i, _)| *i != id)))
    }

    /// The server and bot a notification's tag names, as `[server, bot]`.
    pub fn parse_tag(tag: String) -> Option<Vec<String>> {
        alerts::parse_tag(&tag).map(|(s, b)| vec![s.to_string(), b.to_string()])
    }

    /// Opens the quick switcher, its recents first.
    pub fn open_switcher(_cx: &mut ModuleCx) {
        let mut picker = Picker::default();
        let recents = with_memory(|m| m.recents.clone());
        picker.refresh(&switcher_index(), "", &recents);
        switcher_state().set(SwitcherState::Open {
            query: String::new(),
            picker,
        });
    }

    /// Closes the quick switcher.
    pub fn close_switcher(_cx: &mut ModuleCx) {
        switcher_state().set(SwitcherState::Closed);
    }

    /// The quick switcher, live.
    pub fn switcher(_cx: &mut ModuleCx) -> Memo<SwitcherView> {
        computed(switcher_view)
    }

    /// Searches the quick switcher for `query`.
    pub fn switcher_search(query: String, _cx: &mut ModuleCx) {
        let recents = with_memory(|m| m.recents.clone());
        let index = switcher_index();
        switcher_state().update(|state| {
            if let SwitcherState::Open { query: q, picker } = state {
                picker.refresh(&index, &query, &recents);
                *q = query;
            }
        });
    }

    /// Selects row `index` (the pointer moved over it).
    pub fn switcher_hover(index: u32, _cx: &mut ModuleCx) {
        switcher_state().update(|state| {
            if let SwitcherState::Open { picker, .. } = state {
                picker.select(index as usize);
            }
        });
    }

    /// Opens row `index`.
    pub fn switcher_pick(index: u32, _cx: &mut ModuleCx) -> SwitcherOutcome {
        let target = switcher_state().with_untracked(|state| match state {
            SwitcherState::Open { picker, .. } => {
                picker.hits.get(index as usize).map(|hit| hit.target)
            }
            SwitcherState::Closed => None,
        });
        target.map(pick).unwrap_or_default()
    }

    /// A key pressed in the switcher's search: `"down"`, `"up"`,
    /// `"enter"`, `"escape"`, `"tab"` or `"backspace"`.
    pub fn switcher_key(key: String, _cx: &mut ModuleCx) -> Result<SwitcherOutcome, String> {
        let key = match key.as_str() {
            "down" => Key::Down,
            "up" => Key::Up,
            "enter" => Key::Enter,
            "escape" => Key::Escape,
            "tab" => Key::Tab,
            "backspace" => Key::Backspace,
            other => return Err(format!("{other} is not a switcher key.")),
        };
        let SwitcherState::Open { query, mut picker } = switcher_state().get_untracked() else {
            return Ok(SwitcherOutcome::default());
        };
        let outcome = picker.press(key, query.is_empty());
        let handled = SwitcherOutcome {
            handled: true,
            ..SwitcherOutcome::default()
        };
        Ok(match outcome {
            Outcome::Pass => SwitcherOutcome::default(),
            Outcome::Moved => {
                switcher_state().set(SwitcherState::Open { query, picker });
                handled
            }
            Outcome::Rescoped => {
                let recents = with_memory(|m| m.recents.clone());
                picker.refresh(&switcher_index(), "", &recents);
                switcher_state().set(SwitcherState::Open {
                    query: String::new(),
                    picker,
                });
                handled
            }
            Outcome::Open(target) => pick(target),
            Outcome::Close => {
                switcher_state().set(SwitcherState::Closed);
                SwitcherOutcome {
                    handled: true,
                    closed: true,
                    ..SwitcherOutcome::default()
                }
            }
        })
    }

    /// Remembers that the owner opened a server or one of its bots, so the
    /// switcher lists it among the recents.
    pub fn remember(server: String, bot: Option<String>, _cx: &mut ModuleCx) -> Result<(), String> {
        let server = parse_id(&server, "server")?;
        let target = match bot {
            Some(bot) => Target::Bot {
                server,
                bot: parse_id(&bot, "bot")?,
            },
            None => Target::Server { server },
        };
        // The bot shown is remembered as the GPUI app does, on each
        // selection: saved only when it was not first already.
        if with_memory(|memory| switcher::remember(&mut memory.recents, target)) {
            save_memory();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_choice_names_the_icon_and_refuses_what_it_cannot_be() {
        let letters = IconChoice {
            kind: "letters".into(),
            style: Some("monogram".into()),
            letters: Some(" q ".into()),
            hue: Some(195),
            emoji: None,
        };
        assert_eq!(
            letters.icon(&ServerIcon::Default),
            Ok(ServerIcon::Letters {
                style: LetterStyle::Monogram,
                letters: Some("q".into()),
                hue: Some(195),
            })
        );
        assert_eq!(
            IconChoice::of(&letters.icon(&ServerIcon::Default).unwrap()),
            IconChoice {
                letters: Some("q".into()),
                ..letters.clone()
            }
        );
        let follow = IconChoice {
            letters: Some("".into()),
            hue: None,
            ..letters
        };
        assert_eq!(
            follow.icon(&ServerIcon::Default),
            Ok(ServerIcon::Letters {
                style: LetterStyle::Monogram,
                letters: None,
                hue: None,
            })
        );
        let too_many = IconChoice {
            kind: "letters".into(),
            letters: Some("abc".into()),
            ..IconChoice::default()
        };
        assert_eq!(
            too_many.icon(&ServerIcon::Default),
            Err("Use one or two letters.".into())
        );
        let bad_hue = IconChoice {
            kind: "pattern".into(),
            hue: Some(400),
            ..IconChoice::default()
        };
        assert_eq!(
            bad_hue.icon(&ServerIcon::Default),
            Err("400 is not a hue.".into())
        );
        let picture = IconChoice {
            kind: "picture".into(),
            ..IconChoice::default()
        };
        assert_eq!(
            picture.icon(&ServerIcon::Default),
            Err("Choose a picture first.".into())
        );
        let no_emoji = IconChoice {
            kind: "emoji".into(),
            ..IconChoice::default()
        };
        assert_eq!(
            no_emoji.icon(&ServerIcon::Default),
            Err("Pick an emoji.".into())
        );
    }

    fn saved(origin: &str, key: char) -> Saved {
        Saved::parse(origin, &key.to_string().repeat(43)).unwrap()
    }

    #[test]
    fn monitors_restart_for_a_changed_key_or_address_and_end_with_their_server() {
        let mut registry = ServerRegistry::default();
        let studio = registry
            .upsert(saved("https://studio.example", 'A'), None, None)
            .unwrap();
        let home = registry
            .upsert(saved("https://home.example", 'B'), None, None)
            .unwrap();
        let running: HashMap<ServerId, Saved> = HashMap::from([
            (studio, saved("https://studio.example", 'A')),
            (home, saved("https://home.example", 'B')),
        ]);
        // Rejected: nothing changed; each goes on, the one in use in front.
        assert_eq!(
            plan(&registry, &running, Some(home)),
            Plan {
                keep: vec![(studio, false), (home, true)],
                ..Plan::default()
            }
        );
        // An edit gives the studio a new key; a new server is added.
        registry
            .upsert(saved("https://studio.example", 'C'), None, Some(studio))
            .unwrap();
        let lab = registry
            .upsert(saved("https://lab.example", 'D'), None, None)
            .unwrap();
        assert_eq!(
            plan(&registry, &running, Some(home)),
            Plan {
                end: vec![studio],
                keep: vec![(home, true)],
                start: vec![(studio, false), (lab, false)],
            }
        );
        // An edit moves the home server to another address; it is in use.
        registry
            .upsert(saved("https://home2.example", 'B'), None, Some(home))
            .unwrap();
        let plan_home = plan(&registry, &running, Some(home));
        assert!(plan_home.end.contains(&home));
        assert!(plan_home.start.contains(&(home, true)));
        // Removed: its monitor ends and none starts.
        registry.remove(home).unwrap();
        let removed = plan(&registry, &running, None);
        assert!(removed.end.contains(&home));
        assert!(!removed.start.iter().any(|(id, _)| *id == home));
        assert!(!removed.keep.iter().any(|(id, _)| *id == home));
    }

    #[test]
    fn an_edit_without_a_key_keeps_the_saved_one() {
        let studio = saved("https://studio.example", 'A');
        assert_eq!(kept_key("  ", &studio), "A".repeat(43));
        assert_eq!(
            kept_key(&format!(" {} ", "B".repeat(43)), &studio),
            "B".repeat(43)
        );
    }

    #[test]
    fn unsent_drafts_keep_a_servers_address_and_key_and_another_server_saved() {
        let studio = saved("https://studio.example", 'A');
        let moved = saved("https://lab.example", 'A');
        let rekeyed = saved("https://studio.example", 'B');
        // Without drafts anything may change.
        assert_eq!(move_refusal(&studio, &moved, false), None);
        // With them a rename (the same address and key) still saves; a new
        // address or key is refused.
        assert_eq!(move_refusal(&studio, &studio.clone(), true), None);
        let refused = Some(
            "This server has unsent drafts or pending messages. Finish them before changing its address or owner token. You can still rename it.",
        );
        assert_eq!(move_refusal(&studio, &moved, true), refused);
        assert_eq!(move_refusal(&studio, &rekeyed, true), refused);
        // Removing: the server in use may go; another with drafts may not.
        assert_eq!(removal_refusal(true, true), None);
        assert_eq!(removal_refusal(false, false), None);
        assert_eq!(
            removal_refusal(false, true),
            Some(
                "This server has unsent drafts or pending messages. Open it and finish them before removing the connection."
            )
        );
    }

    #[test]
    fn a_switch_that_cannot_reach_its_server_says_so_with_the_way_back() {
        let (home, studio) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let name = |id: ServerId| Some(if id == home { "Home" } else { "Studio" }.to_owned());
        let switch = Some(Switch {
            to: studio,
            from: Some(home),
        });
        let offline = LiveState::Offline("Connection refused.".into());
        assert_eq!(
            switch_failure(switch, Some(studio), &offline, name),
            Some(SwitchFailure {
                message: "Can't reach Studio. Connection refused.".into(),
                back: Some(home.to_string()),
                back_label: Some("Switch back to Home".into()),
            })
        );
        // While it connects, once it is live, or once another server is
        // in use, nothing shows.
        assert_eq!(
            switch_failure(switch, Some(studio), &LiveState::Connecting, name),
            None
        );
        assert_eq!(
            switch_failure(switch, Some(studio), &LiveState::Live, name),
            None
        );
        assert_eq!(switch_failure(switch, Some(home), &offline, name), None);
        assert_eq!(switch_failure(None, Some(studio), &offline, name), None);
        // A first server has no way back.
        let first = Some(Switch {
            to: studio,
            from: None,
        });
        let failure = switch_failure(first, Some(studio), &LiveState::Unauthorized, name).unwrap();
        assert_eq!(
            failure.message,
            "Can't reach Studio. The server rejected the saved owner token."
        );
        assert_eq!((failure.back, failure.back_label), (None, None));
    }

    #[test]
    fn only_the_installations_server_is_this_computers() {
        let installed = Some("127.0.0.1:7878");
        assert!(is_device("127.0.0.1:7878", installed));
        assert!(
            is_device("localhost:7878", installed),
            "the same port, spelled another way"
        );
        assert!(is_device("[::1]:7878", installed));
        assert!(
            !is_device("127.0.0.1:51991", installed),
            "a development server"
        );
        assert!(!is_device("100.93.170.39:7878", installed));
        assert!(!is_device("else.example.com", installed));
        assert!(!is_device("127.0.0.1:7878", None), "no installation here");
    }
}
