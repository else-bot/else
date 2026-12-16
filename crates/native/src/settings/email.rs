//! Settings → Email: the inboxes connected for any bot to use. Adding one
//! with an app password (Yahoo, iCloud, any IMAP server) or by signing in
//! through the browser (Gmail, Microsoft 365), optionally handing it to a
//! bot that starts a conversation about it, and removing one.

use std::cell::RefCell;
use std::time::Duration;

use else_client::oauth::callback::Finish;
use else_client::oauth::email::{Provider as OAuth, SignIn};
use else_client::request::Request;
use else_wire::email::{
    AccountHealth, AccountState, EmailAccount, EmailConfig, EmailEndpoint, EmailPreset,
    EmailProvider, preset_config,
};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::{Listing, reconcile_removal};
use crate::forms;
use crate::scopes::Lease;
use crate::session;

/// How often the list is read again while the pane shows, so a health
/// check's result appears.
const POLL: Duration = Duration::from_secs(15);

const ADD_UNKNOWN: &str =
    "The server may have added this inbox. Check the list before adding it again.";

/// The providers in the order the form offers them.
const PROVIDERS: [EmailProvider; 5] = [
    EmailProvider::Gmail,
    EmailProvider::Microsoft,
    EmailProvider::Yahoo,
    EmailProvider::Icloud,
    EmailProvider::Imap,
];

/// Where adding an inbox is.
#[derive(Debug, Clone, PartialEq)]
enum Adding {
    Closed,
    Open,
    /// Signing in to the mail server with the password.
    Connecting,
    /// The provider's page is open in the browser.
    SigningIn {
        url: String,
    },
    /// The browser sent the owner back; the server redeems the sign-in.
    Completing,
    /// The add's answer was lost: the server may have the inbox.
    Unconfirmed,
}

impl Adding {
    fn busy(&self) -> bool {
        matches!(
            self,
            Self::Connecting | Self::SigningIn { .. } | Self::Completing
        )
    }
}

/// A connected inbox handed to a bot, whose conversation about it starts
/// with this request.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Introduction {
    account: Uuid,
    bot: Uuid,
    request: Uuid,
}

/// One inbox.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct InboxRow {
    pub id: String,
    pub address: String,
    /// "Gmail · Connected", or "Removing…".
    pub detail: String,
    pub removing: bool,
    /// Paused, as after a restore: Resume shows.
    pub resumable: bool,
}

/// A provider the form offers.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct InboxProvider {
    pub id: String,
    /// "Microsoft" for Microsoft 365, so the track fits.
    pub label: String,
    pub chosen: bool,
}

/// A bot the new inbox can be handed to.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct InboxBot {
    /// None for "No bot for now".
    pub id: Option<String>,
    pub name: String,
}

/// The add form, while it shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct InboxForm {
    pub providers: Vec<InboxProvider>,
    /// Gmail's sign-in picks the account itself.
    pub asks_address: bool,
    /// The provider signs in through the browser.
    pub signs_in: bool,
    /// What the browser sign-in needs, or why this build cannot.
    pub sign_in_note: Option<String>,
    pub asks_password: bool,
    /// Any IMAP server: its servers and ports.
    pub asks_servers: bool,
    pub bots: Vec<InboxBot>,
    /// The bot chosen as the form opens: the one the pane was opened for.
    pub initial_bot: Option<String>,
    /// "Connect Gmail", "Connect email", "Connecting…".
    pub submit_label: String,
    pub can_submit: bool,
    /// "Finish signing in with Gmail in your browser…", while it waits.
    pub waiting: Option<String>,
    /// The sign-in page to open again.
    pub sign_in_url: Option<String>,
}

/// The Email pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct EmailState {
    pub loaded: bool,
    pub rows: Vec<InboxRow>,
    pub form: Option<InboxForm>,
    /// "Add email account" shows.
    pub can_add: bool,
    /// The bot conversation did not start: "Start bot conversation" shows.
    pub introducing: Option<String>,
    pub busy: bool,
    pub feedback: Option<String>,
    pub problem: Option<String>,
}

/// What the owner typed, as the form sends it.
#[derive(Clone, Default, PartialEq, JsObject)]
pub struct InboxFields {
    pub address: String,
    pub password: String,
    pub username: String,
    pub imap_host: String,
    pub imap_port: String,
    pub smtp_host: String,
    pub smtp_port: String,
    /// The bot to hand it to.
    pub bot: Option<String>,
}

impl std::fmt::Debug for InboxFields {
    // The password never prints.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InboxFields")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

pub struct Pane {
    owner: Owner,
    list: Listing<EmailAccount>,
    presets: Signal<Option<Vec<EmailPreset>>>,
    provider: Signal<EmailProvider>,
    adding: Signal<Adding>,
    /// The browser sign-in under way: cancelling it cancels the server's.
    signin: RefCell<Option<Spawned<()>>>,
    removal: Signal<Request<Uuid>>,
    /// The inbox whose Resume is under way.
    resuming: Signal<Option<Uuid>>,
    introduction: Signal<Option<Introduction>>,
    introducing: Signal<bool>,
    feedback: Signal<Option<String>>,
    error: Signal<Option<String>>,
    /// A bot whose conversation started: the window opens it.
    opened: Signal<Option<(Uuid, u64)>>,
}

impl Pane {
    fn new() -> Self {
        let pane = Self {
            owner: Owner::current(),
            list: Listing::new(),
            presets: signal(None),
            provider: signal(EmailProvider::Gmail),
            // The add form shows as soon as the pane has loaded, as on the
            // GPUI desktop; Add email account brings it back after an add.
            adding: signal(Adding::Open),
            signin: RefCell::default(),
            removal: signal(Request::Idle),
            resuming: signal(None),
            introduction: signal(None),
            introducing: signal(false),
            feedback: signal(None),
            error: signal(None),
            opened: signal(None),
        };
        let (list, owner) = (pane.list.clone(), pane.owner);
        spawn(async move {
            loop {
                if let Ok(server) = session::current() {
                    list.reload(owner, server.client.clone().email_accounts());
                }
                timer(POLL).await;
            }
        });
        pane
    }

    fn reload(&self) {
        if let Ok(server) = session::current() {
            self.list
                .reload(self.owner, server.client.clone().email_accounts());
        }
    }

    fn state(&self, bot: Option<Uuid>) -> EmailState {
        let adding = self.adding.get();
        let removal = self.removal.get();
        let introduction = self.introduction.get();
        let removing = removal.pending().copied();
        self.list.load.with(|load| {
            let loaded = load.items().is_some();
            let rows = load
                .items()
                .unwrap_or_default()
                .iter()
                .map(|account| row(account, removing == Some(account.id)))
                .collect();
            let form = form_shown(loaded, &adding).then(|| form(self.provider.get(), &adding, bot));
            EmailState {
                loaded,
                rows,
                can_add: loaded
                    && introduction.is_none()
                    && matches!(adding, Adding::Closed | Adding::Unconfirmed),
                form,
                introducing: introduction.map(|_| {
                    if self.introducing.get() {
                        "Starting conversation…"
                    } else {
                        "Start bot conversation"
                    }
                    .to_owned()
                }),
                busy: adding.busy()
                    || removal.busy()
                    || self.resuming.get().is_some()
                    || self.introducing.get(),
                feedback: self.feedback.get(),
                problem: problem(&adding, &removal, self.error.get(), load.error()),
            }
        })
    }

    /// Ends the browser sign-in under way, which cancels it on the server.
    fn stop_signin(&self) {
        if let Some(task) = self.signin.borrow_mut().take() {
            task.cancel();
        }
    }

    /// The inbox is connected: say so, and hand it to `bot` if one was chosen.
    fn connected(&self, account: EmailAccount, bot: Option<Uuid>) {
        self.feedback.try_set(Some(format!(
            "{} is connected. Every bot can use it when you ask.",
            account.config.address
        )));
        self.adding.try_set(Adding::Closed);
        let id = account.id;
        self.list.edit(|all| {
            all.retain(|a| a.id != id);
            all.push(account);
        });
        if let Some(bot) = bot {
            self.introduction.try_set(Some(Introduction {
                account: id,
                bot,
                request: Uuid::new_v4(),
            }));
            self.introduce();
        }
    }

    /// Starts the chosen bot's conversation about the new inbox; trying
    /// again sends the same request.
    fn introduce(&self) {
        let Some(intro) = self.introduction.try_get().flatten() else {
            return;
        };
        if self.introducing.get_untracked() {
            return;
        }
        let Ok(server) = session::current() else {
            return;
        };
        let client = server.client.clone();
        let (introduction, introducing, error, opened) =
            (self.introduction, self.introducing, self.error, self.opened);
        introducing.set(true);
        error.set(None);
        session::spawn_held(async move {
            let result = client
                .introduce_email(intro.account, intro.bot, intro.request)
                .await;
            introducing.try_set(false);
            match result {
                Ok(()) => {
                    introduction.try_set(None);
                    session::try_update(opened, |now| {
                        let serial = now.map_or(1, |(_, serial)| serial + 1);
                        *now = Some((intro.bot, serial));
                    });
                }
                Err(err) => {
                    error.try_set(Some(format!(
                        "Email connected, but the bot conversation could not start. {err}"
                    )));
                }
            }
        });
    }
}

/// The add form shows once the inboxes have loaded, until it is closed or
/// its add's answer was lost.
fn form_shown(loaded: bool, adding: &Adding) -> bool {
    loaded && !matches!(adding, Adding::Closed | Adding::Unconfirmed)
}

fn problem(
    adding: &Adding,
    removal: &Request<Uuid>,
    error: Option<String>,
    load: Option<&str>,
) -> Option<String> {
    let error = error.map(session::redact_keys);
    if *adding == Adding::Unconfirmed {
        return Some(match error {
            Some(error) => format!("{error} {ADD_UNKNOWN}"),
            None => ADD_UNKNOWN.to_owned(),
        });
    }
    session::problem(removal, session::RETRY_SAFE)
        .or(error)
        .or_else(|| load.map(str::to_owned))
}

fn status(account: &EmailAccount) -> &'static str {
    let paused = account.state == AccountState::Paused;
    match (&account.health, paused) {
        (AccountHealth::Restored, _) => "Paused after a restore",
        (_, true) => "Paused",
        (AccountHealth::Connected, false) => "Connected",
        (AccountHealth::Unchecked, false) => "Checking connection…",
        (AccountHealth::Failing(_), false) => "Check credentials and server settings",
    }
}

fn row(account: &EmailAccount, removing: bool) -> InboxRow {
    InboxRow {
        id: account.id.to_string(),
        address: account.config.address.clone(),
        detail: if removing {
            "Removing…".into()
        } else {
            format!("{} · {}", account.config.provider.label(), status(account))
        },
        removing,
        resumable: !removing && account.state == AccountState::Paused,
    }
}

fn form(provider: EmailProvider, adding: &Adding, bot: Option<Uuid>) -> InboxForm {
    let oauth = OAuth::for_email(provider);
    let busy = adding.busy();
    let bots = session::bots().with(|bots| {
        std::iter::once(InboxBot {
            id: None,
            name: "No bot for now".into(),
        })
        .chain(
            bots.list
                .iter()
                .filter(|b| b.cleanup.is_none())
                .map(|b| InboxBot {
                    id: Some(b.id.to_string()),
                    name: b.name.clone(),
                }),
        )
        .collect::<Vec<_>>()
    });
    InboxForm {
        providers: PROVIDERS
            .iter()
            .map(|p| InboxProvider {
                id: p.as_str().to_owned(),
                label: match p {
                    EmailProvider::Microsoft => "Microsoft".to_owned(),
                    other => other.label().to_owned(),
                },
                chosen: *p == provider,
            })
            .collect(),
        asks_address: provider != EmailProvider::Gmail,
        signs_in: oauth.is_some(),
        sign_in_note: oauth.map(|o| {
            if o.configured() {
                format!(
                    "Sign in with {} and allow mailbox access in your browser.",
                    o.label()
                )
            } else {
                format!(
                    "This build does not include {} sign-in. Use an official else.bot release.",
                    o.label()
                )
            }
        }),
        asks_password: oauth.is_none(),
        asks_servers: provider == EmailProvider::Imap,
        bots,
        initial_bot: bot.map(|b| b.to_string()),
        submit_label: if busy {
            "Connecting…".into()
        } else if let Some(o) = oauth {
            format!("Connect {}", o.label())
        } else {
            "Connect email".into()
        },
        can_submit: !busy && oauth.is_none_or(OAuth::configured),
        waiting: match adding {
            Adding::SigningIn { .. } => Some(format!(
                "Finish signing in with {} in your browser. This page will update automatically.",
                provider.label()
            )),
            Adding::Completing => Some(format!("Connecting your {} account…", provider.label())),
            _ => None,
        },
        sign_in_url: match adding {
            Adding::SigningIn { url } => Some(url.clone()),
            _ => None,
        },
    }
}

/// What connecting sends, checked.
#[derive(Debug, PartialEq)]
enum Connect {
    Password(Box<EmailConfig>, String),
    SignIn(OAuthKind, String),
}

/// Which browser sign-in, comparable for tests.
#[derive(Debug, Clone, Copy, PartialEq)]
enum OAuthKind {
    Google,
    Microsoft,
}

impl OAuthKind {
    fn provider(self) -> OAuth {
        match self {
            Self::Google => OAuth::Google,
            Self::Microsoft => OAuth::Microsoft,
        }
    }
}

fn prepare(
    provider: EmailProvider,
    presets: &[EmailPreset],
    fields: &InboxFields,
) -> Result<Connect, String> {
    let address = fields.address.trim().to_owned();
    if provider != EmailProvider::Gmail && !address.contains('@') {
        return Err("Enter your email address first.".into());
    }
    match provider {
        EmailProvider::Gmail => return Ok(Connect::SignIn(OAuthKind::Google, String::new())),
        EmailProvider::Microsoft => return Ok(Connect::SignIn(OAuthKind::Microsoft, address)),
        _ => {}
    }
    if fields.password.is_empty() {
        return Err("Enter an app password first.".into());
    }
    let config = if provider == EmailProvider::Imap {
        let port = |text: &str| {
            text.trim()
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or("Use a server port between 1 and 65535.")
        };
        let imap_port = port(&fields.imap_port)?;
        let smtp_port = port(&fields.smtp_port)?;
        let (imap, smtp) = (fields.imap_host.trim(), fields.smtp_host.trim());
        if imap.is_empty() || smtp.is_empty() {
            return Err("Enter both the incoming and outgoing mail servers.".into());
        }
        let username = fields.username.trim();
        EmailConfig {
            provider,
            username: if username.is_empty() {
                address.clone()
            } else {
                username.to_owned()
            },
            address,
            imap: EmailEndpoint {
                host: imap.to_owned(),
                port: imap_port,
                start_tls: imap_port == 143,
            },
            smtp: EmailEndpoint {
                host: smtp.to_owned(),
                port: smtp_port,
                start_tls: smtp_port == 587,
            },
            archive_folder: "Archive".into(),
            trash_folder: "Trash".into(),
            drafts_folder: "Drafts".into(),
            sent_folder: "Sent".into(),
        }
    } else {
        preset_config(presets, provider, &address)
            .ok_or("This server has no preset for that provider.")?
    };
    Ok(Connect::Password(Box::new(config), fields.password.clone()))
}

fn parse_bot(bot: Option<&str>) -> Option<Uuid> {
    bot.and_then(|id| Uuid::parse_str(id).ok())
}

/// The pane and the bot it was opened for, if any.
struct Opened {
    pane: Pane,
    bot: Option<Uuid>,
}

/// Settings → Email.
#[module]
pub struct SettingsEmail;

#[module]
impl SettingsEmail {
    /// Opens the pane; its add form shows once it loads, with `bot` chosen.
    pub fn open(bot: Option<String>, _cx: &mut ModuleCx) -> Lease {
        let bot = parse_bot(bot.as_deref());
        forms::open(move || Opened {
            pane: Pane::new(),
            bot,
        })
    }

    /// The pane, live.
    pub fn state(pane: Lease, _cx: &mut ModuleCx) -> Result<Memo<EmailState>, String> {
        forms::state(pane, |opened: &Opened| opened.pane.state(opened.bot))
    }

    /// A bot whose conversation about a new inbox started, with a serial
    /// that changes each time: the window opens it.
    pub fn opened(pane: Lease, _cx: &mut ModuleCx) -> Result<Memo<Option<String>>, String> {
        forms::state(pane, |opened: &Opened| {
            opened
                .pane
                .opened
                .get()
                .map(|(bot, serial)| format!("{bot}#{serial}"))
        })
    }

    /// Reads the list again, and clears the last action's lines.
    pub fn reload(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = &forms::get::<Opened>(pane)?.pane;
        if !pane.removal.with_untracked(Request::busy) {
            pane.removal.set(Request::Idle);
        }
        if pane.adding.get_untracked() == Adding::Unconfirmed {
            pane.adding.set(Adding::Closed);
        }
        pane.error.set(None);
        pane.reload();
        Ok(())
    }

    /// Opens the add form, loading the server's provider settings once.
    pub fn add(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = &forms::get::<Opened>(pane)?.pane;
        if pane.adding.get_untracked().busy() {
            return Ok(());
        }
        pane.adding.set(Adding::Open);
        pane.feedback.set(None);
        pane.error.set(None);
        Ok(())
    }

    /// Chooses the form's provider (`"gmail"`, `"microsoft"`, `"yahoo"`,
    /// `"icloud"`, `"imap"`).
    pub fn choose(pane: Lease, provider: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = &forms::get::<Opened>(pane)?.pane;
        if pane.adding.get_untracked().busy() {
            return Ok(());
        }
        let provider = EmailProvider::from(provider);
        if PROVIDERS.contains(&provider) {
            pane.provider.set(provider);
            pane.error.set(None);
        }
        Ok(())
    }

    /// Connects the inbox from `fields`. With a password it signs in to the
    /// mail server; a browser sign-in resolves to the page to open, and the
    /// pane follows it until the browser sends the owner back.
    pub async fn connect(pane: Lease, fields: InboxFields) -> Result<Option<String>, String> {
        let opened = forms::get::<Opened>(pane)?;
        let pane = &opened.pane;
        if pane.adding.get_untracked().busy() {
            return Ok(None);
        }
        let client = session::current()?.client.clone();
        let provider = pane.provider.get_untracked();
        let bot = parse_bot(fields.bot.as_deref());
        let presets = match pane.presets.get_untracked() {
            Some(presets) => presets,
            None if matches!(provider, EmailProvider::Yahoo | EmailProvider::Icloud) => {
                match client.clone().email_presets().await {
                    Ok(presets) => {
                        pane.presets.try_set(Some(presets.clone()));
                        presets
                    }
                    Err(err) => {
                        pane.error.try_set(Some(err.to_string()));
                        return Ok(None);
                    }
                }
            }
            None => Vec::new(),
        };
        let connect = match prepare(provider, &presets, &fields) {
            Ok(connect) => connect,
            Err(error) => {
                pane.error.set(Some(error));
                return Ok(None);
            }
        };
        pane.error.set(None);
        pane.feedback.set(None);
        match connect {
            Connect::Password(config, password) => {
                pane.adding.set(Adding::Connecting);
                let result = client.connect_email(*config, password).await;
                if pane.adding.try_get() != Some(Adding::Connecting) {
                    return Ok(None);
                }
                match result {
                    Ok(account) => pane.connected(account, bot),
                    Err(err) if err.outcome_unknown() => {
                        pane.adding.try_set(Adding::Unconfirmed);
                        pane.error.try_set(Some(err.to_string()));
                    }
                    Err(err) => {
                        pane.adding.try_set(Adding::Open);
                        pane.error.try_set(Some(err.to_string()));
                    }
                }
                Ok(None)
            }
            Connect::SignIn(kind, address) => {
                pane.adding.set(Adding::Connecting);
                let started = SignIn::start(client, kind.provider(), address, Finish::Page).await;
                if pane.adding.try_get() != Some(Adding::Connecting) {
                    return Ok(None);
                }
                let signin = match started {
                    Ok(signin) => signin,
                    Err(err) => {
                        pane.adding.try_set(Adding::Open);
                        pane.error.try_set(Some(err.to_string()));
                        return Ok(None);
                    }
                };
                let url = signin.authorization.authorization_url.clone();
                pane.adding.set(Adding::SigningIn { url: url.clone() });
                let task = follow_signin(opened.clone(), signin, bot);
                pane.stop_signin();
                *pane.signin.borrow_mut() = Some(task);
                Ok(Some(url))
            }
        }
    }

    /// Stops the browser sign-in under way, or closes the form.
    pub fn cancel(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = &forms::get::<Opened>(pane)?.pane;
        pane.stop_signin();
        if pane.adding.get_untracked() != Adding::Completing {
            pane.adding.set(Adding::Closed);
            pane.error.set(None);
        }
        Ok(())
    }

    /// Starts the chosen bot's conversation about the new inbox again.
    pub fn introduce(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<Opened>(pane)?.pane.introduce();
        Ok(())
    }

    /// Removes inbox `id` for every bot, once the owner confirmed. A
    /// removal whose answer is lost counts as done once the list no longer
    /// has it.
    pub fn remove(pane: Lease, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = &forms::get::<Opened>(pane)?.pane;
        let id = Uuid::parse_str(&id).map_err(|_| "This inbox is unknown.".to_owned())?;
        let address = pane
            .list
            .load
            .with_untracked(|load| {
                load.items()
                    .and_then(|all| all.iter().find(|a| a.id == id))
                    .map(|a| a.config.address.clone())
            })
            .unwrap_or_default();
        let client = session::current()?.client.clone();
        let (list, removal, feedback, introduction) = (
            pane.list.clone(),
            pane.removal,
            pane.feedback,
            pane.introduction,
        );
        feedback.set(None);
        session::submit(
            removal,
            id,
            move |id| async move {
                let removed = client.clone().remove_email(id).await;
                // The list settles a lost answer and refreshes the rows.
                let listed = client.email_accounts().await;
                let still = listed
                    .as_ref()
                    .ok()
                    .map(|all| all.iter().any(|a| a.id == id));
                reconcile_removal(removed, still).map(|()| listed.ok())
            },
            move |listed: Option<Vec<EmailAccount>>| {
                list.edit(|all| match listed {
                    Some(listed) => *all = listed,
                    None => all.retain(|a| a.id != id),
                });
                session::try_update(introduction, |intro| {
                    if intro.is_some_and(|i| i.account == id) {
                        *intro = None;
                    }
                });
                feedback.try_set(Some(format!(
                    "{address} is removed. Add it again any time to reconnect."
                )));
                removal.try_set(Request::Idle);
            },
        );
        Ok(())
    }

    /// Resumes paused inbox `id`, as after a restore; its grants and
    /// triggers stay. Resuming twice is safe, so a lost answer is retried
    /// by pressing Resume again.
    pub fn resume(pane: Lease, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = &forms::get::<Opened>(pane)?.pane;
        let id = Uuid::parse_str(&id).map_err(|_| "This inbox is unknown.".to_owned())?;
        if pane.resuming.get_untracked().is_some() {
            return Ok(());
        }
        let client = session::current()?.client.clone();
        let (list, resuming, feedback, error) =
            (pane.list.clone(), pane.resuming, pane.feedback, pane.error);
        resuming.set(Some(id));
        feedback.set(None);
        error.set(None);
        session::spawn_held(async move {
            let result = client.resume_email(id).await;
            resuming.try_set(None);
            match result {
                Ok(resumed) => {
                    feedback.try_set(Some(format!("{} is resumed.", resumed.config.address)));
                    list.edit(|all| replace(all, resumed));
                }
                Err(err) => {
                    error.try_set(Some(err.to_string()));
                }
            }
        });
        Ok(())
    }

    /// Closes the pane; a browser sign-in under way is cancelled.
    pub fn close(pane: Lease, _cx: &mut ModuleCx) {
        if let Ok(opened) = forms::get::<Opened>(pane) {
            opened.pane.stop_signin();
        }
        forms::close(pane);
    }
}

/// Puts `resumed` in its row's place.
fn replace(all: &mut [EmailAccount], resumed: EmailAccount) {
    if let Some(row) = all.iter_mut().find(|a| a.id == resumed.id) {
        *row = resumed;
    }
}

/// Waits for the browser to send the owner back, then redeems the sign-in.
/// Cancelling the task drops `signin`, which cancels it on the server.
fn follow_signin(
    opened: std::rc::Rc<Opened>,
    mut signin: SignIn,
    bot: Option<Uuid>,
) -> Spawned<()> {
    let owner = opened.pane.owner;
    owner.run(|| {
        spawn(async move {
            let pane = &opened.pane;
            let result = async {
                let callback = signin.wait().await?;
                pane.adding.try_set(Adding::Completing);
                signin.finish(callback).await.map_err(|err| err.to_string())
            }
            .await;
            match result {
                Ok(account) => pane.connected(account, bot),
                Err(error) => {
                    pane.adding.try_set(Adding::Open);
                    pane.error.try_set(Some(error));
                }
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(address: &str, password: &str) -> InboxFields {
        InboxFields {
            address: address.into(),
            password: password.into(),
            imap_port: "993".into(),
            smtp_port: "465".into(),
            ..InboxFields::default()
        }
    }

    fn account(state: AccountState, health: AccountHealth) -> EmailAccount {
        EmailAccount {
            id: Uuid::nil(),
            config: EmailConfig {
                provider: EmailProvider::Gmail,
                address: "me@gmail.com".into(),
                username: "me@gmail.com".into(),
                imap: EmailEndpoint {
                    host: "imap.gmail.com".into(),
                    port: 993,
                    start_tls: false,
                },
                smtp: EmailEndpoint {
                    host: "smtp.gmail.com".into(),
                    port: 465,
                    start_tls: false,
                },
                archive_folder: "Archive".into(),
                trash_folder: "Trash".into(),
                drafts_folder: "Drafts".into(),
                sent_folder: "Sent".into(),
            },
            generation: 1,
            state,
            health,
        }
    }

    #[test]
    fn the_add_form_shows_once_the_inboxes_load_until_it_closes() {
        assert!(!form_shown(false, &Adding::Open), "nothing to add to yet");
        assert!(form_shown(true, &Adding::Open));
        assert!(
            form_shown(true, &Adding::Connecting),
            "the form says it connects"
        );
        assert!(
            !form_shown(true, &Adding::Closed),
            "Add email account opens it again"
        );
        assert!(
            !form_shown(true, &Adding::Unconfirmed),
            "the inbox may exist already"
        );
    }

    #[test]
    fn a_row_says_how_the_inbox_is_doing() {
        let ok = row(
            &account(AccountState::Active, AccountHealth::Connected),
            false,
        );
        assert_eq!(ok.detail, "Gmail · Connected");
        assert_eq!(
            row(
                &account(AccountState::Paused, AccountHealth::Connected),
                false
            )
            .detail,
            "Gmail · Paused"
        );
        assert_eq!(
            row(
                &account(AccountState::Active, AccountHealth::Failing("x".into())),
                false
            )
            .detail,
            "Gmail · Check credentials and server settings"
        );
        assert_eq!(
            row(
                &account(AccountState::Active, AccountHealth::Connected),
                true
            )
            .detail,
            "Removing…"
        );
        let restored = row(
            &account(AccountState::Paused, AccountHealth::Restored),
            false,
        );
        assert_eq!(restored.detail, "Gmail · Paused after a restore");
        assert!(restored.resumable);
        assert!(!ok.resumable, "an active inbox has nothing to resume");
    }

    #[test]
    fn a_resumed_inbox_replaces_its_paused_row() {
        let mut all = vec![account(AccountState::Paused, AccountHealth::Restored)];
        replace(
            &mut all,
            account(AccountState::Active, AccountHealth::Unchecked),
        );
        assert_eq!(row(&all[0], false).detail, "Gmail · Checking connection…");
        assert!(!row(&all[0], false).resumable);
    }

    #[test]
    fn gmail_and_microsoft_sign_in_through_the_browser() {
        assert_eq!(
            prepare(EmailProvider::Gmail, &[], &fields("", "")),
            Ok(Connect::SignIn(OAuthKind::Google, String::new()))
        );
        assert_eq!(
            prepare(EmailProvider::Microsoft, &[], &fields(" me@corp.com ", "")),
            Ok(Connect::SignIn(OAuthKind::Microsoft, "me@corp.com".into()))
        );
        assert_eq!(
            prepare(EmailProvider::Microsoft, &[], &fields("me", "")),
            Err("Enter your email address first.".into())
        );
    }

    #[test]
    fn an_imap_server_needs_a_password_servers_and_valid_ports() {
        let mut typed = fields("me@example.com", "");
        assert_eq!(
            prepare(EmailProvider::Imap, &[], &typed),
            Err("Enter an app password first.".into())
        );
        typed.password = "app-pass".into();
        assert_eq!(
            prepare(EmailProvider::Imap, &[], &typed),
            Err("Enter both the incoming and outgoing mail servers.".into())
        );
        typed.imap_host = "imap.example.com".into();
        typed.smtp_host = "smtp.example.com".into();
        typed.smtp_port = "0".into();
        assert_eq!(
            prepare(EmailProvider::Imap, &[], &typed),
            Err("Use a server port between 1 and 65535.".into())
        );
        typed.imap_port = "143".into();
        typed.smtp_port = "587".into();
        let Ok(Connect::Password(config, password)) = prepare(EmailProvider::Imap, &[], &typed)
        else {
            panic!("a valid server");
        };
        assert_eq!(password, "app-pass");
        assert_eq!(config.username, "me@example.com");
        assert!(config.imap.start_tls);
        assert!(config.smtp.start_tls);
    }

    #[test]
    fn a_preset_provider_without_a_preset_says_so() {
        assert_eq!(
            prepare(EmailProvider::Yahoo, &[], &fields("me@yahoo.com", "pw")),
            Err("This server has no preset for that provider.".into())
        );
    }

    #[test]
    fn a_lost_add_says_the_inbox_may_exist() {
        assert_eq!(
            problem(
                &Adding::Unconfirmed,
                &Request::Idle,
                Some("Server error.".into()),
                None
            )
            .as_deref(),
            Some(
                "Server error. The server may have added this inbox. Check the list before adding it again."
            )
        );
        assert!(!Adding::Unconfirmed.busy());
        assert!(Adding::Completing.busy());
    }

    #[test]
    fn fields_never_print_the_password() {
        assert!(!format!("{:?}", fields("me@x.com", "hunter2")).contains("hunter2"));
    }
}
