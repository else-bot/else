//! What TSX sees of the local installation, its server and the updaters.
//! The launch is discovered once per process, from this process's
//! environment and executable, as the GPUI app does at start.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::UNIX_EPOCH;

use else_client::api::Client;
use else_client::origin::OwnerToken;
use else_client::registry::{Profile, ServerId, ServerRegistry};
use nsh_core::prelude::*;
use tokio::sync::{oneshot, watch};

use crate::launch::{KeyState, Launch, Limits, LocalServer, NoLocal, Phase, Step, this_machine};
use crate::local::{Attempt, Card};
use crate::runtime;
use crate::updates::row::{self, ServerFacts, ServerUpdate};
use crate::updates::{self, Commands, Component, Snapshot, pane};
use crate::window_frame::{self, Rect, Screen};

fn launch() -> &'static Launch {
    static LAUNCH: OnceLock<Launch> = OnceLock::new();
    LAUNCH.get_or_init(|| {
        let exe = std::env::current_exe().ok();
        Launch::discover(crate::launch::launch_settings(), exe.as_deref())
    })
}

/// The server on this machine the welcome screen offers.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct LocalInfo {
    /// Its address without `http://`, as the card shows it.
    pub address: String,
    /// An installed server the app may start (`Local server`); otherwise
    /// a development server it only connects to.
    pub managed: bool,
}

/// Why there is no local server, as the welcome screen says it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct NoLocalInfo {
    pub title: String,
    pub text: String,
}

/// What this process found on the machine at launch.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct LaunchInfo {
    /// `this Mac` or `this machine`.
    pub here: String,
    /// The local server, if there is one to offer.
    pub local: Option<LocalInfo>,
    /// Why there is none, otherwise.
    pub missing: Option<NoLocalInfo>,
    /// The remote form's address from a launcher that names a server
    /// elsewhere (`ELSE_API_URL`).
    pub seed_address: Option<String>,
    /// The remote form's owner key from that launcher.
    pub seed_key: Option<String>,
    /// The saved server in use is this installed server with its current
    /// key: opening the app starts it again instead of only connecting.
    pub owns_saved: bool,
    /// The desktop profile (`…/desktop.json`) for `Session.useRegistry`,
    /// found from the same settings; none when there is no place for one
    /// (`Session.desktopProfile` then says why).
    pub profile: Option<String>,
}

/// The local card while the welcome screen shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct LocalCard {
    /// `connecting`, `starting` or `waiting` while an attempt runs.
    pub phase: Option<String>,
    /// Why the last attempt failed.
    pub problem: Option<String>,
    /// `loaded`, `missing` or `unreadable`.
    pub key: String,
    /// Why the key cannot be used, when it is unreadable.
    pub key_problem: Option<String>,
}

/// The local server's address and owner key once it answered: what
/// `Session.useServer` saves.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct LocalProfile {
    pub address: String,
    pub key: String,
}

fn missing(why: &NoLocal) -> NoLocalInfo {
    let here = this_machine();
    let (title, text) = match why {
        NoLocal::AppOnly => (
            "No server on this machine",
            format!(
                "Only the app is installed on {here}. Connect to your server on another machine, \
                 or add a local server with: elsebot update --both"
            ),
        ),
        NoLocal::NotInstalled => (
            "No local server found",
            format!("else.bot's server is not installed on {here}. Connect to a server elsewhere."),
        ),
        NoLocal::Explicit => (
            "No local server configured",
            "This session names no server on this machine. Connect to a server.".to_owned(),
        ),
        NoLocal::Refused(why) => ("The local installation cannot be used", why.clone()),
    };
    NoLocalInfo {
        title: title.to_owned(),
        text,
    }
}

fn card() -> Signal<Card> {
    global::<Card>()
}

thread_local! {
    /// Dropping it abandons the running attempt at once.
    static ABANDON: RefCell<Option<oneshot::Sender<()>>> = const { RefCell::new(None) };
}

/// `text` without the local owner key, for an error the server, a proxy
/// or the client may have quoted a request in, before TSX sees it.
fn redact(text: String, token: &OwnerToken) -> String {
    text.replace(token.expose(), "<owner key>")
}

/// Shows attempt `revision`'s phases on the card until it ends; its
/// outcome, or none once it was abandoned or another attempt replaced it.
async fn follow_attempt(
    revision: u64,
    mut steps: tokio::sync::mpsc::Receiver<Step>,
    mut abandoned: oneshot::Receiver<()>,
) -> Option<Result<(), String>> {
    loop {
        let step = tokio::select! {
            step = steps.recv() => step,
            _ = &mut abandoned => return None,
        };
        match step {
            Some(Step::Phase(phase)) => {
                let mut current = false;
                card().update(|card| current = card.progress(revision, phase));
                if !current {
                    return None;
                }
            }
            Some(Step::Done(result)) => return Some(result.map_err(|err| err.to_string())),
            None => return Some(Err("The local connection was interrupted.".into())),
        }
    }
}

fn key_state(local: &LocalServer) -> KeyState {
    LocalServer::key_state(&local.key())
}

/// The installation on this machine and its local server.
#[module]
pub struct Local;

#[module]
impl Local {
    /// What this process found on the machine at launch.
    pub fn discover() -> LaunchInfo {
        let launch = launch();
        let (local, missing) = match &launch.local {
            Ok(local) => (
                Some(LocalInfo {
                    address: local
                        .origin()
                        .as_str()
                        .trim_start_matches("http://")
                        .to_owned(),
                    managed: local.manages_service(),
                }),
                None,
            ),
            Err(why) => (None, Some(missing(why))),
        };
        let owns_saved = match (&launch.local, &launch.store) {
            (Ok(local), Ok(store)) => store.load().ok().is_some_and(|registry| {
                registry
                    .selected
                    .and_then(|id| registry.find(id))
                    .is_some_and(|saved| local.owns(&saved.profile))
            }),
            _ => false,
        };
        LaunchInfo {
            here: this_machine().to_owned(),
            local,
            missing,
            seed_address: launch
                .remote_seed
                .as_ref()
                .map(|seed| seed.origin.clone())
                .filter(|origin| !origin.is_empty()),
            seed_key: launch
                .remote_seed
                .as_ref()
                .and_then(|seed| seed.token.as_ref())
                .map(|token| token.expose().to_owned()),
            owns_saved,
            profile: launch
                .store
                .as_ref()
                .ok()
                .map(|store| store.path().display().to_string()),
        }
    }

    /// The local card, live.
    pub fn card(_cx: &mut ModuleCx) -> Memo<LocalCard> {
        if let Ok(local) = &launch().local
            && card().with_untracked(|card| card.key.is_none())
        {
            let key = key_state(local);
            card().update(|card| card.key = Some(key));
        }
        computed(|| {
            card().with(|card| {
                let (key, key_problem) = match &card.key {
                    Some(KeyState::Loaded) => ("loaded", None),
                    Some(KeyState::Unreadable(why)) => ("unreadable", Some(why.clone())),
                    Some(KeyState::Missing) | None => ("missing", None),
                };
                let (phase, problem) = match &card.attempt {
                    Attempt::Idle => (None, None),
                    Attempt::Running { phase, .. } => (
                        Some(match phase {
                            Phase::Connecting => "connecting",
                            Phase::Starting => "starting",
                            Phase::Waiting => "waiting",
                        }),
                        None,
                    ),
                    Attempt::Failed(why) => (None, Some(why.clone())),
                };
                LocalCard {
                    phase: phase.map(str::to_owned),
                    problem,
                    key: key.to_owned(),
                    key_problem,
                }
            })
        })
    }

    /// Connects to the local server, starting an installed one that does
    /// not answer and waiting for it; resolves with its address and key
    /// for `Session.useServer`, or `null` when the attempt was abandoned
    /// or another one is running. Rejects with what went wrong, which the
    /// card says too.
    pub async fn start() -> Result<Option<LocalProfile>, String> {
        let local = match &launch().local {
            Ok(local) => local.clone(),
            Err(why) => return Err(missing(why).text),
        };
        let key = local.key();
        let token = match key {
            Ok(token) => token,
            Err(err) => {
                card().update(|card| card.refuse(LocalServer::key_state(&Err(err.clone())), &err));
                return Err(err.to_string());
            }
        };
        let mut revision = None;
        card().update(|card| revision = card.begin(KeyState::Loaded));
        let Some(revision) = revision else {
            return Ok(None);
        };
        let client = match Client::new(local.origin().clone(), &token, runtime::handle().clone()) {
            Ok(client) => Arc::new(client),
            Err(why) => {
                let why = redact(why, &token);
                card().update(|card| {
                    card.finish(revision, KeyState::Loaded, Err(why.clone()));
                });
                return Err(why);
            }
        };
        let (abandon, abandoned) = oneshot::channel();
        ABANDON.with(|slot| *slot.borrow_mut() = Some(abandon));
        let steps = local.connect(client, runtime::handle(), Limits::default());
        let Some(outcome) = follow_attempt(revision, steps, abandoned).await else {
            return Ok(None);
        };
        let outcome = outcome.map_err(|why| redact(why, &token));
        let key = key_state(&local);
        let mut current = false;
        card().update(|card| current = card.finish(revision, key, outcome.clone()));
        if !current {
            return Ok(None);
        }
        outcome.map(|()| {
            Some(LocalProfile {
                address: local.origin().as_str().to_owned(),
                key: token.expose().to_owned(),
            })
        })
    }

    /// Abandons the attempt running, if any, and forgets the last failure:
    /// the owner went to the remote form.
    pub fn abandon(_cx: &mut ModuleCx) {
        ABANDON.with(|slot| drop(slot.borrow_mut().take()));
        card().update(Card::abandon);
    }
}

/// One updater's state, as the Settings Updates pane shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct UpdatePane {
    pub heading: String,
    pub heading_detail: String,
    pub title: String,
    pub description: String,
    /// The status icon's name (`check`, `download`, `triangle-alert`, …).
    pub icon: String,
    /// `muted`, `foreground`, `success`, `warning` or `danger`.
    pub tone: String,
    /// A spinner instead of the icon.
    pub loading: bool,
    pub versions: Option<String>,
    pub primary: Option<UpdateAction>,
    pub blocker: Option<UpdateNotice>,
    /// The installer's output, without terminal escapes.
    pub output: String,
    pub output_relevant: bool,
    pub output_opens: bool,
    pub output_status: String,
    /// The operation's kind: the pane's output toggle starts over when it
    /// changes.
    pub operation: String,
    /// `Stable releases` or `Dev builds of main`; none when this copy's
    /// updates are managed elsewhere.
    pub source: Option<String>,
    /// When releases were last checked, in milliseconds since 1970.
    pub checked_at: Option<f64>,
    /// Nothing is installing or restarting.
    pub idle: bool,
    pub checking: bool,
    /// The app's restart is scheduled: the app quits so it can reopen.
    pub restart_scheduled: bool,
}

/// The pane's one primary action.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct UpdateAction {
    pub label: String,
    /// `check`, `install` or `restart`.
    pub action: String,
    pub disabled: bool,
}

/// Why an available update waits.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct UpdateNotice {
    pub label: String,
    pub detail: String,
    pub icon: String,
    pub tone: String,
}

fn icon_name(icon: pane::Icon) -> &'static str {
    match icon {
        pane::Icon::ShieldCheck => "shield-check",
        pane::Icon::RefreshCw => "refresh-cw",
        pane::Icon::Check => "check",
        pane::Icon::TriangleAlert => "triangle-alert",
        pane::Icon::RotateCw => "rotate-cw",
        pane::Icon::Download => "download",
        pane::Icon::Laptop => "laptop",
        pane::Icon::Clock => "clock",
    }
}

fn tone_name(tone: pane::Tone) -> &'static str {
    match tone {
        pane::Tone::Muted => "muted",
        pane::Tone::Foreground => "foreground",
        pane::Tone::Success => "success",
        pane::Tone::Warning => "warning",
        pane::Tone::Danger => "danger",
    }
}

fn operation_name(operation: &updates::Operation) -> &'static str {
    use updates::Operation as O;
    match operation {
        O::Idle => "idle",
        O::Preparing => "preparing",
        O::Installing => "installing",
        O::Ready { .. } => "ready",
        O::Failed(_) => "failed",
        O::Unconfirmed(_) => "unconfirmed",
        O::PastFailure(_) => "pastFailure",
        O::Restarting => "restarting",
        O::RestartScheduled => "restartScheduled",
        O::RestartFailed(_) => "restartFailed",
    }
}

/// What an updater is for: `app`, `server` (the local installation's) or
/// a saved server's origin.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Target {
    App,
    LocalServer,
    Remote(String),
}

impl Target {
    fn parse(target: &str) -> Self {
        match target {
            "app" => Self::App,
            "server" => Self::LocalServer,
            origin => Self::Remote(origin.to_owned()),
        }
    }
}

fn update_pane(snapshot: &Snapshot, target: &Target, name: Option<&str>) -> UpdatePane {
    let running = format!("v{}", env!("ELSE_VERSION"));
    let (kind, installed, remote) = match target {
        Target::App => (pane::Target::App, Some(running.as_str()), false),
        Target::LocalServer => (pane::Target::Server, snapshot.installed.as_deref(), false),
        Target::Remote(_) => (pane::Target::Server, snapshot.installed.as_deref(), true),
    };
    let view = pane::pane(
        snapshot,
        kind,
        name.unwrap_or("The server"),
        installed,
        remote,
    );
    UpdatePane {
        heading: view.heading.to_owned(),
        heading_detail: view.heading_detail.to_owned(),
        title: view.status.title,
        description: view.status.description,
        icon: icon_name(view.status.icon).to_owned(),
        tone: tone_name(view.status.tone).to_owned(),
        loading: view.loading,
        versions: view.versions,
        primary: view.primary.map(|primary| UpdateAction {
            label: primary.label,
            action: match primary.action {
                pane::Action::Check => "check",
                pane::Action::Install => "install",
                pane::Action::Restart => "restart",
            }
            .to_owned(),
            disabled: primary.disabled,
        }),
        blocker: view.blocker.map(|notice| UpdateNotice {
            label: notice.label.to_owned(),
            detail: notice.detail,
            icon: icon_name(notice.icon).to_owned(),
            tone: tone_name(notice.tone).to_owned(),
        }),
        output: snapshot.output.clone(),
        output_relevant: view.output_relevant,
        output_opens: view.output_opens,
        output_status: view.output_status.to_owned(),
        operation: operation_name(&snapshot.operation).to_owned(),
        source: view.source.map(str::to_owned),
        checked_at: snapshot
            .checked_at
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map(|since| since.as_millis() as f64),
        idle: view.idle,
        checking: matches!(snapshot.check, updates::Check::Checking),
        restart_scheduled: matches!(snapshot.operation, updates::Operation::RestartScheduled),
    }
}

struct Updater {
    /// The saved server a remote updater asks, as it was when it started:
    /// a key edit or a removal ends it.
    server: Option<(ServerId, Profile)>,
    commands: Commands,
    states: watch::Receiver<Snapshot>,
    /// The task copying its snapshots into [`Snapshots`]; it ends with the
    /// screen that last watched it.
    bridge: Option<Spawned<()>>,
    /// The rail's copy of its snapshots, under its own owner: it runs while
    /// the updater does, whatever view asked for it.
    follower: Option<Owner>,
}

/// Every watched updater's latest snapshot, by target.
#[derive(Clone, Default)]
struct Snapshots(HashMap<Target, Snapshot>);

thread_local! {
    static UPDATERS: RefCell<HashMap<Target, Updater>> = RefCell::new(HashMap::new());
}

fn start_updater(target: &Target) -> Result<Updater, String> {
    let handle = runtime::handle();
    let mut server = None;
    let (commands, states) = match target {
        Target::App => updates::start_component(launch(), Component::App, handle),
        Target::LocalServer => updates::start_component(launch(), Component::Server, handle),
        Target::Remote(origin) => {
            let store = launch().store.clone()?;
            let registry = store.load()?;
            let wanted = else_client::registry::Origin::parse(origin)?;
            let saved = registry
                .servers
                .iter()
                .find(|saved| saved.profile.origin == wanted)
                .ok_or_else(|| format!("{origin} is not a saved server."))?;
            let client = Client::new(
                saved.profile.origin.clone(),
                &saved.profile.token,
                handle.clone(),
            )?;
            server = Some((saved.id, saved.profile.clone()));
            updates::start_remote(Arc::new(client), handle)
        }
    };
    Ok(Updater {
        server,
        commands,
        states,
        bridge: None,
        follower: None,
    })
}

/// Whether an updater still asks the server it started for: the app's
/// and the local installation's always do; a remote one while its server
/// is saved under the same id with the same address and key.
fn still_saved(server: &Option<(ServerId, Profile)>, registry: &ServerRegistry) -> bool {
    match server {
        None => true,
        Some((id, profile)) => registry
            .find(*id)
            .is_some_and(|saved| saved.profile == *profile),
    }
}

/// Ends the remote updaters whose server was removed or whose address or
/// key changed, and forgets their snapshots; the next watch starts anew
/// with the saved key, as the GPUI app drops views whose profile changed.
fn sync_updaters() -> Result<(), String> {
    let registry = launch().store.clone()?.load()?;
    let ended: Vec<(Target, Updater)> = UPDATERS.with(|updaters| {
        let mut updaters = updaters.borrow_mut();
        let stale: Vec<Target> = updaters
            .iter()
            .filter(|(_, updater)| !still_saved(&updater.server, &registry))
            .map(|(target, _)| target.clone())
            .collect();
        stale
            .into_iter()
            .filter_map(|target| updaters.remove(&target).map(|updater| (target, updater)))
            .collect()
    });
    if ended.is_empty() {
        return Ok(());
    }
    global::<Snapshots>().update(|all| {
        for (target, _) in &ended {
            all.0.remove(target);
        }
    });
    // Dropping its commands and its last snapshot receiver ends the actor.
    let mut followed = Vec::new();
    for (target, mut updater) in ended {
        if let Some(bridge) = updater.bridge.take() {
            bridge.cancel();
        }
        if let Some(follower) = updater.follower.take() {
            follower.dispose();
            followed.push(target);
        }
    }
    // The rail and the server rows keep following a server whose key
    // changed: its updater starts again with the saved key. A removed
    // one's does not.
    for target in followed {
        if let Err(why) = follow_target(&target) {
            log::info!("{why}");
        }
    }
    Ok(())
}

/// Whose updater tells about the saved server at `origin`: the local
/// installation's when it owns that server, as GPUI's `managed_server`.
fn server_target(origin: &str) -> Result<Target, String> {
    let wanted = else_client::registry::Origin::parse(origin)?;
    let registry = launch().store.clone()?.load()?;
    let saved = registry
        .servers
        .iter()
        .find(|saved| saved.profile.origin == wanted)
        .ok_or_else(|| format!("{origin} is not a saved server."))?;
    let managed = launch()
        .updates
        .as_ref()
        .ok()
        .and_then(|installation| installation.server())
        .is_some_and(|server| server.owns(&saved.profile));
    Ok(if managed {
        Target::LocalServer
    } else {
        Target::Remote(origin.to_owned())
    })
}

/// Whether a server's last check offers it a newer release: the rail's
/// update arrow, as GPUI's `ReleaseStatus::Available`.
fn update_available(snapshot: &Snapshot) -> bool {
    matches!(snapshot.check, updates::Check::Available { .. })
}

/// Starts the updater for the saved server at `origin`, if need be, and
/// keeps its snapshots in [`Snapshots`] while it runs, whatever view asked
/// for it: a rebuilt rail icon or row keeps what it showed. Its target.
fn follow_server(origin: &str) -> Result<Target, String> {
    let target = server_target(origin)?;
    if let Err(why) = sync_updaters() {
        log::warn!("{why}");
    }
    follow_target(&target)?;
    Ok(target)
}

fn follow_target(target: &Target) -> Result<(), String> {
    let target = target.clone();
    let snapshots = global::<Snapshots>();
    UPDATERS.with(|updaters| -> Result<(), String> {
        let mut updaters = updaters.borrow_mut();
        if !updaters.contains_key(&target) {
            updaters.insert(target.clone(), start_updater(&target)?);
        }
        let updater = updaters.get_mut(&target).expect("inserted above");
        if updater.follower.is_some() {
            return Ok(());
        }
        // The Updates pane's copy ends with the pane; this one runs with
        // the updater.
        let follower = Owner::detached();
        let mut states = updater.states.clone();
        let key = target.clone();
        follower.run(|| {
            spawn(async move {
                loop {
                    let snapshot = states.borrow_and_update().clone();
                    snapshots.update(|all| {
                        all.0.insert(key.clone(), snapshot);
                    });
                    if states.changed().await.is_err() {
                        return;
                    }
                }
            })
        });
        updater.follower = Some(follower);
        Ok(())
    })
}

/// A saved server's row in Settings › Servers, as TSX draws it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ServerRow {
    /// The status line's facts, `·` between them.
    pub facts: Vec<RowFact>,
    /// Its update button.
    pub primary: Option<RowAction>,
    /// "Update server", opening its update page.
    pub update_server: bool,
    /// "Update all" would install it.
    pub can_update: bool,
    /// It is updating.
    pub busy: bool,
}

/// One fact on a server row's status line.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RowFact {
    pub text: String,
    /// `muted`, `warning`, `danger` or `success`.
    pub tone: String,
    /// A spinner before it.
    pub spinner: bool,
    /// A check mark before it.
    pub done: bool,
    /// It opens the server's update page.
    pub details: bool,
}

/// A server row's update button.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RowAction {
    pub label: String,
    /// `install` or `check`.
    pub action: String,
    pub enabled: bool,
}

impl ServerRow {
    fn of(row: row::Row) -> Self {
        Self {
            facts: row
                .facts
                .into_iter()
                .map(|fact| RowFact {
                    text: fact.text,
                    tone: match fact.tone {
                        row::Tone::Muted => "muted",
                        row::Tone::Warning => "warning",
                        row::Tone::Danger => "danger",
                        row::Tone::Success => "success",
                    }
                    .to_owned(),
                    spinner: fact.spinner,
                    done: fact.done,
                    details: fact.details,
                })
                .collect(),
            primary: row.primary.map(|primary| RowAction {
                label: primary.label.to_owned(),
                action: match primary.action {
                    row::Action::Install => "install",
                    row::Action::Check => "check",
                }
                .to_owned(),
                enabled: primary.enabled,
            }),
            update_server: row.update_server,
            can_update: row.can_update,
            busy: row.busy,
        }
    }
}

fn commands(target: &str) -> Result<Commands, String> {
    UPDATERS.with(|updaters| {
        updaters
            .borrow()
            .get(&Target::parse(target))
            .map(|updater| updater.commands.clone())
            .ok_or_else(|| "Open the Updates pane first.".to_owned())
    })
}

/// The app's, the local server's and the saved servers' updates. Each
/// target's updater starts the first time it is watched and runs while
/// the app does: it checks for releases on start and every 4 hours.
#[module]
pub struct Updates;

#[module]
impl Updates {
    /// The pane for `target` (`app`, `server` for the local installation's,
    /// or a saved server's origin), live. `name` is the server's name in
    /// the pane's wording (`The server` without it).
    pub fn watch(
        target: String,
        name: Option<String>,
        _cx: &mut ModuleCx,
    ) -> Result<Memo<UpdatePane>, String> {
        let target = Target::parse(&target);
        if let Err(why) = sync_updaters() {
            log::warn!("{why}");
        }
        let mut states = UPDATERS.with(|updaters| -> Result<_, String> {
            let mut updaters = updaters.borrow_mut();
            if !updaters.contains_key(&target) {
                updaters.insert(target.clone(), start_updater(&target)?);
            }
            let updater = updaters.get_mut(&target).expect("inserted above");
            if let Some(bridge) = updater.bridge.take() {
                bridge.cancel();
            }
            Ok(updater.states.clone())
        })?;
        let snapshots = global::<Snapshots>();
        let key = target.clone();
        let bridge = spawn(async move {
            loop {
                let snapshot = states.borrow_and_update().clone();
                snapshots.update(|all| {
                    all.0.insert(key.clone(), snapshot);
                });
                if states.changed().await.is_err() {
                    return;
                }
            }
        });
        UPDATERS.with(|updaters| {
            if let Some(updater) = updaters.borrow_mut().get_mut(&target) {
                updater.bridge = Some(bridge);
            }
        });
        Ok(computed(move || {
            snapshots.with(|all| match all.0.get(&target) {
                Some(snapshot) => update_pane(snapshot, &target, name.as_deref()),
                None => update_pane(&Snapshot::initial(), &target, name.as_deref()),
            })
        }))
    }

    /// Whether the saved server at `origin` has an update, live: the
    /// rail's arrow. The local installation's server asks its installer;
    /// any other asks the server. It starts that updater, as the GPUI rail
    /// does for every saved server, and follows it while the caller lives.
    pub fn available(origin: String, _cx: &mut ModuleCx) -> Result<Memo<bool>, String> {
        let target = follow_server(&origin)?;
        let snapshots = global::<Snapshots>();
        Ok(computed(move || {
            snapshots.with(|all| all.0.get(&target).is_some_and(update_available))
        }))
    }

    /// The saved server at `origin`'s updater, live, as its row in
    /// Settings › Servers reads it (`Updates.row`); none until it reports.
    /// It starts the updater as `available` does.
    pub fn server(
        origin: String,
        _cx: &mut ModuleCx,
    ) -> Result<Memo<Option<ServerUpdate>>, String> {
        let target = follow_server(&origin)?;
        let name = match &target {
            Target::Remote(origin) => origin.clone(),
            _ => "server".to_owned(),
        };
        let snapshots = global::<Snapshots>();
        Ok(computed(move || {
            snapshots.with(|all| {
                let snapshot = all.0.get(&target)?;
                // The local server waits while the app itself updates, as
                // both use this computer's installer.
                let blocked = target == Target::LocalServer
                    && all.0.get(&Target::App).is_some_and(|app| {
                        matches!(
                            app.operation,
                            updates::Operation::Preparing
                                | updates::Operation::Installing
                                | updates::Operation::Restarting
                        )
                    });
                Some(ServerUpdate {
                    target: name.clone(),
                    ..ServerUpdate::of(snapshot, blocked)
                })
            })
        }))
    }

    /// The target whose Updates pane tells about the saved server at
    /// `origin`: `server` for the local installation's, else `origin`.
    pub fn server_target(origin: String) -> Result<String, String> {
        Ok(match server_target(&origin)? {
            Target::Remote(origin) => origin,
            _ => "server".to_owned(),
        })
    }

    /// A saved server's row in Settings › Servers: its update facts and
    /// action, from what its monitor knows and its updater's state.
    pub fn row(facts: ServerFacts, update: Option<ServerUpdate>) -> ServerRow {
        ServerRow::of(row::row(&facts, update.as_ref()))
    }

    /// Checks for a release again; throws why it cannot now.
    pub fn check(target: String) -> Result<(), String> {
        commands(&target)?.check()
    }

    /// Installs the release the last check offers; throws why it cannot.
    pub fn install(target: String) -> Result<(), String> {
        commands(&target)?.install()
    }

    /// Restarts into the installed app; throws why it cannot.
    pub fn restart(target: String) -> Result<(), String> {
        commands(&target)?.restart()
    }

    /// Ends the updaters of saved servers that were removed or whose
    /// address or key changed. Call it when the saved servers change.
    pub fn sync(_cx: &mut ModuleCx) -> Result<(), String> {
        sync_updaters()
    }
}

/// A display as TSX's `displays()` gives it: its id and its area.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct FrameDisplay {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Where the main window opens: windowed bounds in screen coordinates.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct FramePlacement {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub full_screen: bool,
}

/// The connected displays with their CoreGraphics UUIDs, and where the
/// frame file is: none off macOS or without a profile.
fn frame_screens(displays: &[FrameDisplay]) -> Option<(std::path::PathBuf, Vec<(String, Screen)>)> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let path = launch().store.as_ref().ok()?.window_path();
    let uuids = window_frame::display_uuids();
    let screens = displays
        .iter()
        .filter_map(|display| {
            let uuid = uuids.iter().find(|(id, _)| *id == display.id)?.1;
            let bounds = Rect {
                x: display.x as f32,
                y: display.y as f32,
                width: display.width as f32,
                height: display.height as f32,
            };
            Some((display.id.clone(), Screen { uuid, bounds }))
        })
        .collect();
    Some((path, screens))
}

/// The main window's frame on macOS, kept in the GPUI app's
/// `desktop.window.json`.
#[module]
pub struct WindowFrame;

#[module]
impl WindowFrame {
    /// Where the window opens, from the saved frame: none off macOS, with
    /// nothing saved, or when its display is gone.
    pub fn restore(displays: Vec<FrameDisplay>) -> Option<FramePlacement> {
        let (path, screens) = frame_screens(&displays)?;
        let screens: Vec<Screen> = screens.into_iter().map(|(_, screen)| screen).collect();
        let placed = window_frame::place(window_frame::read(&path)?, &screens)?;
        Some(FramePlacement {
            x: f64::from(placed.bounds.x),
            y: f64::from(placed.bounds.y),
            width: f64::from(placed.bounds.width),
            height: f64::from(placed.bounds.height),
            full_screen: placed.full_screen,
        })
    }

    /// Saves the window's frame on display `display` (one of `displays`).
    pub fn remember(placement: FramePlacement, display: String, displays: Vec<FrameDisplay>) {
        let Some((path, screens)) = frame_screens(&displays) else {
            return;
        };
        let Some((_, screen)) = screens.into_iter().find(|(id, _)| *id == display) else {
            return;
        };
        let bounds = Rect {
            x: placement.x as f32,
            y: placement.y as f32,
            width: placement.width as f32,
            height: placement.height as f32,
        };
        let frame = window_frame::Frame::capture(bounds, placement.full_screen, screen);
        // As in the GPUI app, a frame that cannot be saved only opens the
        // window at its default place next time.
        let _ = window_frame::save(&path, frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rail_arrow_shows_only_when_a_check_offers_a_newer_release() {
        let with = |check| Snapshot {
            check,
            ..Snapshot::initial()
        };
        assert!(update_available(&with(updates::Check::Available {
            latest: "v0.0.31".into()
        })));
        assert!(!update_available(&with(updates::Check::Current {
            latest: "v0.0.30".into()
        })));
        assert!(!update_available(&with(updates::Check::Checking)));
        assert!(!update_available(&with(updates::Check::Failed(
            "offline".into()
        ))));
    }

    #[test]
    fn a_local_failure_reaches_tsx_without_the_owner_key() {
        let token = OwnerToken::parse(&"t".repeat(43)).unwrap();
        let unexpected = crate::launch::LocalError::Unexpected(format!(
            "proxy refused Authorization: Bearer {}",
            "t".repeat(43)
        ));
        assert_eq!(
            redact(unexpected.to_string(), &token),
            "proxy refused Authorization: Bearer <owner key>"
        );
        // Rejected: text without the key stays as it was.
        assert_eq!(
            redact("Nothing answers.".into(), &token),
            "Nothing answers."
        );
    }

    #[test]
    fn a_remote_updater_ends_once_its_server_is_removed_or_its_key_changes() {
        let mut registry = ServerRegistry::default();
        let profile = |key: char| {
            Profile::parse("https://studio.example.com", &key.to_string().repeat(43)).unwrap()
        };
        let id = registry.upsert(profile('A'), None, None).unwrap();
        let started = Some((id, profile('A')));
        assert!(still_saved(&started, &registry));
        registry.upsert(profile('B'), None, Some(id)).unwrap();
        assert!(!still_saved(&started, &registry));
        assert!(still_saved(&Some((id, profile('B'))), &registry));
        registry.remove(id).unwrap();
        assert!(!still_saved(&Some((id, profile('B'))), &registry));
        // Rejected: the app's and the local server's updaters never end.
        assert!(still_saved(&None, &registry));
    }

    fn begin() -> Option<u64> {
        let mut revision = None;
        card().update(|card| revision = card.begin(KeyState::Loaded));
        revision
    }

    /// Runs `follow` on this thread with an engine's signals; the timeout
    /// is a hang guard.
    fn on_engine<T>(follow: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(20), follow).await
            })
            .expect("the attempt settles")
    }

    #[test]
    fn abandoning_a_local_attempt_ends_it_while_it_waits() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let revision = begin().unwrap();
        // The server is still starting: no step is coming yet.
        let (_steps_tx, steps) = tokio::sync::mpsc::channel(4);
        let (abandon, abandoned) = oneshot::channel();
        // The owner went to the remote form.
        drop(abandon);
        assert_eq!(on_engine(follow_attempt(revision, steps, abandoned)), None);
    }

    #[test]
    fn a_local_attempt_shows_its_phases_until_its_outcome() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let revision = begin().unwrap();
        let (steps_tx, steps) = tokio::sync::mpsc::channel(4);
        let (_abandon, abandoned) = oneshot::channel();
        steps_tx.try_send(Step::Phase(Phase::Waiting)).unwrap();
        steps_tx
            .try_send(Step::Done(Err(crate::launch::LocalError::Rejected)))
            .unwrap();
        let outcome = on_engine(follow_attempt(revision, steps, abandoned));
        assert!(outcome.is_some_and(|outcome| outcome.is_err_and(|why| why.contains("rejected"))));
        assert_eq!(
            card().get_untracked().attempt,
            Attempt::Running {
                revision,
                phase: Phase::Waiting
            }
        );
        // Rejected: a replaced attempt's steps stop at its first phase.
        card().update(Card::abandon);
        let next = begin();
        let (steps_tx, steps) = tokio::sync::mpsc::channel(4);
        let (_abandon, abandoned) = oneshot::channel();
        steps_tx.try_send(Step::Phase(Phase::Starting)).unwrap();
        assert_eq!(on_engine(follow_attempt(revision, steps, abandoned)), None);
        assert_eq!(
            card().get_untracked().attempt,
            Attempt::Running {
                revision: next.unwrap(),
                phase: Phase::Connecting
            }
        );
    }

    #[test]
    fn missing_local_states_name_the_next_step() {
        assert!(
            missing(&NoLocal::AppOnly)
                .text
                .ends_with("or add a local server with: elsebot update --both")
        );
        assert_eq!(missing(&NoLocal::Refused("why".into())).text, "why");
    }
}
