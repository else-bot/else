//! Settings › Providers: how each provider connects on the server, its
//! CLI's own login (Direct) or a gateway with a Vault credential
//! (CLIProxyAPI), and which models its picker shows. Each provider has a
//! draft and one [`Phase`]; a save carries the revision it was drafted
//! from, so a repeat after an unknown outcome is refused as a conflict
//! instead of applying twice, and the pane then reloads. The wording
//! follows the GPUI app's `connection/providers`.

use std::collections::BTreeSet;
use std::rc::Rc;

use else_wire::provider_access::{
    Credential, Mode, Outcome, ProviderAccess, Proxy, Save, Test, Tested,
};
use nsh_core::prelude::*;

use crate::scopes::{Lease, Registry as _, Scopes};
use crate::session;

/// The models a draft shows beyond, or hides from, the provider's own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    pub added: BTreeSet<String>,
    pub removed: BTreeSet<String>,
}

impl Overrides {
    pub fn new(provider: &ProviderAccess) -> Self {
        let Some(proxy) = &provider.proxy else {
            return Self::default();
        };
        Self {
            added: proxy.added_models.iter().cloned().collect(),
            removed: proxy.removed_models.iter().cloned().collect(),
        }
    }

    fn shows(&self, model: &str, saved: &ProviderAccess) -> bool {
        if self.added.contains(model) {
            return true;
        }
        // The server already applied its family rule; recover the default
        // from its preview and the saved overrides.
        let own_family = saved
            .proxy
            .as_ref()
            .is_some_and(|proxy| proxy.removed_models.iter().any(|id| id == model))
            || (saved.shown_models.iter().any(|id| id == model)
                && saved
                    .proxy
                    .as_ref()
                    .is_none_or(|proxy| !proxy.added_models.iter().any(|id| id == model)));
        own_family && !self.removed.contains(model)
    }

    pub fn shown<'a>(&'a self, saved: &'a ProviderAccess) -> impl Iterator<Item = &'a str> {
        let known =
            |id: &&String| saved.listed_models.contains(id) || saved.shown_models.contains(id);
        saved
            .listed_models
            .iter()
            .chain(
                saved
                    .shown_models
                    .iter()
                    .filter(|id| !saved.listed_models.contains(id)),
            )
            .chain(self.added.iter().filter(move |id| !known(id)))
            .map(String::as_str)
            .filter(|model| self.shows(model, saved))
    }

    pub fn hidden<'a>(&'a self, saved: &'a ProviderAccess) -> impl Iterator<Item = &'a str> {
        saved
            .listed_models
            .iter()
            .map(String::as_str)
            .filter(|model| !self.shows(model, saved))
    }

    /// Shows `model`, listed or typed: a gateway may serve models the CLI
    /// does not list.
    pub fn add(&mut self, model: &str, saved: &ProviderAccess) {
        let model = model.trim();
        if model.is_empty()
            || model.contains(char::is_whitespace)
            || self.shown(saved).any(|id| id == model)
        {
            return;
        }
        if !self.removed.remove(model) {
            self.added.insert(model.to_owned());
        }
    }

    pub fn remove(&mut self, model: &str, saved: &ProviderAccess) {
        if self.shown(saved).any(|id| id == model) && !self.added.remove(model) {
            self.removed.insert(model.to_owned());
        }
    }

    /// A model this draft adds, which a connection test tries: it may be
    /// the only one the gateway serves.
    pub fn newly_added<'a>(&'a self, saved: &ProviderAccess) -> Option<&'a str> {
        let before = Self::new(saved);
        self.added
            .iter()
            .find(|id| !before.added.contains(*id))
            .map(String::as_str)
    }

    pub fn dirty(&self, saved: &ProviderAccess) -> bool {
        self != &Self::new(saved)
    }
}

/// What the owner changed and has not saved.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub mode: Mode,
    pub url: String,
    pub credential: Option<Credential>,
    pub models: Overrides,
}

impl Draft {
    pub fn of(saved: &ProviderAccess) -> Self {
        let proxy = saved.proxy.as_ref();
        Self {
            mode: saved.mode,
            url: proxy.map_or(String::new(), |proxy| proxy.base_url.clone()),
            credential: proxy.map(|proxy| proxy.credential.clone()),
            models: Overrides::new(saved),
        }
    }

    pub fn test_request(&self) -> Option<Test> {
        let base_url = self.url.trim().to_owned();
        if self.mode != Mode::Proxy || base_url.is_empty() {
            return None;
        }
        Some(Test {
            base_url,
            credential: self.credential.clone()?,
            model: None,
        })
    }

    pub fn dirty(&self, saved: &ProviderAccess) -> bool {
        if self.mode != saved.mode {
            return true;
        }
        if self.mode == Mode::Direct {
            return false;
        }
        let Some(proxy) = &saved.proxy else {
            return true;
        };
        self.url.trim() != proxy.base_url
            || self
                .credential
                .as_ref()
                .is_some_and(|credential| *credential != proxy.credential)
            || self.models.dirty(saved)
    }

    /// The save, from the revision `saved` was read at. A Direct save keeps
    /// the saved proxy.
    pub fn save_request(&self, saved: &ProviderAccess) -> Option<Save> {
        let proxy = match self.mode {
            Mode::Direct => saved.proxy.clone(),
            Mode::Proxy => {
                let Test {
                    base_url,
                    credential,
                    ..
                } = self.test_request()?;
                Some(Proxy {
                    base_url,
                    credential,
                    added_models: self.models.added.iter().cloned().collect(),
                    removed_models: self.models.removed.iter().cloned().collect(),
                })
            }
        };
        Some(Save {
            expected_revision: saved.revision,
            mode: self.mode,
            proxy,
        })
    }
}

/// Where a provider's card is.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Idle,
    Testing,
    Saving,
    Reloading,
    Tested(Tested),
    TestFailed(String),
    SaveFailed(String),
    /// The save may or may not have applied; Revert reloads.
    SaveUnconfirmed(String),
    Saved,
    Reloaded,
    ReloadFailed(String),
}

impl Phase {
    fn busy(&self) -> bool {
        matches!(self, Self::Saving | Self::Testing | Self::Reloading)
    }

    fn locked(&self) -> bool {
        self.busy() || matches!(self, Self::ReloadFailed(_))
    }
}

/// One provider: what the server has, the owner's draft, and its phase.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub saved: ProviderAccess,
    pub draft: Draft,
    pub phase: Phase,
}

impl Card {
    pub fn new(saved: ProviderAccess) -> Self {
        Self {
            draft: Draft::of(&saved),
            saved,
            phase: Phase::Idle,
        }
    }

    /// A change of the draft: a saved note goes, and a connection change
    /// forgets the last test.
    fn edited(&mut self, connection: bool) {
        if matches!(
            self.phase,
            Phase::Saved | Phase::SaveFailed(_) | Phase::Reloaded
        ) || (connection && matches!(self.phase, Phase::Tested(_) | Phase::TestFailed(_)))
        {
            self.phase = Phase::Idle;
        }
    }

    pub fn edit(&mut self, edit: Edit) {
        if self.phase.locked() || !self.saved.proxy_supported {
            return;
        }
        let connection = !matches!(edit, Edit::Add(_) | Edit::Remove(_));
        match edit {
            Edit::Mode(mode) => {
                if self.draft.mode == mode {
                    return;
                }
                // Leaving Proxy drops the proxy draft, which a Direct save
                // would never keep.
                if mode == Mode::Direct {
                    self.draft = Draft::of(&self.saved);
                }
                self.draft.mode = mode;
            }
            Edit::Url(url) => self.draft.url = url,
            Edit::Credential(credential) => self.draft.credential = Some(credential),
            Edit::Add(model) => self.draft.models.add(&model, &self.saved),
            Edit::Remove(model) => self.draft.models.remove(&model, &self.saved),
        }
        self.edited(connection);
    }

    pub fn can_save(&self) -> bool {
        !self.phase.locked()
            && self.draft.dirty(&self.saved)
            && (self.draft.mode == Mode::Direct || self.draft.test_request().is_some())
    }

    /// Starts a test; the request to send.
    pub fn begin_test(&mut self) -> Option<Test> {
        if self.phase.locked() {
            return None;
        }
        let mut test = self.draft.test_request()?;
        test.model = self
            .draft
            .models
            .newly_added(&self.saved)
            .map(str::to_owned);
        self.phase = Phase::Testing;
        Some(test)
    }

    pub fn tested(&mut self, result: Result<Tested, String>) {
        if self.phase == Phase::Testing {
            self.phase = match result {
                Ok(tested) => Phase::Tested(tested),
                Err(error) => Phase::TestFailed(error),
            };
        }
    }

    /// Starts a save; the request to send.
    pub fn begin_save(&mut self) -> Option<Save> {
        if !self.can_save() {
            return None;
        }
        let save = self.draft.save_request(&self.saved)?;
        self.phase = Phase::Saving;
        Some(save)
    }

    /// The save's answer: what the server now has, a conflict (another
    /// change, or this one applied before), an unknown outcome or a refusal.
    /// True when the pane reloads next.
    pub fn saved(&mut self, result: SaveResult) -> bool {
        if self.phase != Phase::Saving {
            return false;
        }
        match result {
            SaveResult::Saved(saved) => {
                *self = Self {
                    phase: Phase::Saved,
                    ..Self::new(*saved)
                }
            }
            SaveResult::Conflict => {
                self.phase = Phase::Reloading;
                return true;
            }
            SaveResult::Unknown(error) => self.phase = Phase::SaveUnconfirmed(error),
            SaveResult::Failed(error) => self.phase = Phase::SaveFailed(error),
        }
        false
    }

    /// Revert: back to what is saved; after an unknown outcome the saved
    /// copy may be stale, so true asks for a reload instead.
    pub fn revert(&mut self) -> bool {
        if self.phase.locked() {
            return false;
        }
        if matches!(self.phase, Phase::SaveUnconfirmed(_)) {
            self.phase = Phase::Reloading;
            return true;
        }
        *self = Self::new(self.saved.clone());
        false
    }

    /// Starts a reload after a conflict; false while busy.
    pub fn begin_reload(&mut self) -> bool {
        if self.phase.busy() {
            return false;
        }
        self.phase = Phase::Reloading;
        true
    }

    pub fn reloaded(&mut self, result: Result<ProviderAccess, String>) {
        if self.phase != Phase::Reloading {
            return;
        }
        match result {
            Ok(saved) => {
                *self = Self {
                    phase: Phase::Reloaded,
                    ..Self::new(saved)
                }
            }
            Err(error) => self.phase = Phase::ReloadFailed(error),
        }
    }
}

/// A change of a draft.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Mode(Mode),
    Url(String),
    Credential(Credential),
    Add(String),
    Remove(String),
}

/// How a save ended.
#[derive(Debug, Clone, PartialEq)]
pub enum SaveResult {
    Saved(Box<ProviderAccess>),
    Conflict,
    Unknown(String),
    Failed(String),
}

fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Direct => "Direct CLI login",
        Mode::Proxy => "CLIProxyAPI",
    }
}

fn host(base_url: &str) -> &str {
    let rest = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

fn credential_label(credential: &Credential) -> String {
    format!("{} · {}", credential.entry, credential.variable)
}

/// What TSX passes for a credential: its entry and variable.
fn credential_value(credential: &Credential) -> String {
    format!("{}\u{1f}{}", credential.entry, credential.variable)
}

/// A provider in the list.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ProviderRow {
    pub id: String,
    pub label: String,
    /// `Direct CLI login`, `Proxy · 127.0.0.1:8317`.
    pub route: String,
    pub available: bool,
    /// It has unsaved changes.
    pub dirty: bool,
}

/// A choice of a picker.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// A line in a tone (`"muted"`, `"success"`, `"warning"`, `"danger"`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Line {
    pub text: String,
    pub tone: String,
    /// A heading over `text`, for a test's outcome.
    pub title: Option<String>,
}

/// The selected provider's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ProviderDetail {
    pub id: String,
    pub label: String,
    /// `Saved · Direct CLI login`.
    pub saved_note: String,
    pub available: bool,
    pub unavailable_reason: Option<String>,
    /// It can connect through a proxy.
    pub proxy_supported: bool,
    /// `"direct"` or `"proxy"`, as drafted.
    pub mode: String,
    pub url: String,
    pub url_hint: String,
    /// The drafted credential's value, as `credentials` lists it.
    pub credential: Option<String>,
    pub credentials: Vec<Choice>,
    /// The Vault could be read.
    pub vault_loaded: bool,
    pub credential_missing: Option<String>,
    /// `Listed by the CLI: …`.
    pub listed: String,
    pub shown_models: Vec<String>,
    /// Listed models the picker hides, to add.
    pub hidden_models: Vec<String>,
    pub family_note: String,
    pub test: Option<Line>,
    pub status: Option<Line>,
    pub locked: bool,
    pub testing: bool,
    pub can_test: bool,
    pub can_save: bool,
    pub can_revert: bool,
    pub save_label: String,
    /// Reload, after a reload failed.
    pub can_reload: bool,
}

/// The pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ProvidersState {
    /// `"loading"`, `"failed"`, `"empty"` or `"ready"`.
    pub view: String,
    pub error: Option<String>,
    pub vault_error: Option<String>,
    pub providers: Vec<ProviderRow>,
    pub selected: Option<String>,
    pub detail: Option<ProviderDetail>,
}

/// What the pane holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Pane {
    #[default]
    Loading,
    Failed(String),
    Ready {
        cards: Vec<Card>,
        selected: usize,
        /// The Vault's credentials; none when it could not be read.
        credentials: Option<Vec<Credential>>,
        vault_error: Option<String>,
    },
}

fn row(card: &Card) -> ProviderRow {
    let route = match (&card.saved.mode, &card.saved.proxy) {
        (Mode::Proxy, Some(proxy)) => format!("Proxy · {}", host(&proxy.base_url)),
        (Mode::Proxy, None) => "CLIProxyAPI".to_owned(),
        (Mode::Direct, _) => "Direct CLI login".to_owned(),
    };
    ProviderRow {
        id: card.saved.provider.clone(),
        label: card.saved.label.clone(),
        route,
        available: card.saved.available,
        dirty: card.saved.proxy_supported && card.draft.dirty(&card.saved),
    }
}

fn detail(card: &Card, credentials: Option<&[Credential]>) -> ProviderDetail {
    let saved = &card.saved;
    let missing = saved.proxy.as_ref().and_then(|proxy| {
        credentials
            .filter(|choices| !choices.contains(&proxy.credential))
            .map(|_| {
                format!(
                    "The saved credential {} is missing from the Vault.",
                    credential_label(&proxy.credential)
                )
            })
    });
    let line = |text: String, tone: &str| {
        Some(Line {
            text,
            tone: tone.into(),
            title: None,
        })
    };
    let test = match &card.phase {
        Phase::Tested(tested) => {
            let (title, tone) = match tested.outcome {
                Outcome::Connected => ("Connected", "success"),
                Outcome::Unreachable => ("Unreachable", "warning"),
                Outcome::Rejected => ("Credentials rejected", "danger"),
                Outcome::Unsupported => ("Unsupported protocol or model", "warning"),
            };
            Some(Line {
                text: tested.message.clone(),
                tone: tone.into(),
                title: Some(title.into()),
            })
        }
        Phase::TestFailed(error) => {
            line(format!("Couldn't test the connection. {error}"), "warning")
        }
        _ => None,
    };
    let status = match &card.phase {
        Phase::SaveFailed(error) => line(error.clone(), "danger"),
        Phase::SaveUnconfirmed(error) => {
            line(format!("Couldn't confirm the save. {error}"), "warning")
        }
        Phase::Saved => line("Saved.".into(), "success"),
        Phase::Reloading => line("Settings changed elsewhere. Reloading…".into(), "muted"),
        Phase::Reloaded => line(
            "Settings changed elsewhere. Loaded the latest settings.".into(),
            "muted",
        ),
        Phase::ReloadFailed(error) => line(
            format!("Settings changed elsewhere. Couldn't reload them. {error}"),
            "danger",
        ),
        _ => None,
    };
    let listed = saved.listed_models.join(", ");
    ProviderDetail {
        id: saved.provider.clone(),
        label: saved.label.clone(),
        saved_note: format!("Saved · {}", mode_label(saved.mode)),
        available: saved.available,
        unavailable_reason: saved.unavailable_reason.clone(),
        proxy_supported: saved.proxy_supported,
        mode: match card.draft.mode {
            Mode::Direct => "direct",
            Mode::Proxy => "proxy",
        }
        .into(),
        url: card.draft.url.clone(),
        url_hint: saved.url_hint.clone(),
        credential: card.draft.credential.as_ref().map(credential_value),
        credentials: credentials
            .unwrap_or_default()
            .iter()
            .map(|credential| Choice {
                value: credential_value(credential),
                label: credential_label(credential),
            })
            .collect(),
        vault_loaded: credentials.is_some(),
        credential_missing: missing,
        listed: if listed.is_empty() {
            "The CLI lists no models.".into()
        } else {
            format!("Listed by the CLI: {listed}")
        },
        shown_models: card.draft.models.shown(saved).map(str::to_owned).collect(),
        hidden_models: card.draft.models.hidden(saved).map(str::to_owned).collect(),
        family_note: format!(
            "{} Cross-family models depend on the proxy's protocol translation and may reject this provider's reasoning levels or service tiers.",
            saved.family_hint
        ),
        test,
        status,
        locked: card.phase.locked(),
        testing: card.phase == Phase::Testing,
        can_test: !card.phase.locked() && card.draft.test_request().is_some(),
        can_save: card.can_save(),
        can_revert: !card.phase.locked()
            && (card.draft.dirty(&saved.clone())
                || matches!(card.phase, Phase::SaveUnconfirmed(_))),
        save_label: if card.phase == Phase::Saving {
            "Saving…".into()
        } else {
            format!("Save {}", saved.label)
        },
        can_reload: matches!(card.phase, Phase::ReloadFailed(_)),
    }
}

pub fn state(pane: &Pane) -> ProvidersState {
    match pane {
        Pane::Loading => ProvidersState {
            view: "loading".into(),
            ..Default::default()
        },
        Pane::Failed(error) => ProvidersState {
            view: "failed".into(),
            error: Some(error.clone()),
            ..Default::default()
        },
        Pane::Ready {
            cards,
            selected,
            credentials,
            vault_error,
        } => ProvidersState {
            view: if cards.is_empty() { "empty" } else { "ready" }.into(),
            error: None,
            vault_error: vault_error.clone(),
            providers: cards.iter().map(row).collect(),
            selected: cards.get(*selected).map(|card| card.saved.provider.clone()),
            detail: cards
                .get(*selected)
                .map(|card| detail(card, credentials.as_deref())),
        },
    }
}

struct Open {
    pane: Signal<Pane>,
    owner: Owner,
}

thread_local! {
    static OPEN: Scopes<(), Rc<Open>> = Scopes::new("The Providers pane is closed.");
}

/// Closes the pane, as a switch of servers does.
pub(crate) fn close_all() {
    OPEN.close_all();
}

async fn vault() -> Result<Vec<Credential>, String> {
    let client = session::current()?.client.clone();
    let entries = client
        .vault()
        .await
        .map_err(|e| session::redact_keys(e.to_string()))?;
    Ok(entries
        .into_iter()
        .flat_map(|entry| {
            entry.env.into_iter().map(move |variable| Credential {
                entry: entry.name.clone(),
                variable,
            })
        })
        .collect())
}

async fn providers() -> Result<Vec<ProviderAccess>, String> {
    let client = session::current()?.client.clone();
    client
        .provider_access()
        .await
        .map_err(|e| session::redact_keys(e.to_string()))
}

impl Open {
    fn run(self: &Rc<Self>, future: impl std::future::Future<Output = ()> + 'static) {
        self.owner.run(|| drop(spawn(future)));
    }

    fn load(self: &Rc<Self>) {
        let pane = self.pane;
        let _ = session::try_update(pane, |pane| *pane = Pane::Loading);
        self.run(async move {
            let (list, credentials) = futures_util::join!(providers(), vault());
            let _ = session::try_update(pane, |pane| {
                *pane = match list {
                    Ok(list) => {
                        let (credentials, vault_error) = match credentials {
                            Ok(credentials) => (Some(credentials), None),
                            Err(error) => (
                                None,
                                Some(format!("Couldn't load Vault credentials. {error}")),
                            ),
                        };
                        Pane::Ready {
                            cards: list.into_iter().map(Card::new).collect(),
                            selected: 0,
                            credentials,
                            vault_error,
                        }
                    }
                    Err(error) => Pane::Failed(error),
                };
            });
        });
    }

    /// Changes provider `id`'s card; what `f` returned.
    fn card<R>(&self, id: &str, f: impl FnOnce(&mut Card) -> R) -> Option<R> {
        let mut result = None;
        session::try_update(self.pane, |pane| {
            if let Pane::Ready { cards, .. } = pane
                && let Some(card) = cards.iter_mut().find(|card| card.saved.provider == id)
            {
                result = Some(f(card));
            }
        });
        result
    }

    fn refresh_vault(self: &Rc<Self>) {
        let pane = self.pane;
        self.run(async move {
            let fresh = vault().await;
            let _ = session::try_update(pane, |pane| {
                if let Pane::Ready {
                    credentials,
                    vault_error,
                    ..
                } = pane
                {
                    match fresh {
                        Ok(fresh) => (*credentials, *vault_error) = (Some(fresh), None),
                        Err(error) => {
                            *vault_error = Some(format!("Couldn't load Vault credentials. {error}"))
                        }
                    }
                }
            });
        });
    }

    fn reload(self: &Rc<Self>, id: String) {
        let this = self.clone();
        self.run(async move {
            let (list, credentials) = futures_util::join!(providers(), vault());
            let found = list.and_then(|list| {
                list.into_iter()
                    .find(|saved| saved.provider == id)
                    .ok_or_else(|| "This provider is no longer listed.".to_owned())
            });
            this.card(&id, |card| card.reloaded(found));
            if let Ok(fresh) = credentials {
                let _ = session::try_update(this.pane, |pane| {
                    if let Pane::Ready { credentials, .. } = pane {
                        *credentials = Some(fresh);
                    }
                });
            }
        });
    }
}

fn open_pane() -> Result<Rc<Open>, String> {
    let scope = OPEN.get(&())?;
    Ok(Rc::clone(&**scope))
}

fn parse_credential(value: &str) -> Result<Credential, String> {
    let (entry, variable) = value
        .split_once('\u{1f}')
        .ok_or_else(|| "Choose a Vault variable.".to_owned())?;
    Ok(Credential {
        entry: entry.into(),
        variable: variable.into(),
    })
}

/// Settings › Providers.
#[module]
pub struct ProvidersPane;

#[module]
impl ProvidersPane {
    /// Opens the pane and reads the providers and the Vault's credentials;
    /// the page's lease.
    pub fn open(_cx: &mut ModuleCx) -> Result<Lease, String> {
        session::current()?;
        let mut made = None;
        let lease = OPEN.open((), || {
            let open = Rc::new(Open {
                pane: signal(Pane::Loading),
                owner: Owner::current(),
            });
            made = Some(open.clone());
            Ok(open)
        })?;
        match made {
            Some(open) => open.load(),
            // Shared with a page that showed it before: keep the drafts,
            // read the Vault again for credentials added meanwhile.
            None => open_pane()?.refresh_vault(),
        }
        Ok(lease)
    }

    /// Ends the page's `lease`; the last stops the pane's reads.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        OPEN.release(lease);
    }

    /// The pane, live.
    pub fn state(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<ProvidersState>, String> {
        let lent = OPEN.leased(lease)?;
        let pane = lent.pane;
        Ok(lent.page().run(move || computed(move || pane.with(state))))
    }

    /// Reads the providers again, after a failed read.
    pub fn retry(_cx: &mut ModuleCx) -> Result<(), String> {
        open_pane()?.load();
        Ok(())
    }

    /// Shows provider `id`'s card.
    pub fn select(id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let open = open_pane()?;
        session::try_update(open.pane, |pane| {
            if let Pane::Ready {
                cards, selected, ..
            } = pane
                && let Some(at) = cards.iter().position(|card| card.saved.provider == id)
            {
                *selected = at;
            }
        });
        Ok(())
    }

    /// Changes provider `id`'s draft: `what` is `"mode"` (`"direct"` or
    /// `"proxy"`), `"url"`, `"credential"` (a choice's value), `"add"` or
    /// `"remove"` (a model ID).
    pub fn edit(id: String, what: String, value: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let edit = match what.as_str() {
            "mode" => Edit::Mode(if value == "proxy" {
                Mode::Proxy
            } else {
                Mode::Direct
            }),
            "url" => Edit::Url(value),
            "credential" => Edit::Credential(parse_credential(&value)?),
            "add" => Edit::Add(value),
            "remove" => Edit::Remove(value),
            other => return Err(format!("Unknown provider change `{other}`.")),
        };
        open_pane()?.card(&id, |card| card.edit(edit));
        Ok(())
    }

    /// Tests provider `id`'s drafted gateway.
    pub fn test(id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let open = open_pane()?;
        let Some(Some(test)) = open.card(&id, Card::begin_test) else {
            return Ok(());
        };
        let client = session::current()?.client.clone();
        let this = open.clone();
        open.run(async move {
            let result = client
                .test_provider_access(id.clone(), test)
                .await
                .map_err(|e| session::redact_keys(e.to_string()));
            this.card(&id, |card| card.tested(result));
        });
        Ok(())
    }

    /// Saves provider `id`'s draft at the revision it was drafted from.
    pub fn save(id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let open = open_pane()?;
        let Some(Some(save)) = open.card(&id, Card::begin_save) else {
            return Ok(());
        };
        let client = session::current()?.client.clone();
        let this = open.clone();
        open.run(async move {
            let result = match client.save_provider_access(id.clone(), save).await {
                Ok(saved) => SaveResult::Saved(Box::new(saved)),
                Err(error) if error.code() == Some("revision_conflict") => SaveResult::Conflict,
                Err(error) if error.outcome_unknown() => {
                    SaveResult::Unknown(session::redact_keys(error.to_string()))
                }
                Err(error) => SaveResult::Failed(session::redact_keys(error.to_string())),
            };
            if this.card(&id, |card| card.saved(result)) == Some(true) {
                this.reload(id);
            }
        });
        Ok(())
    }

    /// Back to what is saved; after an unknown outcome, reloads it.
    pub fn revert(id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let open = open_pane()?;
        if open.card(&id, Card::revert) == Some(true) {
            open.reload(id);
        }
        Ok(())
    }

    /// Reads provider `id` again, after a reload failed.
    pub fn reload(id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let open = open_pane()?;
        if open.card(&id, Card::begin_reload) == Some(true) {
            open.reload(id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> ProviderAccess {
        ProviderAccess {
            provider: "codex".into(),
            label: "Codex".into(),
            proxy_supported: true,
            mode: Mode::Direct,
            proxy: Some(Proxy {
                base_url: "http://127.0.0.1:8317".into(),
                credential: Credential {
                    entry: "gateway".into(),
                    variable: "API_KEY".into(),
                },
                added_models: vec!["claude-sonnet".into()],
                removed_models: vec!["gpt-4".into()],
            }),
            revision: 1,
            available: true,
            unavailable_reason: None,
            listed_models: ["gpt-5", "gpt-4", "claude-sonnet", "grok-4"]
                .map(String::from)
                .into(),
            shown_models: ["gpt-5", "claude-sonnet"].map(String::from).into(),
            url_hint: String::new(),
            family_hint: "OpenAI models.".into(),
        }
    }

    #[test]
    fn models_hide_and_come_back_from_the_providers_family() {
        let saved = provider();
        let mut edits = Overrides::new(&saved);
        assert_eq!(
            edits.shown(&saved).collect::<Vec<_>>(),
            ["gpt-5", "claude-sonnet"]
        );
        edits.add("gpt-4", &saved);
        assert_eq!(
            edits.shown(&saved).collect::<Vec<_>>(),
            ["gpt-5", "gpt-4", "claude-sonnet"]
        );
        assert!(edits.dirty(&saved));
        edits.remove("claude-sonnet", &saved);
        edits.add("my model", &saved);
        assert_eq!(
            edits.hidden(&saved).collect::<Vec<_>>(),
            ["claude-sonnet", "grok-4"]
        );
        edits.add("grok-4", &saved);
        assert_eq!(edits.newly_added(&saved), Some("grok-4"));
    }

    #[test]
    fn a_proxy_draft_tests_and_saves_at_its_revision() {
        let mut card = Card::new(provider());
        assert!(!card.can_save(), "nothing changed");
        card.edit(Edit::Mode(Mode::Proxy));
        card.edit(Edit::Add("grok-4".into()));
        let test = card.begin_test().unwrap();
        assert_eq!(
            (test.base_url.as_str(), test.model.as_deref()),
            ("http://127.0.0.1:8317", Some("grok-4"))
        );
        assert!(card.begin_test().is_none(), "one test at a time");
        card.tested(Ok(Tested {
            outcome: Outcome::Rejected,
            message: "401".into(),
        }));
        let shown = detail(&card, Some(&[]));
        assert_eq!(
            shown.test.as_ref().and_then(|t| t.title.as_deref()),
            Some("Credentials rejected")
        );
        assert_eq!(
            shown.credential_missing.as_deref(),
            Some("The saved credential gateway · API_KEY is missing from the Vault.")
        );
        // Changing the gateway forgets the test.
        card.edit(Edit::Url("http://10.0.0.2:8317/".into()));
        assert_eq!(card.phase, Phase::Idle);
        let save = card.begin_save().unwrap();
        assert_eq!((save.expected_revision, save.mode), (1, Mode::Proxy));
        assert_eq!(
            save.proxy.unwrap().added_models,
            ["claude-sonnet", "grok-4"]
        );
        assert_eq!(row(&card).route, "Direct CLI login");
        assert!(row(&card).dirty);
    }

    #[test]
    fn a_saved_draft_lands_and_an_unknown_save_reloads_on_revert() {
        let mut card = Card::new(provider());
        card.edit(Edit::Mode(Mode::Proxy));
        card.begin_save().unwrap();
        let mut now = provider();
        now.mode = Mode::Proxy;
        now.revision = 2;
        assert!(!card.saved(SaveResult::Saved(Box::new(now))));
        assert_eq!((card.phase.clone(), card.saved.revision), (Phase::Saved, 2));
        assert_eq!(row(&card).route, "Proxy · 127.0.0.1:8317");

        let mut card = Card::new(provider());
        card.edit(Edit::Mode(Mode::Proxy));
        card.begin_save();
        card.saved(SaveResult::Unknown("The server did not answer.".into()));
        assert_eq!(
            detail(&card, None).status.unwrap().text,
            "Couldn't confirm the save. The server did not answer."
        );
        assert!(card.revert(), "an unknown outcome reloads");
        assert_eq!(card.phase, Phase::Reloading);
        card.reloaded(Err("Offline.".into()));
        assert!(detail(&card, None).can_reload);
        card.edit(Edit::Mode(Mode::Direct));
        assert_eq!(card.draft.mode, Mode::Proxy, "locked until reloaded");
    }

    #[test]
    fn a_conflicting_save_reloads_and_a_refused_one_keeps_the_draft() {
        let mut card = Card::new(provider());
        card.edit(Edit::Mode(Mode::Proxy));
        card.begin_save();
        assert!(card.saved(SaveResult::Conflict));
        card.reloaded(Ok(provider()));
        assert_eq!(card.phase, Phase::Reloaded);
        assert_eq!(card.draft.mode, Mode::Direct);

        let mut card = Card::new(provider());
        card.edit(Edit::Mode(Mode::Proxy));
        card.begin_save();
        assert!(!card.saved(SaveResult::Failed("Invalid URL.".into())));
        assert_eq!(card.phase, Phase::SaveFailed("Invalid URL.".into()));
        assert_eq!(card.draft.mode, Mode::Proxy);
        // A stale answer after the card moved on changes nothing.
        assert!(!card.saved(SaveResult::Conflict));
    }
}
