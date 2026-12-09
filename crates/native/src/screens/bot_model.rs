//! A bot's provider and model, picked as iOS Settings picks one option:
//! the provider, its model, the reasoning effort and the speed. TSX opens
//! it as a form ([`crate::forms`]) while its page shows; Save saves it to
//! the bot.

use else_client::request::Request;
use else_wire::settings::ProfileChoice;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::model::{self, ProfileInfo, Reconciled};
use super::profile::{self, PickList, ProfileLists};
use crate::forms;
use crate::ids::parse_id;
use crate::session;

/// The Model screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ModelState {
    /// `"loading"`, `"failed"` or `"ready"`.
    pub status: String,
    /// Why it failed to load.
    pub problem: Option<String>,
    /// No provider lists models.
    pub empty: Option<String>,
    /// Over the lists: the bot's provider is gone.
    pub gone_note: Option<String>,
    /// Under the lists: the bot follows the defaults.
    pub follows_note: Option<String>,
    /// The provider, model, reasoning and speed lists.
    pub lists: ProfileLists,
    /// "Save" or "Saving…".
    pub save_label: String,
    /// Save is enabled: the choice changed and no save is under way.
    pub can_save: bool,
    /// Why the last save failed.
    pub save_problem: Option<String>,
}

struct Picker {
    bot: Uuid,
    load: Resource<ProfileInfo, String>,
    choice: Signal<Option<ProfileChoice>>,
    save: Signal<Request<ProfileChoice>>,
    ready: Memo<bool>,
    state: Memo<ModelState>,
}

fn model_state(
    info: Option<&ProfileInfo>,
    error: Option<String>,
    choice: Option<&ProfileChoice>,
) -> ModelState {
    let mut state = ModelState::default();
    let Some(info) = info else {
        state.status = if error.is_some() { "failed" } else { "loading" }.to_owned();
        state.problem = error;
        return state;
    };
    state.status = "ready".to_owned();
    if info.providers.is_empty() {
        state.empty = Some("No provider on the server lists models yet.".to_owned());
        return state;
    }
    state.gone_note = model::gone_note(info);
    state.follows_note = info
        .saved
        .as_ref()
        .is_none_or(|s| !s.own)
        .then(|| model::FOLLOWS_NOTE.to_owned());
    state.lists = profile::lists(&info.providers, choice);
    state
}

fn open_picker(bot: Uuid) -> Result<u32, String> {
    session::current()?;
    Ok(forms::open(move || {
        let load = resource(
            || Some(()),
            move |(), _| async move {
                let server = session::current()?;
                model::load_profile(server.client.clone(), bot)
                    .await
                    .map_err(session::redact_keys)
            },
        );
        let choice = signal(None::<ProfileChoice>);
        let save = signal(Request::<ProfileChoice>::Idle);
        // The picker opens on what the bot uses now, once it has loaded.
        let opened = stored(false);
        effect(move || {
            if let Some(info) = load.get()
                && !opened.replace(true)
            {
                choice.set(model::shown(&info.providers, info.saved.as_ref()));
            }
        });
        // Changed from what the bot uses now, own or followed: opening
        // the screen and tapping Save cannot pin the defaults by accident.
        let dirty = computed(move || match load.get() {
            Some(ProfileInfo { saved, .. }) => {
                let chosen = choice.get();
                chosen.is_some() && chosen != saved.map(|s| s.choice)
            }
            None => false,
        });
        let ready = computed(move || dirty.get() && !save.with(Request::busy));
        let state = computed(move || {
            let mut state = choice
                .with(|choice| load.with(|info| model_state(info, load.error(), choice.as_ref())));
            save.with(|r| {
                state.save_label = if r.busy() { "Saving…" } else { "Save" }.to_owned();
                state.save_problem = session::problem(r, model::SAVE_UNCONFIRMED);
            });
            state.can_save = ready.get();
            state
        });
        Picker {
            bot,
            load,
            choice,
            save,
            ready,
            state,
        }
    }))
}

/// A bot's provider and model, picked as iOS Settings picks one option:
/// the provider, its model, the reasoning effort and the speed. Open it
/// while its page shows; Save saves it to the bot.
#[module]
pub struct BotModel;

#[module]
impl BotModel {
    /// Opens `bot`'s model picker and reads its profile; its id.
    pub fn open(bot: String, _cx: &mut ModuleCx) -> Result<u32, String> {
        open_picker(parse_id(&bot, "bot")?)
    }

    /// Closes the picker, forgetting the choice. A save it sent goes on.
    pub fn close(form: u32, _cx: &mut ModuleCx) {
        forms::close(form);
    }

    /// The picker, live.
    pub fn state(form: u32, _cx: &mut ModuleCx) -> Result<Memo<ModelState>, String> {
        Ok(forms::get::<Picker>(form)?.state)
    }

    /// Picks option `id` of `list`; rejects a pick the lists do not offer
    /// or that the provider cannot run. A provider or model pick keeps the
    /// rest of the profile when the provider still offers it.
    pub fn pick(form: u32, list: PickList, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let picker = forms::get::<Picker>(form)?;
        let info = untracked(|| picker.load.get())
            .ok_or_else(|| "The providers have not loaded.".to_owned())?;
        let current = picker.choice.get_untracked();
        let next = profile::pick(&info.providers, current.as_ref(), list, &id)?;
        picker.choice.set(Some(next));
        Ok(())
    }

    /// Saves the choice to the bot. A save whose outcome is unknown checks
    /// the server first, so it neither repeats nor overwrites a change made
    /// on another device. Whether it saved: then close the page.
    pub async fn save(form: u32) -> Result<bool, String> {
        let picker = forms::get::<Picker>(form)?;
        let bot = picker.bot;
        let Some(picked) = picker.choice.get_untracked() else {
            return Ok(false);
        };
        if !picker.ready.get_untracked() {
            return Ok(false);
        }
        let save = picker.save;
        let load = picker.load;
        let choice = picker.choice;
        // The page may close before the answer comes.
        let owner = forms::owner(form)?;
        let retry = save.with_untracked(|r| r.unconfirmed_op() == Some(&picked));
        let loaded = untracked(|| load.get()).and_then(|info| info.saved);
        let client = session::current()?.client.clone();
        let retried = picked.clone();
        let saved = session::submit_and_wait(
            save,
            picked,
            move |picked| model::save(client, bot, picked, retry, loaded),
            move |found| match found {
                Reconciled::Saved(saved) => {
                    save.try_set(Request::Idle);
                    if let Some(info) = owner.is_live().then(|| untracked(|| load.get())).flatten()
                    {
                        load.mutate(ProfileInfo {
                            saved: Some(saved),
                            ..info
                        });
                    }
                    true
                }
                Reconciled::Changed(latest) => {
                    save.try_set(Request::Failed(model::CHANGED_ELSEWHERE.into()));
                    if let Some(info) = owner.is_live().then(|| untracked(|| load.get())).flatten()
                    {
                        choice.set(model::shown(&info.providers, latest.as_ref()));
                        load.mutate(ProfileInfo {
                            saved: latest,
                            ..info
                        });
                    }
                    false
                }
                Reconciled::Unread(error) => {
                    save.try_set(Request::Unconfirmed { op: retried, error });
                    false
                }
                Reconciled::Unchanged => false,
            },
        )
        .await;
        Ok(saved == Some(true))
    }
}
