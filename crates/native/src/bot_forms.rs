//! New Bot and Edit Bot for TSX: a bot's name, its avatar's shape and
//! color, and for a new bot its provider and model, which start at the
//! server's defaults. The forms live in Rust ([`crate::forms`]); TSX shows
//! their state and calls their actions.
//!
//! Creating a bot goes under a request ID: when its outcome is unknown,
//! creating the same bot again resends it under that ID, which the server
//! takes once. Saving the same name and avatar again leaves a bot as it
//! is, so an edit's resend is safe.

use else_client::request::Request;
use else_wire::bots::{Avatar, AvatarColor, AvatarShape};
use else_wire::settings::{FAST_TIER, ProfileChoice, ProviderInfo, effort_label, model_label};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::CreateBotRequest;
use crate::forms;
use crate::session;

/// The request that creates the bot the owner asked for: the one whose
/// outcome is unknown when it asks for the same bot again, which the server
/// takes once under its request ID, else a new one.
pub fn create_request(
    unconfirmed: Option<&CreateBotRequest>,
    name: String,
    avatar: Avatar,
    profile: Option<ProfileChoice>,
) -> CreateBotRequest {
    match unconfirmed {
        Some(request)
            if request.name == name
                && request.avatar == Some(avatar)
                && request.profile == profile =>
        {
            request.clone()
        }
        _ => CreateBotRequest {
            request_id: Uuid::new_v4(),
            name,
            profile,
            category_id: None,
            avatar: Some(avatar),
        },
    }
}

/// A profile in a few words, such as "Claude Opus 5.5, High".
pub fn profile_summary(providers: &[ProviderInfo], choice: &ProfileChoice) -> String {
    let model = providers
        .iter()
        .find(|p| p.state.id == choice.provider_id)
        .and_then(|p| p.catalog.model(&choice.model))
        .map_or_else(|| model_label(&choice.model), |m| m.label.clone());
    let fast = if choice.service_tier == FAST_TIER {
        ", Fast"
    } else {
        ""
    };
    format!("{model}, {}{fast}", effort_label(&choice.reasoning_effort))
}

/// A random avatar for a new bot: its shape and its color drawn apart.
pub fn random_avatar() -> Avatar {
    Avatar {
        shape: AvatarShape::ALL[usize::from(Uuid::new_v4().as_bytes()[0]) % 12],
        color: AvatarColor::ALL[usize::from(Uuid::new_v4().as_bytes()[0]) % 12],
    }
}

/// What the Model row says and whether it opens the picker, from the
/// server's providers (none while they load, `Err` when they failed) and
/// the profile picked.
pub fn model_detail(
    providers: Option<Result<&[ProviderInfo], ()>>,
    picked: Option<&ProfileChoice>,
) -> (String, bool) {
    match (providers, picked) {
        (None, _) => ("Loading…".to_owned(), false),
        (Some(Err(())), _) => ("The server's default".to_owned(), false),
        (Some(Ok(providers)), Some(choice)) => (profile_summary(providers, choice), true),
        (Some(Ok([])), None) => ("No provider lists models".to_owned(), false),
        (Some(Ok(_)), None) => ("Choose".to_owned(), true),
    }
}

/// What closing the sheet would cost its form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    /// Nothing to lose: it closes at once.
    Clean,
    /// Changes a close would discard: it asks first.
    Unsaved,
    /// A save is out: it stays until the answer.
    Saving,
}

impl Closing {
    fn name(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Unsaved => "unsaved",
            Self::Saving => "saving",
        }
    }
}

/// The server's providers, as New Bot loads them.
#[derive(Debug, Clone, PartialEq)]
enum Providers {
    Loading,
    /// Without them, the bot is created with the defaults; the chat's Model
    /// screen changes them later.
    Failed,
    Loaded {
        offered: Vec<ProviderInfo>,
        defaults: Option<ProfileChoice>,
    },
}

/// What the form saves, and its request.
#[derive(Clone, Copy)]
enum Kind {
    New {
        start: Avatar,
        request: Signal<Request<CreateBotRequest>>,
        providers: Signal<Providers>,
        /// The profile picked, starting at the defaults as the catalog
        /// applies them now.
        model: Signal<Option<ProfileChoice>>,
        /// The model shown before the owner picks one.
        first_model: Signal<Option<ProfileChoice>>,
    },
    Edit {
        bot: Uuid,
        saved: (Signal<String>, Avatar),
        request: Signal<Request<(String, Avatar)>>,
    },
}

#[derive(Clone)]
struct BotForm {
    kind: Kind,
    name: Signal<String>,
    shape: Signal<AvatarShape>,
    color: Signal<AvatarColor>,
    /// The bot it made or saved, once the server took it: the sheet closes.
    done: Signal<Option<FormDone>>,
}

impl BotForm {
    fn avatar(&self) -> Avatar {
        Avatar {
            shape: self.shape.get(),
            color: self.color.get(),
        }
    }

    fn busy(&self) -> bool {
        match self.kind {
            Kind::New { request, .. } => request.with(Request::busy),
            Kind::Edit { request, .. } => request.with(Request::busy),
        }
    }

    fn trimmed(&self) -> String {
        self.name.with(|n| n.trim().to_owned())
    }

    /// The name and avatar differ from what the bot has (edit).
    fn changed(&self) -> bool {
        match self.kind {
            Kind::New { .. } => true,
            Kind::Edit { saved, .. } => (self.trimmed(), self.avatar()) != (saved.0.get(), saved.1),
        }
    }

    fn ready(&self) -> bool {
        !self.trimmed().is_empty() && self.changed() && !self.busy()
    }

    fn closing(&self) -> Closing {
        if self.busy() {
            return Closing::Saving;
        }
        let unsaved = match self.kind {
            Kind::New {
                start,
                model,
                first_model,
                ..
            } => {
                !self.trimmed().is_empty()
                    || self.avatar() != start
                    || model.get() != first_model.get()
            }
            // Any change counts, an emptied name too, though it cannot be
            // saved.
            Kind::Edit { .. } => self.changed(),
        };
        if unsaved {
            Closing::Unsaved
        } else {
            Closing::Clean
        }
    }

    fn problem(&self) -> Option<String> {
        let message = match self.kind {
            Kind::New { request, .. } => match request.get() {
                Request::Failed(message) => message,
                Request::Unconfirmed { error, .. } => format!(
                    "{error} The bot may have been created. Creating it again unchanged cannot make two."
                ),
                _ => return None,
            },
            Kind::Edit { request, .. } => match request.get() {
                Request::Failed(message) => message,
                Request::Unconfirmed { error, .. } => {
                    format!("{error} It may have been saved. Saving again is safe.")
                }
                _ => return None,
            },
        };
        Some(redact(message))
    }
}

/// `message` without the owner key.
fn redact(message: String) -> String {
    match session::server_checked() {
        Ok(server) => server.redact(message),
        Err(_) => message,
    }
}

/// A choice of the avatar's shape or color.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct AvatarChoice {
    /// What `setShape` or `setColor` takes, as the server names it.
    pub id: String,
    /// What screen readers say ("Star", "Blue").
    pub label: String,
    /// It is the one picked.
    pub picked: bool,
    /// A color's swatch (`#rrggbb`).
    pub rgb: String,
    /// The swatch needs an edge to show on a light card (white).
    pub edge: bool,
}

/// New Bot's Model row.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ModelRow {
    /// What it shows: the profile in a few words, "Loading…", "Choose".
    pub detail: String,
    /// It opens the picker (`profilePicker`).
    pub opens: bool,
}

/// The bot the server took, for the sheet to close and show it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct FormDone {
    /// Its id.
    pub bot: String,
    /// Its name.
    pub title: String,
}

/// A New Bot or Edit Bot sheet.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BotFormState {
    /// What the name field holds.
    pub name: String,
    /// The avatar's shape, as the server names it.
    pub shape: String,
    /// The avatar's color, as the server names it.
    pub color: String,
    /// The header's button: "Create", "Creating…", "Save" or "Saving…".
    pub action: String,
    /// The header's button can be pressed.
    pub ready: bool,
    /// What closing the sheet costs: `"clean"` closes at once, `"unsaved"`
    /// asks first, `"saving"` stays until the answer.
    pub closing: String,
    /// Why the last request did not go through.
    pub problem: Option<String>,
    /// The shapes, drawn in the avatar's color.
    pub shapes: Vec<AvatarChoice>,
    /// The colors.
    pub colors: Vec<AvatarChoice>,
    /// New Bot's Model row; none for Edit Bot.
    pub model: Option<ModelRow>,
    /// The server took the form: close the sheet (and show a new bot).
    pub done: Option<FormDone>,
}

/// A choice of the model picker.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ProfileOption {
    /// What `pickProfile` takes with its list.
    pub id: String,
    /// What it says.
    pub label: String,
    /// Why it cannot be picked (a provider not set up on the server).
    pub detail: Option<String>,
    /// It is the one picked.
    pub picked: bool,
    /// It can be picked.
    pub enabled: bool,
}

/// New Bot's model picker: the provider, its model, the reasoning effort
/// and the speed, as grouped lists. A list left empty is not shown.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ProfilePicker {
    /// The providers.
    pub providers: Vec<ProfileOption>,
    /// The picked provider's models.
    pub models: Vec<ProfileOption>,
    /// The picked model's reasoning efforts.
    pub efforts: Vec<ProfileOption>,
    /// Standard and Fast, when the model offers Fast.
    pub speeds: Vec<ProfileOption>,
}

fn wire_name<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn parse<T: serde::de::DeserializeOwned>(name: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::String(name.to_owned()))
        .map_err(|_| format!("{name} is not an avatar choice."))
}

/// Opens a New Bot form: no name, a random avatar, and the server's
/// default model once its providers have loaded.
pub fn open_new() -> Result<u32, String> {
    let client = session::server_checked()?.client.clone();
    Ok(forms::open(move || {
        let start = random_avatar();
        let providers = signal(Providers::Loading);
        let model = signal(None::<ProfileChoice>);
        let first_model = signal(None::<ProfileChoice>);
        spawn(async move {
            let loaded = match client.capabilities().await {
                Ok(caps) => Providers::Loaded {
                    offered: caps.offered(),
                    defaults: caps.defaults,
                },
                Err(_) => Providers::Failed,
            };
            // Shown as the catalog applies the defaults now. When that
            // differs from the raw defaults, the shown one is sent.
            if let Providers::Loaded { offered, defaults } = &loaded {
                let shown = defaults.as_ref().and_then(|wanted| {
                    offered
                        .iter()
                        .find(|p| p.state.id == wanted.provider_id)
                        .and_then(|p| p.choice(Some(wanted)))
                });
                first_model.try_set(shown.clone());
                model.try_set(shown);
            }
            providers.try_set(loaded);
        });
        BotForm {
            kind: Kind::New {
                start,
                request: signal(Request::Idle),
                providers,
                model,
                first_model,
            },
            name: signal(String::new()),
            shape: signal(start.shape),
            color: signal(start.color),
            done: signal(None),
        }
    }))
}

/// Opens an Edit Bot form on `bot`'s name and avatar.
pub fn open_edit(bot: Uuid) -> Result<u32, String> {
    session::server_checked()?;
    let found = session::bots().with_untracked(|b| b.list.iter().find(|it| it.id == bot).cloned());
    let found = found.ok_or_else(|| "This bot was deleted.".to_owned())?;
    Ok(forms::open(move || BotForm {
        kind: Kind::Edit {
            bot,
            saved: (signal(found.name.clone()), found.avatar),
            request: signal(Request::Idle),
        },
        name: signal(found.name.clone()),
        shape: signal(found.avatar.shape),
        color: signal(found.avatar.color),
        done: signal(None),
    }))
}

/// The form's state, live.
pub fn state(form: u32) -> Result<Memo<BotFormState>, String> {
    forms::state::<BotForm, _>(form, |f| {
        let avatar = f.avatar();
        let busy = f.busy();
        let action = match (f.kind, busy) {
            (Kind::New { .. }, false) => "Create",
            (Kind::New { .. }, true) => "Creating…",
            (Kind::Edit { .. }, false) => "Save",
            (Kind::Edit { .. }, true) => "Saving…",
        };
        let model = match f.kind {
            Kind::New {
                providers, model, ..
            } => Some(providers.with(|providers| {
                let picked = model.get();
                let (detail, opens) = match providers {
                    Providers::Loading => model_detail(None, picked.as_ref()),
                    Providers::Failed => model_detail(Some(Err(())), picked.as_ref()),
                    Providers::Loaded { offered, .. } => {
                        model_detail(Some(Ok(offered)), picked.as_ref())
                    }
                };
                ModelRow { detail, opens }
            })),
            Kind::Edit { .. } => None,
        };
        BotFormState {
            name: f.name.get(),
            shape: wire_name(&avatar.shape),
            color: wire_name(&avatar.color),
            action: action.to_owned(),
            ready: f.ready(),
            closing: f.closing().name().to_owned(),
            problem: f.problem(),
            shapes: AvatarShape::ALL
                .iter()
                .map(|shape| AvatarChoice {
                    id: wire_name(shape),
                    label: shape.label().to_owned(),
                    picked: *shape == avatar.shape,
                    rgb: String::new(),
                    edge: false,
                })
                .collect(),
            colors: AvatarColor::ALL
                .iter()
                .map(|color| AvatarChoice {
                    id: wire_name(color),
                    label: color.label().to_owned(),
                    picked: *color == avatar.color,
                    rgb: format!("#{:06x}", color.rgb()),
                    edge: *color == AvatarColor::White,
                })
                .collect(),
            model,
            done: f.done.get(),
        }
    })
}

/// The owner typed in the name field. A failed create is forgotten.
pub fn set_name(form: u32, name: String) -> Result<(), String> {
    let f = forms::get::<BotForm>(form)?;
    f.name.set(name);
    if let Kind::New { request, .. } = f.kind
        && matches!(request.get_untracked(), Request::Failed(_))
    {
        request.set(Request::Idle);
    }
    Ok(())
}

/// Picks the avatar's shape (`"star"`).
pub fn set_shape(form: u32, shape: &str) -> Result<(), String> {
    forms::get::<BotForm>(form)?.shape.set(parse(shape)?);
    Ok(())
}

/// Picks the avatar's color (`"blue"`).
pub fn set_color(form: u32, color: &str) -> Result<(), String> {
    forms::get::<BotForm>(form)?.color.set(parse(color)?);
    Ok(())
}

fn new_parts(form: u32) -> Result<(Signal<Providers>, Signal<Option<ProfileChoice>>), String> {
    match forms::get::<BotForm>(form)?.kind {
        Kind::New {
            providers, model, ..
        } => Ok((providers, model)),
        Kind::Edit { .. } => Err("Edit Bot has no model.".to_owned()),
    }
}

/// New Bot's model picker, live.
pub fn profile_picker(form: u32) -> Result<Memo<ProfilePicker>, String> {
    let (providers, model) = new_parts(form)?;
    forms::state::<BotForm, _>(form, move |_| {
        let picked = model.get();
        providers.with(|providers| match providers {
            Providers::Loaded { offered, .. } => picker(offered, picked.as_ref()),
            _ => ProfilePicker::default(),
        })
    })
}

/// The picker's lists for `choice` among `providers`.
pub fn picker(providers: &[ProviderInfo], choice: Option<&ProfileChoice>) -> ProfilePicker {
    let option = |id: &str, label: String, picked: bool, enabled: bool| ProfileOption {
        id: id.to_owned(),
        label,
        detail: None,
        picked,
        enabled,
    };
    let rows = providers
        .iter()
        .map(|provider| {
            let usable = provider.state.cli_available;
            ProfileOption {
                detail: (!usable)
                    .then(|| provider.state.cli_unavailable_reason.clone())
                    .flatten()
                    .or_else(|| (!usable).then(|| "Not set up on the server.".to_owned())),
                ..option(
                    &provider.state.id,
                    provider.state.label.clone(),
                    choice.is_some_and(|c| c.provider_id == provider.state.id),
                    usable,
                )
            }
        })
        .collect();
    let mut picker = ProfilePicker {
        providers: rows,
        ..ProfilePicker::default()
    };
    let Some(choice) = choice else {
        return picker;
    };
    let Some(provider) = providers.iter().find(|p| p.state.id == choice.provider_id) else {
        return picker;
    };
    let Some(model) = provider.catalog.model(&choice.model) else {
        return picker;
    };
    // A provider the server cannot run stays shown, but its options cannot
    // change until the owner picks a runnable one.
    let usable = provider.state.cli_available;
    picker.models = provider
        .catalog
        .models
        .iter()
        .map(|m| option(&m.id, m.label.clone(), m.id == choice.model, usable))
        .collect();
    picker.efforts = model
        .efforts
        .iter()
        .map(|e| {
            option(
                e,
                effort_label(e).to_owned(),
                *e == choice.reasoning_effort,
                usable,
            )
        })
        .collect();
    if model.tiers.iter().any(|tier| tier == FAST_TIER) {
        picker.speeds = [("Standard", "default"), ("Fast", FAST_TIER)]
            .into_iter()
            .map(|(label, tier)| {
                option(tier, label.to_owned(), choice.service_tier == tier, usable)
            })
            .collect();
    }
    picker
}

/// `choice` after picking `id` from `list` (`"provider"`, `"model"`,
/// `"effort"` or `"speed"`). Each pick keeps the rest of the profile when
/// the provider still offers it.
pub fn pick(
    providers: &[ProviderInfo],
    choice: Option<ProfileChoice>,
    list: &str,
    id: &str,
) -> Result<Option<ProfileChoice>, String> {
    Ok(match list {
        "provider" => {
            let provider = providers
                .iter()
                .find(|p| p.state.id == id)
                .ok_or_else(|| format!("{id} is not a provider."))?;
            provider.choice(choice.as_ref()).or(choice)
        }
        "model" => {
            let Some(mut next) = choice else {
                return Ok(None);
            };
            let provider = providers.iter().find(|p| p.state.id == next.provider_id);
            next.model = id.to_owned();
            provider.and_then(|p| p.choice(Some(&next)))
        }
        "effort" => choice.map(|mut c| {
            c.reasoning_effort = id.to_owned();
            c
        }),
        "speed" => choice.map(|mut c| {
            c.service_tier = id.to_owned();
            c
        }),
        other => return Err(format!("{other} is not a list of the picker.")),
    })
}

/// Picks `id` from the picker's `list`.
pub fn pick_profile(form: u32, list: &str, id: &str) -> Result<(), String> {
    let (providers, model) = new_parts(form)?;
    let next = providers.with_untracked(|providers| match providers {
        Providers::Loaded { offered, .. } => pick(offered, model.get_untracked(), list, id),
        _ => Err("The providers have not loaded.".to_owned()),
    })?;
    model.set(next);
    Ok(())
}

/// Creates the bot, or saves the edit. The request is held by the
/// server, not by the sheet: closing it does not cancel the request.
pub fn submit(form: u32) -> Result<(), String> {
    let f = forms::get::<BotForm>(form)?;
    if !untracked(|| f.ready()) {
        return Ok(());
    }
    let client = session::server_checked()?.client.clone();
    let name = f.name.with_untracked(|n| n.trim().to_owned());
    let avatar = untracked(|| f.avatar());
    let done = f.done;
    match f.kind {
        Kind::New {
            request,
            providers,
            model,
            ..
        } => {
            // Only a change from the defaults is sent: a bot without its
            // own profile keeps following the server's defaults.
            let defaults = providers.with_untracked(|p| match p {
                Providers::Loaded { defaults, .. } => defaults.clone(),
                _ => None,
            });
            let profile = model
                .get_untracked()
                .filter(|m| Some(m) != defaults.as_ref());
            let op = request
                .with_untracked(|r| create_request(r.unconfirmed_op(), name, avatar, profile));
            session::submit(
                request,
                op,
                move |op| client.create_bot(op),
                move |bot| {
                    let created = FormDone {
                        bot: bot.id.to_string(),
                        title: bot.name.clone(),
                    };
                    session::add_bot(bot);
                    if request.try_set(Request::Idle) {
                        done.try_set(Some(created));
                    }
                },
            );
        }
        Kind::Edit {
            bot,
            saved,
            request,
        } => {
            let (before_name, before_avatar) = (saved.0.get_untracked(), saved.1);
            session::submit(
                request,
                (name, avatar),
                move |(new_name, avatar)| {
                    // Only what changed is sent.
                    client.update_bot(
                        bot,
                        (new_name != before_name).then_some(new_name),
                        (avatar != before_avatar).then_some(avatar),
                    )
                },
                move |updated| {
                    let saved = FormDone {
                        bot: updated.id.to_string(),
                        title: updated.name.clone(),
                    };
                    session::update_bot(updated);
                    if request.try_set(Request::Idle) {
                        done.try_set(Some(saved));
                    }
                },
            );
        }
    }
    Ok(())
}

/// Creating a bot and editing one, for TSX: open a form, read its state,
/// call its actions with its id, and close it when its sheet goes.
#[module]
pub struct BotForms;

#[module]
impl BotForms {
    /// Opens a New Bot form; its id.
    pub fn open_new(cx: &mut ModuleCx) -> Result<u32, String> {
        let _ = cx;
        open_new()
    }

    /// Opens an Edit Bot form on `bot`; its id.
    pub fn open_edit(bot: String, cx: &mut ModuleCx) -> Result<u32, String> {
        let _ = cx;
        open_edit(bot_id(&bot)?)
    }

    /// Closes a form, as its sheet goes. A request it sent goes on.
    pub fn close(form: u32, cx: &mut ModuleCx) {
        let _ = cx;
        forms::close(form);
    }

    /// The form's state, live.
    pub fn state(form: u32, cx: &mut ModuleCx) -> Result<Memo<BotFormState>, String> {
        let _ = cx;
        state(form)
    }

    /// The owner typed in the name field.
    pub fn set_name(form: u32, name: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        set_name(form, name)
    }

    /// Picks the avatar's shape (an `AvatarChoice`'s id).
    pub fn set_shape(form: u32, shape: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        set_shape(form, &shape)
    }

    /// Picks the avatar's color (an `AvatarChoice`'s id).
    pub fn set_color(form: u32, color: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        set_color(form, &color)
    }

    /// New Bot's model picker, live.
    pub fn profile_picker(form: u32, cx: &mut ModuleCx) -> Result<Memo<ProfilePicker>, String> {
        let _ = cx;
        profile_picker(form)
    }

    /// Picks option `id` of the picker's `list` (`"provider"`, `"model"`,
    /// `"effort"` or `"speed"`).
    pub fn pick_profile(
        form: u32,
        list: String,
        id: String,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        pick_profile(form, &list, &id)
    }

    /// Creates the bot or saves the edit; the state's `done` says when the
    /// server took it.
    pub fn submit(form: u32, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        submit(form)
    }
}

fn bot_id(id: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id).map_err(|_| format!("{id} is not a bot id."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::settings::{Catalog, ModelInfo, ProviderState};

    fn provider(id: &str, usable: bool, models: &[(&str, &[&str], &[&str])]) -> ProviderInfo {
        ProviderInfo {
            state: ProviderState {
                id: id.to_owned(),
                label: id.to_uppercase(),
                available: true,
                unavailable_reason: None,
                cli_available: usable,
                cli_unavailable_reason: None,
                requires_profile: false,
                profile_configured: None,
            },
            catalog: Catalog {
                models: models
                    .iter()
                    .map(|(id, efforts, tiers)| ModelInfo {
                        id: (*id).to_owned(),
                        label: format!("Model {id}"),
                        efforts: efforts.iter().map(|e| (*e).to_owned()).collect(),
                        tiers: tiers.iter().map(|t| (*t).to_owned()).collect(),
                        featured: false,
                        upgrade: None,
                    })
                    .collect(),
                ..Catalog::default()
            },
        }
    }

    fn choice(provider: &str, model: &str, effort: &str, tier: &str) -> ProfileChoice {
        ProfileChoice {
            provider_id: provider.to_owned(),
            model: model.to_owned(),
            reasoning_effort: effort.to_owned(),
            service_tier: tier.to_owned(),
        }
    }

    fn avatar() -> Avatar {
        Avatar {
            shape: AvatarShape::ALL[0],
            color: AvatarColor::ALL[0],
        }
    }

    #[test]
    fn creating_the_same_bot_again_resends_the_unconfirmed_request() {
        let first = create_request(None, "Ada".into(), avatar(), None);
        let again = create_request(Some(&first), "Ada".into(), avatar(), None);
        assert_eq!(again.request_id, first.request_id);
        let renamed = create_request(Some(&first), "Bea".into(), avatar(), None);
        assert_ne!(renamed.request_id, first.request_id, "another bot");
        let other_model = create_request(
            Some(&first),
            "Ada".into(),
            avatar(),
            Some(choice("a", "m1", "high", "default")),
        );
        assert_ne!(other_model.request_id, first.request_id);
    }

    #[test]
    fn the_model_row_says_where_the_providers_are() {
        let providers = [provider(
            "a",
            true,
            &[("m1", &["high"], &["default", FAST_TIER])],
        )];
        assert_eq!(model_detail(None, None), ("Loading…".into(), false));
        assert_eq!(
            model_detail(Some(Err(())), None),
            ("The server's default".into(), false)
        );
        assert_eq!(
            model_detail(Some(Ok(&[])), None),
            ("No provider lists models".into(), false)
        );
        assert_eq!(
            model_detail(Some(Ok(&providers)), None),
            ("Choose".into(), true)
        );
        assert_eq!(
            model_detail(
                Some(Ok(&providers)),
                Some(&choice("a", "m1", "high", FAST_TIER))
            ),
            ("Model m1, High, Fast".into(), true)
        );
    }

    #[test]
    fn the_picker_lists_the_picked_providers_options() {
        let providers = [
            provider(
                "a",
                true,
                &[("m1", &["low", "high"], &["default", FAST_TIER])],
            ),
            provider("b", false, &[("m2", &["medium"], &["default"])]),
        ];
        let shown = picker(&providers, Some(&choice("a", "m1", "high", "default")));
        let labels = |rows: &[ProfileOption]| {
            rows.iter()
                .map(|r| (r.label.clone(), r.picked, r.enabled))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(&shown.providers),
            [("A".into(), true, true), ("B".into(), false, false)]
        );
        assert_eq!(
            shown.providers[1].detail.as_deref(),
            Some("Not set up on the server.")
        );
        assert_eq!(labels(&shown.models), [("Model m1".into(), true, true)]);
        assert_eq!(
            labels(&shown.efforts),
            [("Low".into(), false, true), ("High".into(), true, true)]
        );
        assert_eq!(
            labels(&shown.speeds),
            [
                ("Standard".into(), true, true),
                ("Fast".into(), false, true)
            ]
        );
        let slow = picker(&providers, Some(&choice("b", "m2", "medium", "default")));
        assert!(slow.speeds.is_empty(), "no Fast, no Speed list");
        assert!(slow.models.iter().all(|m| !m.enabled), "not runnable");
    }

    #[test]
    fn a_pick_keeps_what_the_provider_still_offers() {
        let providers = [
            provider(
                "a",
                true,
                &[("m1", &["low", "high"], &["default", FAST_TIER])],
            ),
            provider("b", true, &[("m2", &["high"], &["default"])]),
        ];
        let start = Some(choice("a", "m1", "high", FAST_TIER));
        let fast = pick(&providers, start.clone(), "speed", "default").unwrap();
        assert_eq!(fast, Some(choice("a", "m1", "high", "default")));
        let low = pick(&providers, start.clone(), "effort", "low").unwrap();
        assert_eq!(low, Some(choice("a", "m1", "low", FAST_TIER)));
        let moved = pick(&providers, start, "provider", "b").unwrap();
        assert_eq!(moved, Some(choice("b", "m2", "high", "default")));
        assert!(pick(&providers, None, "colour", "x").is_err());
    }
}
