mod action_card;
mod attachments;
mod bot_activity;
mod bot_mention;
mod bot_menu;
mod card_markdown;
mod cards;
mod categories;
mod clip;
mod computer;
mod computer_handoff;
mod conversation;
mod create_bot;
mod delete_dialog;
mod dialogs;
mod draft_card;
mod email_reader;
mod find;
mod handoff;
mod images;
mod layout;
mod link_target;
mod mentions;
mod message_menu;
mod message_row;
mod notice_card;
mod panel;
mod pause;
mod pending_send;
mod question_card;
mod quotes;
mod reading;
mod reply;
mod row_text;
mod rules;
mod secret_card;
mod settings;
mod skill_card;
mod social_card;
mod task_reply;
mod transcript;
mod usage;
mod view;
mod visuals;
mod waiting_tray;
mod warm;
use categories::CategoryFormHolder;
use conversation::ConversationView;
use create_bot::CreateFormHolder;
use dialogs::Welcome;
pub(crate) use images::decode_image;
use pending_send::{Failure, Lookup, PendingSend};
use reply::Draft;
use settings::model::ModelDialog;
use transcript::RowKey;

use else_wire::bots::Phase;
use else_wire::settings::Capabilities;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::*;
use uuid::Uuid;

use crate::api::{Client, ClientError, Live, LiveCommand, LiveEvent};

use else_wire::bots::Bot;
use else_wire::bots::BotList;
use else_wire::bots::Category;
use else_wire::conversation::Sent;
use else_wire::items::Reaction;

actions!(
    else_desktop,
    [
        SelectNext,
        SelectPrev,
        FocusComposer,
        FocusSidebar,
        NewBot,
        StopWork,
        DeleteBot,
        LoadOlder,
        NewCategory,
        MoveBot,
        ToggleSettings,
        TakeOverComputer,
        CiteSelection,
        FindInConversation,
        Quit,
        CloseWindow,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        About
    ]
);

const SIDEBAR_CONTEXT: &str = "Sidebar";
const COMPOSER_CONTEXT: &str = "Composer";
/// App commands bind at the shell, which runs them on the active app (see
/// `on_commands`), so they resolve when focus rests on the shell's own
/// elements, such as the server rail, or the shell root after Settings closes.
const APP_CONTEXT: &str = crate::connection::SHELL_CONTEXT;

/// The platform's command modifier: Cmd on macOS, Ctrl elsewhere.
/// `KeyBinding::new` needs the literal modifier.
macro_rules! primary {
    ($keys:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $keys)
        } else {
            concat!("ctrl-", $keys)
        }
    };
}

pub fn bind_keys(cx: &mut App) {
    computer::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, Some(SIDEBAR_CONTEXT)),
        KeyBinding::new("up", SelectPrev, Some(SIDEBAR_CONTEXT)),
        KeyBinding::new("ctrl-n", SelectNext, Some(SIDEBAR_CONTEXT)),
        KeyBinding::new("ctrl-p", SelectPrev, Some(SIDEBAR_CONTEXT)),
        KeyBinding::new("enter", FocusComposer, Some(SIDEBAR_CONTEXT)),
        KeyBinding::new("escape", FocusSidebar, Some(COMPOSER_CONTEXT)),
        KeyBinding::new(primary!("shift-n"), NewBot, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("shift-x"), StopWork, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("shift-d"), DeleteBot, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("shift-up"), LoadOlder, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("shift-g"), NewCategory, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("shift-m"), MoveBot, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("shift-b"), ToggleSettings, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("shift-t"), TakeOverComputer, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("shift-c"), CiteSelection, Some(APP_CONTEXT)),
        KeyBinding::new(primary!("f"), FindInConversation, Some(APP_CONTEXT)),
        KeyBinding::new(
            primary!(","),
            crate::connection::OpenAppSettings,
            Some(crate::connection::SHELL_CONTEXT),
        ),
    ]);
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
        ]);
    }
}

/// The macOS menu bar. Edit commands reach the focused text field through
/// the input's own actions.
pub fn install_menus(cx: &mut App) {
    if !cfg!(target_os = "macos") {
        return;
    }
    use gpui_kit::base::input;
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &CloseWindow, cx| hide(cx));
    cx.on_action(|_: &Hide, cx| hide(cx));
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| with_active_window(cx, |window, _| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_active_window(cx, |window, _| window.zoom_window()));
    cx.on_action(|_: &About, cx| {
        if let Some(window) = cx.windows().into_iter().next() {
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| open_about(window, cx));
            });
        }
    });
    cx.set_menus(vec![
        Menu::new("else.bot").items([
            MenuItem::action("About else.bot", About),
            MenuItem::separator(),
            MenuItem::action("Settings…", crate::connection::OpenAppSettings),
            MenuItem::action("Bot details", ToggleSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide else.bot", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit else.bot", Quit),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Find in Conversation", FindInConversation),
        ]),
        Menu::new("Bot").items([
            MenuItem::action("New Bot", NewBot),
            MenuItem::action("New Category", NewCategory),
            MenuItem::action("Move to Category…", MoveBot),
            MenuItem::separator(),
            MenuItem::action("Load Older Messages", LoadOlder),
            MenuItem::action("Stop Work", StopWork),
            MenuItem::separator(),
            MenuItem::action("Delete Bot…", DeleteBot),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
    ]);
}

/// Runs the app commands from a shell element on `app`.
pub(crate) fn on_commands<E: InteractiveElement>(element: E, app: &Entity<ElseApp>) -> E {
    fn on<A: Action, E: InteractiveElement>(
        element: E,
        app: &Entity<ElseApp>,
        run: fn(&mut ElseApp, &mut Window, &mut Context<ElseApp>),
    ) -> E {
        let app = app.downgrade();
        element.on_action(move |_: &A, window, cx| {
            let _ = app.update(cx, |app, cx| run(app, window, cx));
        })
    }
    let element = on::<NewBot, _>(element, app, |app, window, cx| {
        if app.connection == Connection::Connected {
            app.open_create_dialog(window, cx);
        }
    });
    let element = on::<TakeOverComputer, _>(element, app, |app, window, cx| {
        app.take_over_computer(window, cx)
    });
    let element = on::<StopWork, _>(element, app, |app, window, cx| {
        if app.selected_bot().is_some_and(|b| b.is_active()) {
            app.stop_work(window, cx);
        }
    });
    let element = on::<DeleteBot, _>(element, app, |app, window, cx| {
        if let Some(id) = app.selected {
            app.open_delete_dialog(id, window, cx);
        }
    });
    let element = on::<LoadOlder, _>(element, app, |app, window, cx| {
        app.update_view(cx, |view, cx| view.load_older(window, cx));
    });
    let element = on::<FindInConversation, _>(element, app, |app, window, cx| {
        app.update_view(cx, |view, cx| view.open_find(window, cx));
    });
    let element = on::<NewCategory, _>(element, app, |app, window, cx| {
        if app.connection == Connection::Connected {
            app.open_category_dialog(None, window, cx);
        }
    });
    let element = on::<MoveBot, _>(element, app, |app, window, cx| {
        if app.connection == Connection::Connected {
            app.open_move_dialog(window, cx);
        }
    });
    let element = on::<ToggleSettings, _>(element, app, |app, window, cx| {
        app.toggle_settings(window, cx)
    });
    on::<CiteSelection, _>(element, app, |app, window, cx| {
        app.cite_selection(window, cx)
    })
}

/// Closes every window's settings sheet, then hides the app. Deferred
/// because a key binding dispatches while its window is updating.
fn hide(cx: &mut App) {
    cx.defer(|cx| {
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, cx| {
                crate::connection::close_settings(window, cx)
            });
        }
        cx.hide();
    });
}

/// Deferred because a key binding dispatches while its window is updating.
fn with_active_window(cx: &mut App, f: fn(&mut Window, &mut App)) {
    if let Some(window) = cx.active_window() {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| f(window, cx));
        });
    }
}

fn open_about(window: &mut Window, cx: &mut App) {
    use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
    cx.activate(true);
    window.activate_window();
    if window.has_active_dialog(cx) {
        return;
    }
    window.open_dialog(cx, |dialog, _, cx| {
        let theme = cx.theme();
        dialog.w(px(300.)).close_button(false).child(
            v_flex()
                .items_center()
                .gap_3()
                .py_4()
                .child(crate::connection::brand_mark(theme))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("else.bot"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
                ),
        )
    });
}

/// What the window knows about its API connection.
#[derive(Debug, Clone, PartialEq)]
pub enum Connection {
    Connecting,
    Connected,
    /// Shown with any history already loaded; the live connection keeps retrying.
    Disconnected(String),
    /// Retrying will not help until the token is fixed.
    InvalidCredentials(String),
}

/// How often an open connection re-reads the server's model lists.
const CATALOG_REFRESH: std::time::Duration = std::time::Duration::from_secs(5 * 60);

pub struct ElseApp {
    client: Arc<Client>,
    connection: Connection,
    caps: Option<Arc<Capabilities>>,
    bots: Arc<[Bot]>,
    /// When a bot list last arrived, if one has since the last connection
    /// event. The live stream reports a connection before its first list, so
    /// `bots` can be stale.
    listed_at: Option<std::time::Instant>,
    /// A bot the quick switcher asked to open before the bot list arrived;
    /// opened when it does, unless another open or hiding this view drops it.
    requested: Option<Uuid>,
    mention_bots: Arc<bot_mention::MentionRegistry>,
    categories: Vec<Category>,
    default_bot_id: Option<Uuid>,
    selected: Option<Uuid>,
    view: Option<Entity<ConversationView>>,
    /// Bots' views kept after switching away.
    warm: warm::Warm<Entity<ConversationView>>,
    /// What the owner has read of the shown view.
    reading: reading::Reading,
    trays: HashMap<Uuid, waiting_tray::Tray>,
    /// Starts preloading a bot's view once the pointer rests on it.
    _preload: Option<(Uuid, Task<()>)>,
    saved: Option<crate::saved_conversations::SavedConversations>,
    composer: Entity<TextareaState>,
    clipboard_read: Option<Task<()>>,
    mentions: mentions::MentionMenu,
    drafts: HashMap<Uuid, Draft>,
    quote_prompt: Option<quotes::QuotePrompt>,
    quote_press: Option<Point<Pixels>>,
    quote_editor: Option<quotes::QuoteEditor>,
    expanded_quotes: HashSet<Uuid>,
    pending: HashMap<Uuid, Vec<PendingSend>>,
    stopping: HashSet<Uuid>,
    inbox: crate::inbox::Inbox,
    scope: Uuid,
    hidden: bool,
    _alerts: Option<Task<()>>,
    deleting: HashSet<Uuid>,
    notice: Option<String>,
    /// Each bot's latest refused Retry; only its latest message offers one.
    refused_retries: HashMap<Uuid, message_row::RefusedRetry>,
    create: Option<Entity<CreateFormHolder>>,
    /// The latest Create bot attempt. Only its failure may drop the pending
    /// create, so a stale attempt from a closed dialog cannot.
    create_attempt: Option<Uuid>,
    welcome: Option<Welcome>,
    category_form: Option<Entity<CategoryFormHolder>>,
    model_dialog: Option<Entity<ModelDialog>>,
    moving: HashSet<Uuid>,
    category_notice: Option<String>,
    carrying_order: bool,
    preferences: crate::preferences::Preferences,
    _save_preferences: Option<Task<()>>,
    /// The width this view was last laid out at, measured because the server
    /// rail and a client-drawn window frame take part of the window.
    width: Option<f32>,
    details: settings::DetailsPanel,
    image_viewer: Option<Entity<images::ImageViewer>>,
    panels: HashMap<Uuid, settings::PanelSlot>,
    rules: rules::RulesState,
    rules_dialog: Option<rules::RulesDialog>,
    sidebar_focus: FocusHandle,
    /// Owned here because the header actions move between the conversation
    /// header and the details panel's, which would give them new focus state.
    find_focus: FocusHandle,
    details_toggle_focus: FocusHandle,
    pause: pause::PauseStrip,
    /// The server's disk, shown in the chat while near or below its reserve.
    server_disk: Option<else_wire::computers::HostDisk>,
    live: Option<crate::api::LiveCommands>,
    _live: Option<Task<()>>,
    /// Re-reads capabilities so model lists the server refreshed reach
    /// an open connection.
    _catalog_refresh: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ElseApp {
    pub(crate) fn social_network_available(&self) -> bool {
        self.connection == Connection::Connected
    }

    pub(crate) fn social_client(&self) -> Arc<Client> {
        self.client.clone()
    }

    pub fn new(
        client: Arc<Client>,
        preferences: crate::preferences::Preferences,
        saved: Option<crate::saved_conversations::SavedConversations>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sidebar_focus = cx.focus_handle();
        sidebar_focus.focus(window, cx);
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Message…")
                .auto_grow(1, 8)
                .submit_on_enter(true)
        });
        let subscription = cx.subscribe_in(
            &composer,
            window,
            |app, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => app.composer_changed(cx),
                InputEvent::PressEnter { shift: false, .. } => app.send(window, cx),
                InputEvent::Focus | InputEvent::Blur => app.sync_mentions(window, cx),
                _ => {}
            },
        );
        let activation = cx.observe_window_activation(window, |app, window, cx| {
            if window.is_window_active() && app.view.is_some() {
                app.select(app.selected, window, cx);
            }
            app.check_reading(window, cx);
        });
        let composer_observer = cx.observe_in(&composer, window, |app, _, window, cx| {
            app.sync_mentions(window, cx);
        });
        let visibility = cx.observe_window_visibility(window, |app, _, window, cx| {
            // Looping indicators read visibility while rendering.
            window.refresh();
            app.check_reading(window, cx);
        });
        let bounds =
            cx.observe_window_bounds(window, |app, window, cx| app.check_reading(window, cx));
        let panels = cx.observe_self(|app, cx| app.sync_panel_inputs(cx));
        let transcript = cx.observe_in(&cx.entity(), window, |app, _, window, cx| {
            app.sync_view_inputs(window, cx)
        });
        let mut app = Self {
            client,
            connection: Connection::Connecting,
            caps: None,
            bots: Arc::default(),
            listed_at: None,
            requested: None,
            mention_bots: Default::default(),
            categories: Vec::new(),
            default_bot_id: None,
            selected: None,
            view: None,
            warm: Default::default(),
            reading: Default::default(),
            trays: HashMap::new(),
            _preload: None,
            saved,
            composer,
            clipboard_read: None,
            mentions: Default::default(),
            drafts: HashMap::new(),
            quote_prompt: None,
            quote_press: None,
            quote_editor: None,
            expanded_quotes: HashSet::new(),
            pending: HashMap::new(),
            stopping: HashSet::new(),
            inbox: Default::default(),
            scope: Uuid::new_v4(),
            hidden: false,
            _alerts: None,
            deleting: HashSet::new(),
            notice: None,
            refused_retries: HashMap::new(),
            create: None,
            create_attempt: None,
            welcome: None,
            category_form: None,
            model_dialog: None,
            moving: HashSet::new(),
            category_notice: None,
            carrying_order: false,
            preferences,
            _save_preferences: None,
            width: None,
            details: Default::default(),
            image_viewer: None,
            panels: HashMap::new(),
            rules: HashMap::new(),
            rules_dialog: None,
            sidebar_focus,
            find_focus: cx.focus_handle(),
            details_toggle_focus: cx.focus_handle(),
            pause: Default::default(),
            server_disk: None,
            live: None,
            _live: None,
            _catalog_refresh: None,
            _subscriptions: vec![
                subscription,
                composer_observer,
                activation,
                visibility,
                bounds,
                panels,
                transcript,
            ],
        };
        app.start_live(window, cx);
        app
    }

    fn start_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let catalogs = client.clone();
        self._catalog_refresh = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(CATALOG_REFRESH).await;
                let Ok(connected) =
                    this.update(cx, |app, _| app.connection == Connection::Connected)
                else {
                    return;
                };
                if connected {
                    let caps = catalogs.clone().capabilities().await;
                    if caps.is_ok() {
                        let _ =
                            this.update_in(cx, |app, window, cx| app.apply_caps(caps, window, cx));
                    }
                }
            }
        }));
        let Live {
            commands,
            mut events,
        } = client.clone().live();
        self.live = Some(commands);
        self._live = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.recv().await {
                let connected = matches!(event, LiveEvent::Connected);
                if this
                    .update_in(cx, |app, window, cx| app.apply_live(event, window, cx))
                    .is_err()
                {
                    return;
                }
                if connected {
                    let caps = client.clone().capabilities().await;
                    let _ = this.update_in(cx, |app, window, cx| app.apply_caps(caps, window, cx));
                }
            }
        }));
    }

    /// Retries a lost live connection now instead of after its backoff.
    pub(crate) fn reconnect_now(&self) {
        if let Some(live) = &self.live {
            live.reconnect();
        }
    }

    fn live_command(&self, command: LiveCommand) {
        if let Some(live) = &self.live {
            let _ = live.send(command);
        }
    }

    fn apply_live(&mut self, event: LiveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            event,
            LiveEvent::Connected | LiveEvent::Disconnected(_) | LiveEvent::Unauthorized
        ) {
            self.listed_at = None;
        }
        match event {
            LiveEvent::Connected => {
                self.connection = Connection::Connected;
                for view in self.warm.iter().chain(&self.view) {
                    view.update(cx, |view, cx| view.set_stream_problem(None, cx));
                }
                let cold = self
                    .shown(cx)
                    .is_some_and(|view| view.conversation.is_none());
                if cold {
                    self.load_conversation(window, cx);
                }
                self.resolve_unknown_sends(window, cx);
                self.resume_reads(cx);
            }
            LiveEvent::Disconnected(reason) => {
                self.connection = Connection::Disconnected(reason.clone());
                let problem = Some(format!("Reconnecting… {reason}"));
                self.update_view(cx, |view, cx| view.set_stream_problem(problem, cx));
            }
            LiveEvent::Unauthorized => {
                self.unauthorized(&ClientError::Unauthorized, cx);
            }
            LiveEvent::ServerPause(pause) => self.set_server_pause(pause, window, cx),
            LiveEvent::ServerDisk(disk) => self.server_disk = disk,
            LiveEvent::Bots(list) => self.apply_bots(list, window, cx),
            LiveEvent::Bot { bot, message } => self.apply_stream(bot, message, window, cx),
        }
        cx.notify();
    }

    fn apply_caps(
        &mut self,
        caps: Result<Capabilities, ClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match caps {
            Ok(caps) => {
                if !caps.onboarding_required {
                    self.welcome = None;
                } else if self.welcome.is_none() {
                    self.open_welcome(&caps, window, cx);
                }
                self.caps = Some(Arc::new(caps));
            }
            Err(err) => {
                self.unauthorized(&err, cx);
            }
        }
        cx.notify();
    }

    /// Reads the providers and the server's defaults again, such as after
    /// Settings changed them, so every picker shows them.
    pub(crate) fn reload_caps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let caps = client.capabilities().await;
            let _ = this.update_in(cx, |app, window, cx| app.apply_caps(caps, window, cx));
        })
        .detach();
    }

    /// On a rejected owner token, marks the connection invalid; the views
    /// clear their credential forms and re-sync their cards when they see
    /// it. Returns whether `err` was that rejection, so the caller stops
    /// handling the result.
    pub(super) fn unauthorized(&mut self, err: &ClientError, cx: &mut Context<Self>) -> bool {
        if !matches!(err, ClientError::Unauthorized) {
            return false;
        }
        self.connection = Connection::InvalidCredentials(err.to_string());
        cx.notify();
        true
    }

    pub(super) fn refresh_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(list) = client.bots().await {
                let _ = this.update_in(cx, |app, window, cx| app.apply_bots(list, window, cx));
            }
        })
        .detach();
    }

    fn apply_bots(&mut self, list: BotList, window: &mut Window, cx: &mut Context<Self>) {
        self.default_bot_id = list.default_bot_id;
        self.bots = list.bots.into();
        self.listed_at = Some(std::time::Instant::now());
        let mention_bots = bot_mention::MentionRegistry::new(&self.bots);
        if *self.mention_bots != mention_bots {
            self.mention_bots = Arc::new(mention_bots);
        }
        self.categories = list.categories;
        let bots = &self.bots;
        self.warm.retain(|id| bots.iter().any(|bot| bot.id == id));
        self.trays
            .retain(|id, _| bots.iter().any(|bot| bot.id == *id));
        self.carry_category_order(cx);
        self.stopping.retain(|id| {
            self.bots
                .iter()
                .any(|b| b.id == *id && b.activity.as_ref().is_some_and(|a| a.phase != Phase::Idle))
        });
        self.observe_replies(window, cx);
        self.reconcile_selection(window, cx);
        if let Some(id) = self.requested.take() {
            self.open_bot_chat(id, window, cx);
        }
        self.sync_settings(window, cx);
        self.sync_mentions(window, cx);
        self.sync_rows(window, cx);
        cx.notify();
    }

    pub(crate) fn bots(&self) -> &[Bot] {
        &self.bots
    }

    fn active_bots(&self) -> impl Iterator<Item = &Bot> {
        self.bots.iter().filter(|bot| bot.is_active())
    }

    fn reconcile_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active: Vec<Uuid> = self.active_bots().map(|b| b.id).collect();
        let next = next_selection(
            &active,
            [
                self.selected,
                self.preferences.last_bot,
                self.default_bot_id,
            ],
        );
        if next != self.selected || (next.is_some() && self.view.is_none()) {
            self.select(next, window, cx);
        }
    }

    pub(crate) fn open_bot(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.requested = None;
        self.inbox.open(id);
        self.select(Some(id), window, cx);
        self.check_reading(window, cx);
    }

    pub(crate) fn selected_bot_id(&self) -> Option<Uuid> {
        self.selected
    }

    /// The bots the quick switcher lists and when they arrived; `None`
    /// until a list arrives.
    pub(crate) fn switcher_bots(
        &self,
    ) -> Option<(std::time::Instant, Vec<crate::quick_switcher::Bot>)> {
        self.listed_at
            .map(|at| (at, crate::quick_switcher::Bot::listed(&self.bots)))
    }

    pub(crate) fn listed_at(&self) -> Option<std::time::Instant> {
        self.listed_at
    }

    /// Whether opening `id` can succeed: it is listed, or no list has
    /// arrived since the connection changed.
    pub(crate) fn may_have_bot(&self, id: Uuid) -> bool {
        self.listed_at.is_none() || self.active_bots().any(|bot| bot.id == id)
    }

    /// Opens a bot's chat with the composer focused, as the quick switcher
    /// does; before the bot list arrives, once it does.
    pub(crate) fn open_bot_chat(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.listed_at.is_none() {
            self.requested = Some(id);
            return;
        }
        if !self.active_bots().any(|bot| bot.id == id) {
            return;
        }
        self.open_bot(id, window, cx);
        if !self.hidden {
            self.composer.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    pub(crate) fn focus_sidebar(&self, window: &mut Window, cx: &mut App) {
        if !self.hidden {
            self.sidebar_focus.focus(window, cx);
        }
    }

    /// Whether the conversation view is showing, the one `on_commands`
    /// acts on. The welcome and expanded Computer views leave the keys to
    /// their own inputs and the guest.
    pub(crate) fn takes_commands(&self, cx: &App) -> bool {
        !self.hidden
            && self.welcome.is_none()
            && !self
                .details
                .computer()
                .is_some_and(|view| view.read(cx).expanded)
    }

    pub(crate) fn sidebar_focus_handle(&self) -> FocusHandle {
        self.sidebar_focus.clone()
    }

    pub(crate) fn drop_requested_bot(&mut self) {
        self.requested = None;
    }

    fn select(&mut self, id: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        let unread_since = id.and_then(|id| {
            self.bots
                .iter()
                .find(|bot| bot.id == id && self.inbox.is_unread(bot))
                .map(|bot| self.inbox.seen_through(bot))
        });
        if id == self.selected && self.view.is_some() {
            if self.reading.unread_since().is_none() && unread_since.is_some() {
                self.reading = reading::Reading::new(unread_since);
                self.sync_rows(window, cx);
            }
            return;
        }
        self.image_viewer = None;
        if let Some(previous) = self.selected {
            self.drafts
                .entry(previous)
                .or_default()
                .set_content(self.composer.read(cx).content());
        }
        self.details.drop_computer();
        self.selected = id;
        if id.is_some() && self.preferences.last_bot != id {
            self.preferences.last_bot = id;
            self.save_preferences(cx);
        }
        self.mentions = Default::default();
        self.quote_prompt = None;
        let draft = id
            .and_then(|id| self.drafts.get(&id))
            .map(|draft| draft.content.clone())
            .unwrap_or_else(|| gpui_kit::component::input::InputContent::new(""));
        let placeholder = match self.selected_bot() {
            Some(bot) => format!("Message {}…", bot.name),
            None => "Message…".to_owned(),
        };
        self.composer.update(cx, |state, cx| {
            state.set_value(draft, window, cx);
            state.set_placeholder(placeholder, window, cx);
        });
        self.notice = None;
        self.swap_view(id, window, cx);
        self.reading = reading::Reading::new(unread_since);
        self.ensure_settings(window, cx);
        if id.is_some() {
            self.sync_rows(window, cx);
            self.resume_view(window, cx);
        }
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self
            .sidebar_layout()
            .visible_order(&self.preferences.collapsed);
        if ids.is_empty() {
            return;
        }
        let current = self
            .selected
            .and_then(|id| ids.iter().position(|b| *b == id))
            .unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, ids.len() as isize - 1) as usize;
        self.open_bot(ids[next], window, cx);
    }

    fn selected_bot(&self) -> Option<&Bot> {
        self.selected
            .and_then(|id| self.bots.iter().find(|b| b.id == id))
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.selected else { return };
        self.settle_quote_editor(bot, window, cx);
        let draft = self.drafts.entry(bot).or_default();
        draft.set_content(self.composer.read(cx).content());
        let Some(message) = draft.message() else {
            return;
        };
        let mut parts = match attachments::parts(&draft.content, &draft.files) {
            Ok(parts) => parts,
            Err(error) => {
                self.notice = Some(error);
                cx.notify();
                return;
            }
        };
        let quoted = draft.quoted(&message);
        if !parts.is_empty() {
            let prefix = message.len() - draft.content.text().len();
            if prefix > 0 {
                parts.insert(
                    0,
                    else_wire::items::MessagePart::Text {
                        text: message[..prefix].to_owned(),
                    },
                );
            }
        }
        if !self.enqueue(
            bot,
            message,
            parts,
            SendKind::Message { quoted },
            window,
            cx,
        ) {
            return;
        }
        self.composer
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.drafts.remove(&bot);
        cx.notify();
    }

    fn enqueue(
        &mut self,
        bot: Uuid,
        text: String,
        parts: Vec<else_wire::items::MessagePart>,
        kind: SendKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.connection != Connection::Connected {
            return false;
        }
        let limit = self
            .caps
            .as_ref()
            .map_or(32 * 1024, |c| c.limits.max_text_bytes);
        if let Some(notice) = reply::too_long(&text, limit) {
            self.notice = Some(notice);
            cx.notify();
            return false;
        }
        let (reaction, quoted) = match kind {
            SendKind::Message { quoted } => (None, quoted),
            SendKind::Reaction(reaction) => (Some(reaction), None),
        };
        let open_draft = if reaction.is_none() {
            self.shown(cx).and_then(|view| view.outgoing_attachment(cx))
        } else {
            None
        };
        let pending = PendingSend::new(text, parts, reaction, open_draft, quoted);
        let request = pending.request();
        self.notice = None;
        self.pending.entry(bot).or_default().push(pending);
        self.sync_rows(window, cx);
        self.submit(bot, request, window, cx);
        true
    }

    fn submit(
        &mut self,
        bot: Uuid,
        request: crate::api::SendRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let request_id = request.request_id;
        cx.spawn_in(window, async move |this, cx| {
            let result = client.send(bot, request).await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.apply_send(bot, request_id, result, window, cx)
            });
        })
        .detach();
    }

    fn pending_mut(&mut self, bot: Uuid, request_id: Uuid) -> Option<&mut PendingSend> {
        self.pending
            .get_mut(&bot)
            .and_then(|list| list.iter_mut().find(|p| p.request_id == request_id))
    }

    fn apply_send(
        &mut self,
        bot: Uuid,
        request_id: Uuid,
        result: Result<Sent, ClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let err = match result {
            Ok(sent) => return self.accept_sent(bot, sent, window, cx),
            Err(err) => err,
        };
        let unknown = err.outcome_unknown();
        let failure = if unknown {
            Failure::Unknown(err.to_string())
        } else {
            Failure::Rejected {
                reason: err.to_string(),
                code: err.code().map(str::to_owned),
            }
        };
        if let Some(pending) = self.pending_mut(bot, request_id) {
            pending.on_send_failure(failure);
        }
        if unknown {
            cx.notify();
        } else {
            self.sync_rows(window, cx);
        }
    }

    fn accept_sent(&mut self, bot: Uuid, sent: Sent, window: &mut Window, cx: &mut Context<Self>) {
        let request_id = sent.item.request_id;
        let inserted = self
            .view_of(bot, cx)
            .is_some_and(|view| view.update(cx, |view, cx| view.insert_sent(sent, cx)));
        if inserted {
            self.prune_pending(bot, cx);
        } else if let Some(list) = self.pending.get_mut(&bot) {
            list.retain(|p| Some(p.request_id) != request_id);
        }
        self.sync_rows(window, cx);
    }

    fn resolve_unknown_sends(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut lookups = Vec::new();
        for (bot, list) in &mut self.pending {
            for pending in list.iter_mut() {
                if pending.begin_resolution() {
                    lookups.push((*bot, pending.request_id));
                }
            }
        }
        if !lookups.is_empty() {
            cx.notify();
        }
        for (bot, request_id) in lookups {
            let client = self.client.clone();
            cx.spawn_in(window, async move |this, cx| {
                let found = client.by_request(bot, request_id).await;
                let _ = this.update_in(cx, |app, window, cx| {
                    let lookup = match found {
                        Ok(Some(sent)) => return app.accept_sent(bot, sent, window, cx),
                        Ok(None) => Lookup::Missing,
                        Err(_) => Lookup::Failed,
                    };
                    let resend = app
                        .pending_mut(bot, request_id)
                        .and_then(|pending| pending.on_lookup(lookup));
                    cx.notify();
                    if let Some(request) = resend {
                        app.submit(bot, request, window, cx);
                    }
                });
            })
            .detach();
        }
    }

    fn retry_pending(&mut self, request_id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.selected else { return };
        let Some(request) = self
            .pending_mut(bot, request_id)
            .and_then(PendingSend::retry)
        else {
            return;
        };
        cx.notify();
        self.submit(bot, request, window, cx);
    }

    /// Run failed owner turn `turn` of `bot` again. The turn update that
    /// queues it arrives on the stream.
    fn retry_turn(
        &mut self,
        bot: Uuid,
        turn: Uuid,
        attempt: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = client.retry_turn(bot, turn, attempt).await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(_) => {}
                    Err(err) if app.unauthorized(&err, cx) => {}
                    Err(err) => {
                        let refused = message_row::RefusedRetry {
                            turn,
                            attempt,
                            reason: err.to_string(),
                        };
                        app.refused_retries.insert(bot, refused);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn take_failed(
        &mut self,
        request_id: Uuid,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.selected else { return };
        let Some(list) = self.pending.get_mut(&bot) else {
            return;
        };
        let Some(ix) = list.iter().position(|p| {
            p.request_id == request_id
                && if restore {
                    p.is_rejected()
                } else {
                    p.is_dismissible()
                }
        }) else {
            return;
        };
        let pending = list.remove(ix);
        if restore {
            let current = self.composer.read(cx).content();
            // Quotes come back as quotes, a reply to an ask still
            // answering it, and the composer gets only the owner's text.
            let (text, parts) = match &pending.quoted {
                Some(quoted) => {
                    for quote in &quoted.quotes {
                        self.add_quote(bot, quote.clone(), window, cx);
                    }
                    (
                        pending.text[quoted.prefix..].to_owned(),
                        without_prefix(&pending.parts, quoted.prefix),
                    )
                }
                None => (pending.text.clone(), pending.parts.clone()),
            };
            let restored = crate::attachments::input_content(&text, &parts);
            for part in &pending.parts {
                if let else_wire::items::MessagePart::File { file } = part {
                    self.drafts
                        .entry(bot)
                        .or_default()
                        .files
                        .insert(file.id, attachments::DraftFile::ready(file.clone()));
                }
            }
            let content = attachments::append(current, restored);
            self.composer
                .update(cx, |state, cx| state.set_value(content, window, cx));
            self.composer.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.sync_rows(window, cx);
    }

    fn stop_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (client, Some(bot)) = (self.client.clone(), self.selected) else {
            return;
        };
        self.stopping.insert(bot);
        cx.notify();
        let request_id = Uuid::new_v4();
        cx.spawn_in(window, async move |this, cx| {
            let mut attempts = 0;
            let result = loop {
                attempts += 1;
                match client.clone().cancel(bot, request_id).await {
                    Err(err) if err.outcome_unknown() && attempts < 5 => {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                    }
                    other => break other,
                }
            };
            let _ = this.update_in(cx, |app, window, cx| {
                if let Err(err) = result {
                    app.stopping.remove(&bot);
                    app.notice = Some(format!("Stop work failed: {err}"));
                }
                app.refresh_now(window, cx);
            });
        })
        .detach();
    }
}

/// What an owner message is besides its text.
#[derive(Debug, Clone)]
enum SendKind {
    /// Typed in the composer, with the quotes it was written with.
    Message {
        quoted: Option<reply::Quoted>,
    },
    Reaction(Reaction),
}

/// The first of `preferred` that is still `active`, else the first active
/// bot.
fn next_selection(active: &[Uuid], preferred: [Option<Uuid>; 3]) -> Option<Uuid> {
    preferred
        .into_iter()
        .flatten()
        .find(|id| active.contains(id))
        .or_else(|| active.first().copied())
}

/// `parts` without the quoted prefix `send` laid before the owner's own
/// text, as its first text part.
fn without_prefix(
    parts: &[else_wire::items::MessagePart],
    prefix: usize,
) -> Vec<else_wire::items::MessagePart> {
    use else_wire::items::MessagePart;
    match parts.split_first() {
        Some((MessagePart::Text { text }, rest)) if text.len() <= prefix => rest.to_vec(),
        Some((MessagePart::Text { text }, rest)) => {
            let mut kept = vec![MessagePart::Text {
                text: text[prefix..].to_owned(),
            }];
            kept.extend_from_slice(rest);
            kept
        }
        _ => parts.to_vec(),
    }
}

/// Hands a rejected owner token to the window, even after the view that
/// sent the request is gone. Returns whether `err` was that rejection.
fn report_unauthorized(
    app: &WeakEntity<ElseApp>,
    err: &ClientError,
    cx: &mut AsyncWindowContext,
) -> bool {
    if !matches!(err, ClientError::Unauthorized) {
        return false;
    }
    let _ = app.update(cx, |app, cx| app.unauthorized(err, cx));
    true
}

#[cfg(test)]
mod prefix_tests {
    use super::without_prefix;
    use else_wire::items::MessagePart;

    #[test]
    fn a_restored_reply_drops_only_its_quoted_prefix() {
        let text = |t: &str| MessagePart::Text { text: t.into() };
        assert_eq!(without_prefix(&[], 9), Vec::<MessagePart>::new());
        assert_eq!(
            without_prefix(&[text("> quoted\n\n"), text("hi")], 10),
            [text("hi")]
        );
        assert_eq!(without_prefix(&[text("> quoted\n\nhi")], 10), [text("hi")]);
        let file = MessagePart::File {
            file: else_wire::items::Attachment {
                id: uuid::Uuid::nil(),
                name: "plan.md".into(),
                media_type: "text/markdown".into(),
                size: 3,
            },
        };
        assert_eq!(
            without_prefix(&[text("> quoted\n\n"), text("see "), file.clone()], 10),
            [text("see "), file]
        );
    }
}

#[cfg(test)]
mod selection_tests {
    use super::next_selection;
    use uuid::Uuid;

    #[test]
    fn launch_reopens_the_last_bot_until_it_is_gone() {
        let main = Uuid::from_u128(1);
        let last = Uuid::from_u128(2);
        let other = Uuid::from_u128(3);
        assert_eq!(
            next_selection(&[main, last], [None, Some(last), Some(main)]),
            Some(last)
        );
        assert_eq!(
            next_selection(&[main, other], [None, Some(last), Some(main)]),
            Some(main)
        );
        assert_eq!(
            next_selection(&[other], [None, Some(last), Some(main)]),
            Some(other)
        );
        assert_eq!(
            next_selection(&[main, last, other], [Some(other), Some(last), Some(main)]),
            Some(other)
        );
        assert_eq!(next_selection(&[], [None, Some(last), Some(main)]), None);
    }
}
