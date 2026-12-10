//! New Bot and Edit Bot for TSX: a bot's name, its avatar's shape and
//! color, and for a new bot its provider and model, which start at the
//! server's defaults. The forms live in Rust ([`crate::forms`]); TSX shows
//! their state and calls their actions.
//!
//! Creating a bot goes under a request ID: while its outcome is unknown,
//! the form is locked on what it sent, and Create resends exactly that
//! request under that ID, which the server takes once, until the server
//! takes or refuses it; only then can the owner make another bot. Saving the same name and avatar again leaves a bot as it
//! is, so an edit's resend is safe.

use else_client::request::{Request, Settle};
use else_wire::bots::{Avatar, AvatarColor, AvatarShape};
use else_wire::settings::ProfileChoice;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::categories::CategoryOption;
use super::new_bot::{Providers, model_detail};
use super::profile::{self, PickList, ProfileLists};
use crate::api::CreateBotRequest;
use crate::forms;
use crate::ids::parse_id;
use crate::session;
use crate::tsx::wire_name;

/// What a New Bot sheet reopened on a create whose outcome is unknown says.
const RESUMED: &str = "The last Create Bot may have reached the server.";

/// Why a locked New Bot refuses an edit.
const LOCKED: &str =
    "The bot may have been created. Create sends the same request again before you can change it.";

/// Whether a create's answer settles it, so its record on disk goes and
/// it is no longer resent: it applied, or its form settled to anything but
/// an unknown outcome. A first send the server never handled (a rejected
/// key) settles it too; only an outcome still unknown, such as a resend
/// the server never handled, keeps it to be resent under its request ID,
/// which the server takes once.
fn create_settled<Op, T>(
    settle: Settle,
    request: &Request<Op>,
    result: &Result<T, crate::api::ClientError>,
) -> bool {
    result.is_ok() || (settle != Settle::Stale && !request.unconfirmed())
}

/// A random avatar for a new bot: its shape and its color drawn apart.
pub fn random_avatar() -> Avatar {
    Avatar {
        shape: AvatarShape::ALL[usize::from(Uuid::new_v4().as_bytes()[0]) % 12],
        color: AvatarColor::ALL[usize::from(Uuid::new_v4().as_bytes()[0]) % 12],
    }
}

/// What closing the sheet would cost its form.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum Closing {
    /// Nothing to lose: it closes at once.
    #[default]
    Clean,
    /// Changes a close would discard: it asks first.
    Unsaved,
    /// A save is out: it stays until the answer.
    Saving,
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
        /// The category the bot starts in; none for Unassigned.
        category: Signal<Option<Uuid>>,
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

    /// A create is out or its outcome is unknown: the form holds what it
    /// sent, and refuses edits until the server takes or refuses it.
    fn locked(&self) -> bool {
        match self.kind {
            Kind::New { request, .. } => request.with(|r| r.busy() || r.unconfirmed()),
            Kind::Edit { .. } => false,
        }
    }

    /// Refuses an edit while the form is locked.
    fn editable(&self) -> Result<(), String> {
        if untracked(|| self.locked()) {
            Err(LOCKED.to_owned())
        } else {
            Ok(())
        }
    }

    fn ready(&self) -> bool {
        let resend = match self.kind {
            Kind::New { request, .. } => request.with(Request::unconfirmed),
            Kind::Edit { .. } => false,
        };
        resend || (!self.trimmed().is_empty() && self.changed() && !self.busy())
    }

    /// The create Create sends: the one whose outcome is unknown, exactly,
    /// else a new request for what the form shows.
    fn create_op(&self) -> Option<CreateBotRequest> {
        let Kind::New {
            request,
            providers,
            pick,
            category,
            ..
        } = self.kind
        else {
            return None;
        };
        if let Some(op) = request.with_untracked(|r| r.unconfirmed_op().cloned()) {
            return Some(op);
        }
        Some(CreateBotRequest {
            request_id: Uuid::new_v4(),
            name: self.name.with_untracked(|n| n.trim().to_owned()),
            profile: providers.with_untracked(|p| p.created_with(pick.get_untracked())),
            category_id: known_category(category.get_untracked()),
            avatar: Some(untracked(|| self.avatar())),
        })
    }

    fn closing(&self) -> Closing {
        if self.busy() {
            return Closing::Saving;
        }
        let unsaved = match self.kind {
            // An unconfirmed create stays on disk: New Bot opens on it again.
            Kind::New { request, .. } if request.with(Request::unconfirmed) => false,
            Kind::New {
                start,
                providers,
                pick,
                category,
                ..
            } => {
                !self.trimmed().is_empty()
                    || self.avatar() != start
                    || known_category(category.get()).is_some()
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
                "Create sends the same request again, so it cannot make two bots.",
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
    /// A create is out or unconfirmed: the name, avatar and model show
    /// what it sent and cannot change.
    pub locked: bool,
    /// What closing the sheet costs.
    pub closing: Closing,
    /// Why the last request did not go through.
    pub problem: Option<String>,
    /// The shapes, drawn in the avatar's color.
    pub shapes: Vec<AvatarChoice>,
    /// The colors.
    pub colors: Vec<AvatarChoice>,
    /// New Bot's Model row; none for Edit Bot.
    pub model: Option<ModelRow>,
    /// New Bot's Category field: Unassigned, then each category; empty
    /// for Edit Bot and while the server has no categories.
    pub categories: Vec<CategoryOption>,
    /// The server took the form: close the sheet (and show a new bot).
    pub done: Option<FormDone>,
}

/// `category` if the server still has it; a deleted one is Unassigned.
fn known_category(category: Option<Uuid>) -> Option<Uuid> {
    session::bots().with(|b| else_client::layout::known_category(&b.categories, category))
}

/// New Bot's Category choices: Unassigned, then the server's categories in
/// the owner's order; none when the server has no categories, as the
/// field then does not show.
fn category_choices(picked: Option<Uuid>) -> Vec<CategoryOption> {
    session::bots().with(|b| {
        if b.categories.is_empty() {
            return Vec::new();
        }
        let picked = else_client::layout::known_category(&b.categories, picked);
        std::iter::once((None, "Unassigned".to_owned()))
            .chain(b.categories.iter().map(|c| (Some(c.id), c.name.clone())))
            .map(|(id, label)| CategoryOption {
                id: id.map(|id: Uuid| id.to_string()),
                label,
                picked: picked == id,
            })
            .collect()
    })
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
        // A create whose outcome is unknown, from before a restart or a
        // closed sheet, opens again to be resent under its request ID.
        let resumed = crate::layout::pending_create();
        Ok(forms::open(move || {
            let start = resumed
                .as_ref()
                .and_then(|op| op.avatar)
                .unwrap_or_else(random_avatar);
            let providers = signal(Providers::Loading);
            spawn(async move {
                let loaded = match client.capabilities().await {
                    Ok(caps) => {
                        let mut loaded = Providers::loaded(caps.offered(), caps.defaults);
                        if let Providers::Loaded(offered) = &mut loaded {
                            offered.new = crate::layout::see_models(&offered.offered);
                        }
                        loaded
                    }
                    Err(_) => Providers::Failed,
                };
                providers.try_set(loaded);
            });
            let name = resumed
                .as_ref()
                .map(|op| op.name.clone())
                .unwrap_or_default();
            let pick = resumed.as_ref().and_then(|op| op.profile.clone());
            let category = resumed.as_ref().and_then(|op| op.category_id);
            let request = match resumed {
                Some(op) => Request::Unconfirmed {
                    op,
                    error: RESUMED.to_owned(),
                },
                None => Request::Idle,
            };
            BotForm {
                kind: Kind::New {
                    start,
                    request: signal(request),
                    providers,
                    pick: signal(pick),
                    category: signal(category),
                },
                name: signal(name),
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
            let categories = match f.kind {
                Kind::New { category, .. } => category_choices(category.get()),
                Kind::Edit { .. } => Vec::new(),
            };
            BotFormState {
                name: f.name.get(),
                shape: wire_name(&avatar.shape),
                color: wire_name(&avatar.color),
                action: action.to_owned(),
                ready: f.ready(),
                locked: f.locked(),
                closing: f.closing(),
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
                categories,
                done: f.done.get(),
            }
        })
    }

    /// The owner typed in the name field. A failed create is forgotten;
    /// refused while a create is out or unconfirmed.
    pub fn set_name(form: u32, name: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let f = forms::get::<BotForm>(form)?;
        f.editable()?;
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
        let f = forms::get::<BotForm>(form)?;
        f.editable()?;
        f.shape.set(parse(&shape)?);
        Ok(())
    }

    /// Picks the avatar's color (an `AvatarChoice`'s id, such as `"blue"`).
    pub fn set_color(form: u32, color: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let f = forms::get::<BotForm>(form)?;
        f.editable()?;
        f.color.set(parse(&color)?);
        Ok(())
    }

    /// Picks the category New Bot creates the bot in (a `CategoryOption`'s
    /// id), or Unassigned with none; refused while a create is out or
    /// unconfirmed, or for a category the server does not have.
    pub fn set_category(
        form: u32,
        category: Option<String>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let f = forms::get::<BotForm>(form)?;
        f.editable()?;
        let Kind::New {
            category: field, ..
        } = f.kind
        else {
            return Err("Edit Bot has no category; Move to Category moves the bot.".to_owned());
        };
        let picked = category.map(|id| parse_id(&id, "category")).transpose()?;
        if picked.is_some() && untracked(|| known_category(picked)).is_none() {
            return Err("This category was deleted.".to_owned());
        }
        field.set(picked);
        Ok(())
    }

    /// New Bot's model picker, live.
    pub fn profile_picker(form: u32, _cx: &mut ModuleCx) -> Result<Memo<ProfileLists>, String> {
        let (providers, pick) = new_parts(form)?;
        forms::state::<BotForm, _>(form, move |_| {
            providers.with(|providers| match providers {
                Providers::Loaded(loaded) => {
                    let choice = pick.with(|pick| providers.choice(pick.as_ref()));
                    profile::lists(&loaded.offered, choice.as_ref(), &loaded.new)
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
        forms::get::<BotForm>(form)?.editable()?;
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

    /// Asks the server to check `provider`'s CLI again; New Bot then
    /// offers it as the server now sees it.
    pub async fn recheck(form: u32, provider: String) -> Result<(), String> {
        let (providers, _) = new_parts(form)?;
        let info = profile::recheck(provider).await?;
        session::try_update(providers, |providers| {
            if let Providers::Loaded(loaded) = providers {
                profile::rechecked(&mut loaded.offered, info);
            }
        });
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
            Kind::New { request, .. } => {
                let Some(op) = f.create_op() else {
                    return Ok(());
                };
                if request.with_untracked(Request::busy) {
                    return Ok(());
                }
                // On disk before it is sent: a restart resends it under the
                // same request ID instead of creating the bot twice.
                crate::layout::remember_create(op.clone())?;
                let request_id = op.request_id;
                session::submit_settled(
                    request,
                    op,
                    move |op| client.create_bot(op),
                    move |settle, now, result| {
                        if create_settled(settle, now, &result) {
                            crate::layout::forget_create(request_id);
                        }
                        let (Settle::Settled, Ok(bot)) = (settle, result) else {
                            return;
                        };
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
    use crate::api::ClientError;

    fn api(status: u16, code: &str) -> Result<(), ClientError> {
        Err(ClientError::Api {
            status,
            code: code.into(),
            message: String::new(),
            retryable: false,
        })
    }

    /// New Bot reopened on a create of "Ada" under request 7 whose outcome
    /// is unknown, as after a restart.
    fn resumed() -> (BotForm, CreateBotRequest) {
        let avatar = Avatar {
            shape: AvatarShape::ALL[2],
            color: AvatarColor::ALL[3],
        };
        let op = CreateBotRequest {
            request_id: Uuid::from_u128(7),
            name: "Ada".into(),
            profile: None,
            category_id: None,
            avatar: Some(avatar),
        };
        let form = BotForm {
            kind: Kind::New {
                start: avatar,
                request: signal(Request::Unconfirmed {
                    op: op.clone(),
                    error: RESUMED.into(),
                }),
                providers: signal(Providers::Failed),
                pick: signal(None),
                category: signal(None),
            },
            name: signal("Ada".into()),
            shape: signal(avatar.shape),
            color: signal(avatar.color),
            done: signal(None),
        };
        (form, op)
    }

    #[test]
    fn a_resumed_create_is_locked_and_resends_the_saved_request() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (form, op) = resumed();
        assert!(form.locked());
        assert!(form.ready(), "Create resends it");
        assert_eq!(form.closing(), Closing::Clean, "it opens again on it");
        assert_eq!(form.create_op(), Some(op.clone()));
        // The resend goes under the same request ID, exactly as saved.
        let request = match form.kind {
            Kind::New { request, .. } => request,
            Kind::Edit { .. } => unreachable!(),
        };
        let mut resent = None;
        request.update(|r| resent = r.retry());
        assert_eq!(resent.map(|(_, sent)| sent), Some(op));
        assert!(form.locked(), "locked while it is out");
        assert!(!form.ready());
    }

    #[test]
    fn a_locked_create_refuses_an_edit() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (form, _) = resumed();
        assert_eq!(
            form.editable(),
            Err("The bot may have been created. Create sends the same request again before you can change it.".to_owned())
        );
    }

    #[test]
    fn a_refused_create_unlocks_the_form_for_another_request() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (form, op) = resumed();
        let Kind::New { request, .. } = form.kind else {
            unreachable!()
        };
        request.set(Request::Failed("That name is taken.".into()));
        assert!(!form.locked());
        assert_eq!(form.editable(), Ok(()));
        form.name.set(" Bea ".into());
        let next = form.create_op().expect("New Bot");
        assert_ne!(next.request_id, Uuid::from_u128(7));
        assert_eq!(next.name, "Bea");
        assert_eq!(next.avatar, op.avatar);
    }

    fn named(id: u128, name: &str) -> else_wire::bots::Category {
        else_wire::bots::Category {
            id: Uuid::from_u128(id),
            name: name.into(),
            position: None,
            created_at: chrono::DateTime::UNIX_EPOCH,
            updated_at: chrono::DateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_new_bot_is_created_in_the_category_picked_while_it_exists() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        session::bots().update(|b| b.categories = vec![named(1, "Work"), named(2, "Home")]);
        let (form, _) = resumed();
        let Kind::New {
            request, category, ..
        } = form.kind
        else {
            unreachable!()
        };
        request.set(Request::Idle);
        assert_eq!(
            category_choices(None),
            vec![
                CategoryOption {
                    id: None,
                    label: "Unassigned".into(),
                    picked: true
                },
                CategoryOption {
                    id: Some(Uuid::from_u128(1).to_string()),
                    label: "Work".into(),
                    picked: false
                },
                CategoryOption {
                    id: Some(Uuid::from_u128(2).to_string()),
                    label: "Home".into(),
                    picked: false
                },
            ]
        );
        category.set(Some(Uuid::from_u128(2)));
        assert_eq!(
            form.create_op().expect("New Bot").category_id,
            Some(Uuid::from_u128(2))
        );
        // Deleted meanwhile: the bot goes to Unassigned.
        session::bots().update(|b| b.categories = vec![named(1, "Work")]);
        assert_eq!(form.create_op().expect("New Bot").category_id, None);
        // Without categories the field does not show.
        session::bots().update(|b| b.categories.clear());
        assert_eq!(category_choices(None), Vec::new());
    }

    /// Whether a first send (`resend` false) or a resend of an unknown
    /// outcome settles to forgetting the create.
    fn forgets(resend: bool, result: Result<(), ClientError>) -> bool {
        let mut request = Request::<u32>::Idle;
        let mut attempt = request.begin(1).unwrap();
        if resend {
            let _ = request.settle(attempt, &api(502, "bad_gateway"));
            attempt = request.retry().unwrap().0;
        }
        let settle = request.settle(attempt, &result);
        create_settled(settle, &request, &result)
    }

    #[test]
    fn a_create_is_resent_until_the_server_took_or_refused_it() {
        assert!(forgets(false, Ok(())));
        assert!(forgets(false, api(400, "invalid_name")));
        assert!(forgets(false, api(503, "provider_unavailable")));
        assert!(!forgets(false, api(502, "bad_gateway")));
        assert!(!forgets(false, api(409, "request_conflict")));
        assert!(!forgets(
            false,
            Err(ClientError::Unreachable {
                origin: "http://a".into(),
                cause: "refused".into(),
            })
        ));
        // A resend the server never handled says nothing of the first send.
        assert!(!forgets(true, Err(ClientError::Unauthorized)));
        assert!(!forgets(
            true,
            Err(ClientError::Transport("no tailnet".into()))
        ));
        assert!(forgets(true, Ok(())));
        // A stale answer settles nothing, unless the bot was created.
        let request = Request::<u32>::Idle;
        assert!(!create_settled(
            Settle::Stale,
            &request,
            &api(400, "invalid_name")
        ));
        assert!(create_settled(Settle::Stale, &request, &Ok(())));
    }

    #[test]
    fn a_first_create_the_server_never_handled_is_forgotten() {
        assert!(forgets(false, Err(ClientError::Unauthorized)));
        assert!(forgets(
            false,
            Err(ClientError::Transport("no tailnet".into()))
        ));
    }
}
