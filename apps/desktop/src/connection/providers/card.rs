mod view;

pub(super) use view::monogram;

use super::{models::Overrides, *};
use else_wire::provider_access::{
    Mode, ProviderAccess, Proxy, Save, SetSwitch, Switch, Test, Tested,
};
use gpui_kit::component::IndexPath;
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{SelectEvent, SelectState};

#[derive(Clone)]
struct Choice<T> {
    label: SharedString,
    value: T,
}

impl<T: Clone + PartialEq> SearchableListItem for Choice<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &T {
        &self.value
    }
}

type Picker<T> = SearchableVec<Choice<T>>;

struct Form {
    mode: Mode,
    url: Entity<InputState>,
    credential: Entity<SelectState<Picker<Credential>>>,
    models: Overrides,
    add_model: Entity<SelectState<Picker<String>>>,
    /// A model ID typed by hand, for models the CLI does not list.
    model_id: Entity<InputState>,
    _subscriptions: [Subscription; 4],
}

impl Form {
    fn new(
        saved: &ProviderAccess,
        credentials: &[Credential],
        window: &mut Window,
        cx: &mut Context<Card>,
    ) -> Self {
        let proxy = saved.proxy.as_ref();
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(proxy.map_or("", |proxy| proxy.base_url.as_str()).to_owned())
                .placeholder("http://127.0.0.1:8317")
        });
        let selected = proxy
            .and_then(|proxy| {
                credentials
                    .iter()
                    .position(|choice| choice == &proxy.credential)
            })
            .map(IndexPath::new);
        let choices = SearchableVec::from(
            credentials
                .iter()
                .map(|value| Choice {
                    label: credential_label(value).into(),
                    value: value.clone(),
                })
                .collect::<Vec<_>>(),
        );
        let credential =
            cx.new(|cx| SelectState::new(choices, selected, window, cx).searchable(true));
        let models = Overrides::new(saved);
        let add_model = cx.new(|cx| {
            SelectState::new(model_choices(&models, saved), None, window, cx).searchable(true)
        });
        let model_id = cx.new(|cx| InputState::new(window, cx).placeholder("Model ID"));
        let typed = cx.subscribe_in(&model_id, window, |card, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                card.add_typed_model(window, cx);
            }
        });
        let url_changes = cx.subscribe(&url, |card, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                card.edited(true, cx);
            }
        });
        let credential_changes =
            cx.subscribe(&credential, |card, _, SelectEvent::Confirm(_), cx| {
                card.edited(true, cx);
            });
        let model_changes = cx.subscribe_in(&add_model, window, |card, _, event, window, cx| {
            if let SelectEvent::Confirm(Some(model)) = event {
                card.edit_model(model, true, window, cx);
            }
        });
        Self {
            mode: saved.mode,
            url,
            credential,
            models,
            add_model,
            model_id,
            _subscriptions: [url_changes, credential_changes, model_changes, typed],
        }
    }

    fn test_request(&self, cx: &App) -> Option<Test> {
        let base_url = self.url.read(cx).value().trim().to_owned();
        if self.mode != Mode::Proxy || base_url.is_empty() {
            return None;
        }
        Some(Test {
            base_url,
            credential: self.credential.read(cx).selected_value()?.clone(),
            model: None,
        })
    }

    fn dirty(&self, saved: &ProviderAccess, cx: &App) -> bool {
        if self.mode != saved.mode {
            return true;
        }
        if self.mode == Mode::Direct {
            return false;
        }
        let Some(proxy) = &saved.proxy else {
            return true;
        };
        let selected = self.credential.read(cx).selected_value();
        self.url.read(cx).value().trim() != proxy.base_url
            || selected.is_some_and(|credential| *credential != proxy.credential)
            || self.models.dirty(saved)
    }

    fn save_request(&self, saved: &ProviderAccess, cx: &App) -> Option<Save> {
        let proxy = match self.mode {
            Mode::Direct => saved.proxy.clone(),
            Mode::Proxy => {
                let Test {
                    base_url,
                    credential,
                    ..
                } = self.test_request(cx)?;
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

fn host(base_url: &str) -> &str {
    let rest = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

fn credential_label(value: &Credential) -> String {
    format!("{} · {}", value.entry, value.variable)
}

fn model_choices(models: &Overrides, saved: &ProviderAccess) -> Picker<String> {
    SearchableVec::from(
        models
            .hidden(saved)
            .map(|model| Choice {
                label: model.to_owned().into(),
                value: model.to_owned(),
            })
            .collect::<Vec<_>>(),
    )
}

enum Status {
    Idle,
    Testing { _task: Task<()> },
    Saving { _task: Task<()> },
    Switching { to: Switch, _task: Task<()> },
    SwitchFailed(String),
    Reloading { _task: Task<()> },
    Tested(Tested),
    TestFailed(String),
    SaveFailed(String),
    SaveUnconfirmed(String),
    Saved,
    Reloaded,
    ReloadFailed(String),
}

/// What a provider's row and badge say about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Health {
    Off,
    Available,
    Unavailable,
}

impl Health {
    fn of(saved: &ProviderAccess) -> Self {
        match (saved.switch, saved.available) {
            (Some(Switch::Off), _) => Self::Off,
            (_, true) => Self::Available,
            (_, false) => Self::Unavailable,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Available => "Available",
            Self::Unavailable => "Unavailable",
        }
    }

    pub(super) fn color(self, cx: &App) -> Hsla {
        let theme = cx.theme();
        match self {
            Self::Off => theme.muted_foreground,
            Self::Available => theme.success,
            Self::Unavailable => theme.danger,
        }
    }
}

/// The server saved a change to this provider, which may have changed its
/// models or the server's default.
pub(super) struct Changed;

impl EventEmitter<Changed> for Card {}

pub(super) struct Summary {
    pub provider: String,
    pub label: SharedString,
    pub route: SharedString,
    pub health: Health,
    pub dirty: bool,
}

pub(super) struct Card {
    client: Arc<Client>,
    saved: ProviderAccess,
    credentials: Option<Arc<[Credential]>>,
    form: Option<Form>,
    status: Status,
}

impl Card {
    pub(super) fn new(
        client: Arc<Client>,
        saved: ProviderAccess,
        credentials: Option<Arc<[Credential]>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let form = saved.proxy_supported.then(|| {
            Form::new(
                &saved,
                credentials.as_deref().unwrap_or_default(),
                window,
                cx,
            )
        });
        Self {
            client,
            saved,
            credentials,
            form,
            status: Status::Idle,
        }
    }

    pub(super) fn has_unsaved_work(&self, cx: &App) -> bool {
        self.busy()
            || self
                .form
                .as_ref()
                .is_some_and(|form| form.dirty(&self.saved, cx))
    }

    pub(super) fn summary(&self, cx: &App) -> Summary {
        let route = match (&self.saved.mode, &self.saved.proxy) {
            (Mode::Proxy, Some(proxy)) => format!("Proxy · {}", host(&proxy.base_url)),
            (Mode::Proxy, None) => "CLIProxyAPI".to_owned(),
            (Mode::Direct, _) => "Direct CLI login".to_owned(),
        };
        Summary {
            label: self.saved.label.clone().into(),
            route: route.into(),
            provider: self.saved.provider.clone(),
            health: Health::of(&self.saved),
            dirty: self
                .form
                .as_ref()
                .is_some_and(|form| form.dirty(&self.saved, cx)),
        }
    }

    /// After an unconfirmed save the local snapshot may be stale, so
    /// Revert reloads the server's settings instead of restoring it.
    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        if matches!(self.status, Status::SaveUnconfirmed(_)) {
            self.reload(window, cx);
        } else {
            self.replace(self.saved.clone(), Status::Idle, window, cx);
        }
        cx.notify();
    }

    fn busy(&self) -> bool {
        matches!(
            self.status,
            Status::Saving { .. }
                | Status::Switching { .. }
                | Status::Testing { .. }
                | Status::Reloading { .. }
        )
    }

    fn locked(&self) -> bool {
        self.busy() || matches!(self.status, Status::ReloadFailed(_))
    }

    fn edited(&mut self, connection_changed: bool, cx: &mut Context<Self>) {
        if matches!(
            self.status,
            Status::Saved | Status::SaveFailed(_) | Status::SwitchFailed(_) | Status::Reloaded
        ) || (connection_changed
            && matches!(self.status, Status::Tested(_) | Status::TestFailed(_)))
        {
            self.status = Status::Idle;
        }
        cx.notify();
    }

    /// A Direct save keeps the saved proxy, so leaving Proxy drops the
    /// proxy draft rather than hiding edits that would never be saved.
    fn choose_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() || self.form.as_ref().is_none_or(|form| form.mode == mode) {
            return;
        }
        if mode == Mode::Direct {
            self.form = Some(Form::new(
                &self.saved,
                self.credentials.as_deref().unwrap_or_default(),
                window,
                cx,
            ));
        }
        if let Some(form) = &mut self.form {
            form.mode = mode;
        }
        self.edited(true, cx);
    }

    fn edit_model(&mut self, model: &str, show: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let Some(form) = &mut self.form else { return };
        if show {
            form.models.add(model, &self.saved);
        } else {
            form.models.remove(model, &self.saved);
        }
        form.add_model.update(cx, |select, cx| {
            select.set_items(model_choices(&form.models, &self.saved), window, cx);
        });
        self.edited(false, cx);
    }

    fn add_typed_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let model = form.model_id.read(cx).value().trim().to_owned();
        if model.is_empty() || self.locked() {
            return;
        }
        let input = form.model_id.clone();
        self.edit_model(&model, true, window, cx);
        input.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let Some(form) = &self.form else { return };
        let Some(mut request) = form.test_request(cx) else {
            return;
        };
        request.model = form.models.newly_added(&self.saved).map(str::to_owned);
        let client = self.client.clone();
        let provider = self.saved.provider.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = client.test_provider_access(provider, request).await;
            let _ = this.update(cx, |card, cx| {
                card.status = match result {
                    Ok(tested) => Status::Tested(tested),
                    Err(error) => Status::TestFailed(error.to_string()),
                };
                cx.notify();
            });
        });
        self.status = Status::Testing { _task: task };
        cx.notify();
    }

    fn can_save(&self, form: &Form, cx: &App) -> bool {
        !self.locked()
            && form.dirty(&self.saved, cx)
            && (form.mode == Mode::Direct || form.test_request(cx).is_some())
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        if !self.can_save(form, cx) {
            return;
        }
        let Some(request) = form.save_request(&self.saved, cx) else {
            return;
        };
        let client = self.client.clone();
        let provider = self.saved.provider.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = client.save_provider_access(provider, request).await;
            let _ = this.update_in(cx, |card, window, cx| {
                match result {
                    Ok(saved) => {
                        card.replace(saved, Status::Saved, window, cx);
                        cx.emit(Changed);
                    }
                    Err(error) if error.code() == Some("revision_conflict") => {
                        card.reload(window, cx)
                    }
                    Err(error) if error.outcome_unknown() => {
                        card.status = Status::SaveUnconfirmed(error.to_string())
                    }
                    Err(error) => card.status = Status::SaveFailed(error.to_string()),
                }
                cx.notify();
            });
        });
        self.status = Status::Saving { _task: task };
        cx.notify();
    }

    /// Turns the provider on or off at once, keeping an unsaved draft. A
    /// repeat after an unconfirmed switch is safe: the server answers it
    /// with the switch that landed.
    fn set_switch(&mut self, to: Switch, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let client = self.client.clone();
        let provider = self.saved.provider.clone();
        let request = SetSwitch {
            expected_revision: self.saved.revision,
            switch: to,
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = client.switch_provider(provider, request).await;
            let _ = this.update_in(cx, |card, window, cx| {
                match result {
                    Ok(saved) => {
                        let draft = card
                            .form
                            .as_ref()
                            .is_some_and(|form| form.dirty(&card.saved, cx));
                        if draft {
                            card.saved = saved;
                            card.status = Status::Idle;
                        } else {
                            card.replace(saved, Status::Idle, window, cx);
                        }
                        cx.emit(Changed);
                    }
                    Err(error) if error.code() == Some("revision_conflict") => {
                        card.reload(window, cx)
                    }
                    Err(error) => card.status = Status::SwitchFailed(error.to_string()),
                }
                cx.notify();
            });
        });
        self.status = Status::Switching { to, _task: task };
        cx.notify();
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let provider = self.saved.provider.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let (providers, vault) =
                tokio::join!(client.clone().provider_access(), vault_credentials(client));
            let result = providers
                .map_err(|error| error.to_string())
                .and_then(|providers| {
                    providers
                        .into_iter()
                        .find(|saved| saved.provider == provider)
                        .ok_or_else(|| "This provider is no longer listed.".to_owned())
                });
            let _ = this.update_in(cx, |card, window, cx| {
                match result {
                    Ok(saved) => {
                        if let Ok(credentials) = vault {
                            card.credentials = Some(credentials);
                        }
                        card.replace(saved, Status::Reloaded, window, cx);
                    }
                    Err(error) => card.status = Status::ReloadFailed(error),
                }
                cx.notify();
            });
        });
        self.status = Status::Reloading { _task: task };
        cx.notify();
    }

    fn replace(
        &mut self,
        saved: ProviderAccess,
        status: Status,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        *self = Self::new(
            self.client.clone(),
            saved,
            self.credentials.clone(),
            window,
            cx,
        );
        self.status = status;
    }
}
