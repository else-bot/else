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
use else_wire::settings::{ProfileChoice, ProviderInfo};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::CreateBotRequest;
use crate::forms;
use crate::ids::parse_id;
use crate::screens::profile::{self, PickList, ProfileLists};
use crate::session;
use crate::tsx::wire_name;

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
        (Some(Ok(providers)), Some(choice)) => {
            (crate::screens::model::summary(providers, choice), true)
        }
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
    Loaded(Box<Offered>),
}

/// The providers the server offers, and its defaults.
#[derive(Debug, Clone, PartialEq)]
struct Offered {
    offered: Vec<ProviderInfo>,
    /// The server's defaults, as it reports them.
    defaults: Option<ProfileChoice>,
    /// The defaults as the catalog applies them now: what the Model row
    /// shows before the owner picks one.
    shown: Option<ProfileChoice>,
}

impl Providers {
    fn loaded(offered: Vec<ProviderInfo>, defaults: Option<ProfileChoice>) -> Self {
        let shown = defaults.as_ref().and_then(|wanted| {
            offered
                .iter()
                .find(|p| p.state.id == wanted.provider_id)
                .and_then(|p| p.choice(Some(wanted)))
        });
        Self::Loaded(Box::new(Offered {
            offered,
            defaults,
            shown,
        }))
    }

    /// The profile the form shows: the owner's pick, else the defaults.
    fn choice(&self, pick: Option<&ProfileChoice>) -> Option<ProfileChoice> {
        match self {
            Self::Loaded(loaded) => pick.or(loaded.shown.as_ref()).cloned(),
            _ => pick.cloned(),
        }
    }

    /// The owner picked a profile other than the one shown at first.
    fn changed(&self, pick: Option<&ProfileChoice>) -> bool {
        match self {
            Self::Loaded(loaded) => pick.is_some_and(|p| Some(p) != loaded.shown.as_ref()),
            _ => pick.is_some(),
        }
    }

    /// The profile a new bot is created with: only a pick that differs from
    /// the server's defaults, so a bot without one keeps following them,
    /// however the catalog applies them meanwhile, and a resend of a create
    /// whose answer was lost stays the same request.
    fn created_with(&self, pick: Option<ProfileChoice>) -> Option<ProfileChoice> {
        let defaults = match self {
            Self::Loaded(loaded) => loaded.defaults.as_ref(),
            _ => None,
        };
        pick.filter(|p| Some(p) != defaults)
    }
}

/// What the form saves, and its request.
#[derive(Clone, Copy)]
enum Kind {
    New {
        start: Avatar,
        request: Signal<Request<CreateBotRequest>>,
        providers: Signal<Providers>,
        /// The profile the owner picked; none while the bot follows the
        /// server's defaults.
        pick: Signal<Option<ProfileChoice>>,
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
                providers,
                pick,
                ..
            } => {
                !self.trimmed().is_empty()
                    || self.avatar() != start
                    || pick.with(|pick| providers.with(|p| p.changed(pick.as_ref())))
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
        match self.kind {
            Kind::New { request, .. } => session::problem(
                &request.get(),
                "The bot may have been created. Creating it again unchanged cannot make two.",
            ),
            Kind::Edit { request, .. } => session::problem(
                &request.get(),
                "It may have been saved. Saving again is safe.",
            ),
        }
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

fn parse<T: serde::de::DeserializeOwned>(name: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::String(name.to_owned()))
        .map_err(|_| format!("{name} is not an avatar choice."))
}

fn new_parts(form: u32) -> Result<(Signal<Providers>, Signal<Option<ProfileChoice>>), String> {
    match forms::get::<BotForm>(form)?.kind {
        Kind::New {
            providers, pick, ..
        } => Ok((providers, pick)),
        Kind::Edit { .. } => Err("Edit Bot has no model.".to_owned()),
    }
}

/// Creating a bot and editing one, for TSX: open a form, read its state,
/// call its actions with its id, and close it when its sheet goes.
#[module]
pub struct BotForms;

#[module]
impl BotForms {
    /// Opens a New Bot form: no name, a random avatar, and the server's
    /// default model once its providers have loaded; its id.
    pub fn open_new(_cx: &mut ModuleCx) -> Result<u32, String> {
        let client = session::current()?.client.clone();
        Ok(forms::open(move || {
            let start = random_avatar();
            let providers = signal(Providers::Loading);
            spawn(async move {
                let loaded = match client.capabilities().await {
                    Ok(caps) => Providers::loaded(caps.offered(), caps.defaults),
                    Err(_) => Providers::Failed,
                };
                providers.try_set(loaded);
            });
            BotForm {
                kind: Kind::New {
                    start,
                    request: signal(Request::Idle),
                    providers,
                    pick: signal(None),
                },
                name: signal(String::new()),
                shape: signal(start.shape),
                color: signal(start.color),
                done: signal(None),
            }
        }))
    }

    /// Opens an Edit Bot form on `bot`'s name and avatar; its id.
    pub fn open_edit(bot: String, _cx: &mut ModuleCx) -> Result<u32, String> {
        let bot = parse_id(&bot, "bot")?;
        session::current()?;
        let found =
            session::bots().with_untracked(|b| b.list.iter().find(|it| it.id == bot).cloned());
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

    /// Closes a form, as its sheet goes. A request it sent goes on.
    pub fn close(form: u32, _cx: &mut ModuleCx) {
        forms::close(form);
    }

    /// The form's state, live.
    pub fn state(form: u32, _cx: &mut ModuleCx) -> Result<Memo<BotFormState>, String> {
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
                    providers, pick, ..
                } => Some(providers.with(|providers| {
                    let picked = pick.with(|pick| providers.choice(pick.as_ref()));
                    let (detail, opens) = match providers {
                        Providers::Loading => model_detail(None, picked.as_ref()),
                        Providers::Failed => model_detail(Some(Err(())), picked.as_ref()),
                        Providers::Loaded(loaded) => {
                            model_detail(Some(Ok(&loaded.offered)), picked.as_ref())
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
    pub fn set_name(form: u32, name: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let f = forms::get::<BotForm>(form)?;
        f.name.set(name);
        if let Kind::New { request, .. } = f.kind
            && matches!(request.get_untracked(), Request::Failed(_))
        {
            request.set(Request::Idle);
        }
        Ok(())
    }

    /// Picks the avatar's shape (an `AvatarChoice`'s id, such as `"star"`).
    pub fn set_shape(form: u32, shape: String, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<BotForm>(form)?.shape.set(parse(&shape)?);
        Ok(())
    }

    /// Picks the avatar's color (an `AvatarChoice`'s id, such as `"blue"`).
    pub fn set_color(form: u32, color: String, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<BotForm>(form)?.color.set(parse(&color)?);
        Ok(())
    }

    /// New Bot's model picker, live.
    pub fn profile_picker(form: u32, _cx: &mut ModuleCx) -> Result<Memo<ProfileLists>, String> {
        let (providers, pick) = new_parts(form)?;
        forms::state::<BotForm, _>(form, move |_| {
            providers.with(|providers| match providers {
                Providers::Loaded(loaded) => {
                    let choice = pick.with(|pick| providers.choice(pick.as_ref()));
                    profile::lists(&loaded.offered, choice.as_ref())
                }
                _ => ProfileLists::default(),
            })
        })
    }

    /// Picks option `id` of the picker's `list`; rejects a pick the lists
    /// do not offer or that the provider cannot run.
    pub fn pick_profile(
        form: u32,
        list: PickList,
        id: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let (providers, pick) = new_parts(form)?;
        let next = providers.with_untracked(|providers| match providers {
            Providers::Loaded(loaded) => {
                let current = pick.with_untracked(|pick| providers.choice(pick.as_ref()));
                profile::pick(&loaded.offered, current.as_ref(), list, &id)
            }
            _ => Err("The providers have not loaded.".to_owned()),
        })?;
        pick.set(Some(next));
        Ok(())
    }

    /// Creates the bot, or saves the edit; the state's `done` says when the
    /// server took it. The request is held by the server, not by the sheet:
    /// closing it does not cancel the request.
    pub fn submit(form: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        let f = forms::get::<BotForm>(form)?;
        if !untracked(|| f.ready()) {
            return Ok(());
        }
        let client = session::current()?.client.clone();
        let name = f.name.with_untracked(|n| n.trim().to_owned());
        let avatar = untracked(|| f.avatar());
        let done = f.done;
        match f.kind {
            Kind::New {
                request,
                providers,
                pick,
                ..
            } => {
                let profile = providers.with_untracked(|p| p.created_with(pick.get_untracked()));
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::settings::{Catalog, FAST_TIER, ModelInfo, ProviderState};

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
    fn a_new_bot_follows_the_defaults_until_the_owner_picks_another() {
        let offered = vec![provider(
            "a",
            true,
            &[("m1", &["medium", "high"], &["default", FAST_TIER])],
        )];
        // The catalog applies a default it does not offer as it can.
        let defaults = choice("a", "m1", "max", "default");
        let shown = choice("a", "m1", "medium", "default");
        let loaded = Providers::loaded(offered, Some(defaults.clone()));
        assert_eq!(loaded.choice(None), Some(shown.clone()));
        assert!(!loaded.changed(None));
        assert_eq!(loaded.created_with(None), None, "follows the defaults");
        // Picking what shows already, or the raw defaults, changes nothing.
        assert!(!loaded.changed(Some(&shown)));
        assert_eq!(loaded.created_with(Some(defaults)), None);
        let high = choice("a", "m1", "high", "default");
        assert_eq!(loaded.choice(Some(&high)), Some(high.clone()));
        assert!(loaded.changed(Some(&high)));
        assert_eq!(loaded.created_with(Some(high.clone())), Some(high));
        // Without the providers, nothing shows and nothing is picked.
        assert_eq!(Providers::Failed.choice(None), None);
        assert_eq!(Providers::Failed.created_with(None), None);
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
}
