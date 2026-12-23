//! A bot's provider and model, picked as iOS Settings picks one option:
//! the provider, its model, the reasoning effort and the speed. TSX opens
//! it while its page shows, with a lease of its own ([`crate::scopes`]);
//! the pages of one bot share its choice and its save. Save saves it to
//! the bot.

use else_client::request::Request;
use else_wire::settings::ProfileChoice;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::model::{self, ProfileInfo, Reconciled};
use super::profile::{self, PickList, ProfileLists};
use crate::ids::parse_id;
use crate::scopes::{Lease, Registry, Scope, Scopes};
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
    /// Under the models: the picked provider's list could not be refreshed
    /// ("Couldn't refresh Codex's models. Showing the last list it gave.").
    pub refresh_note: Option<String>,
    /// No provider can run on the server's computer yet.
    pub unavailable: Option<String>,
}

/// What the picker says when `provider`'s latest list failed, as the GPUI
/// picker says it: which list it shows instead.
pub fn refresh_note(provider: &else_wire::settings::ProviderInfo) -> Option<String> {
    provider.catalog.refresh_error.as_ref()?;
    let shown = if provider.catalog.listed_at.is_some() {
        "Showing the last list it gave."
    } else {
        "Showing the built-in list."
    };
    Some(format!(
        "Couldn't refresh {}'s models. {shown}",
        provider.state.label
    ))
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
    new: &profile::NewModels,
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
    state.lists = profile::lists(&info.providers, choice, new);
    state.refresh_note = choice
        .and_then(|c| info.providers.iter().find(|p| p.state.id == c.provider_id))
        .and_then(refresh_note);
    state.unavailable = (!info.providers.iter().any(|p| p.state.cli_available))
        .then(|| "No provider is available on this computer yet.".to_owned());
    state
}

thread_local! {
    static PICKERS: Scopes<Uuid, Picker> = Scopes::new("This picker is closed.");
}

/// Closes every picker, as a switch of servers does.
pub(crate) fn close_all() {
    PICKERS.close_all();
}

/// Opens `bot`'s picker, or shares it with the bot's other Model page;
/// the page's lease.
fn open_picker(bot: Uuid) -> Result<Lease, String> {
    if PICKERS.get(&bot).is_err() {
        session::current()?;
    }
    PICKERS.open(bot, || Ok(picker(bot)))
}

/// The picker `lease` holds.
fn leased(lease: Lease) -> Result<std::rc::Rc<Scope<Picker>>, String> {
    Ok(PICKERS.leased(lease)?.scope().clone())
}

/// Picks option `id` of `list` in the picker `lease` holds.
fn pick(lease: Lease, list: PickList, id: &str) -> Result<(), String> {
    let picker = leased(lease)?;
    let info = untracked(|| picker.load.get())
        .ok_or_else(|| "The providers have not loaded.".to_owned())?;
    let current = picker.choice.get_untracked();
    let next = profile::pick(&info.providers, current.as_ref(), list, id)?;
    picker.choice.set(Some(next));
    Ok(())
}

/// A new picker of `bot`, reading its profile.
fn picker(bot: Uuid) -> Picker {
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
    let new = signal(profile::NewModels::new());
    let save = signal(Request::<ProfileChoice>::Idle);
    // The picker opens on what the bot uses now, once it has loaded.
    let opened = stored(false);
    effect(move || {
        if let Some(info) = load.get()
            && !opened.replace(true)
        {
            choice.set(model::shown(&info.providers, info.saved.as_ref()));
            new.set(crate::layout::see_models(&info.providers));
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
        let mut state = choice.with(|choice| {
            new.with(|new| load.with(|info| model_state(info, load.error(), choice.as_ref(), new)))
        });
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
}

/// A bot's provider and model, picked as iOS Settings picks one option:
/// the provider, its model, the reasoning effort and the speed. Open it
/// while its page shows; Save saves it to the bot.
#[module]
pub struct BotModel;

#[module]
impl BotModel {
    /// Opens `bot`'s model picker and reads its profile, or shares it with
    /// the bot's other Model page; the page's lease.
    pub fn open(bot: String, _cx: &mut ModuleCx) -> Result<Lease, String> {
        open_picker(parse_id(&bot, "bot")?)
    }

    /// Closes the page's `lease`; the last forgets the choice. A save it
    /// sent goes on. A lease closed already closes nothing.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        PICKERS.release(lease);
    }

    /// The picker, live.
    pub fn state(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<ModelState>, String> {
        Ok(leased(lease)?.state)
    }

    /// Picks option `id` of `list`; rejects a pick the lists do not offer
    /// or that the provider cannot run. A provider or model pick keeps the
    /// rest of the profile when the provider still offers it.
    pub fn pick(
        lease: Lease,
        list: PickList,
        id: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        pick(lease, list, &id)
    }

    /// Asks the server to check `provider`'s CLI again, then reads the
    /// providers again: one the owner just installed or logged in to can
    /// then be picked.
    pub async fn recheck(lease: Lease, provider: String) -> Result<(), String> {
        let load = leased(lease)?.load;
        profile::recheck(provider).await?;
        load.refetch();
        Ok(())
    }

    /// Saves the choice to the bot. A save whose outcome is unknown checks
    /// the server first, so it neither repeats nor overwrites a change made
    /// on another device. Whether it saved: then close the page.
    pub async fn save(lease: Lease) -> Result<bool, String> {
        let picker = leased(lease)?;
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
        let owner = picker.owner();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::profile::tests::provider;
    use nsh_core::element::Runtime;

    /// The effort the page of `lease` shows picked.
    fn effort_shown(lease: Lease) -> Option<String> {
        leased(lease)
            .unwrap()
            .state
            .get_untracked()
            .lists
            .efforts
            .into_iter()
            .find(|e| e.picked)
            .map(|e| e.id)
    }

    #[test]
    fn the_picker_says_when_a_list_is_stale_or_no_provider_runs() {
        let mut codex = provider("codex", false, &[("m1", &["low"], &["default"])]);
        assert_eq!(refresh_note(&codex), None);
        codex.catalog.refresh_error = Some("timed out".into());
        assert_eq!(
            refresh_note(&codex).as_deref(),
            Some("Couldn't refresh CODEX's models. Showing the built-in list.")
        );
        codex.catalog.listed_at = Some(chrono::Utc::now());
        assert_eq!(
            refresh_note(&codex).as_deref(),
            Some("Couldn't refresh CODEX's models. Showing the last list it gave.")
        );
        let info = ProfileInfo {
            providers: vec![codex.clone()],
            saved: None,
        };
        let choice = crate::screens::profile::tests::choice("codex", "m1", "low", "default");
        let state = model_state(Some(&info), None, Some(&choice), &Default::default());
        assert_eq!(
            state.unavailable.as_deref(),
            Some("No provider is available on this computer yet.")
        );
        assert!(state.refresh_note.is_some());
        codex.state.cli_available = true;
        let info = ProfileInfo {
            providers: vec![codex],
            saved: None,
        };
        assert_eq!(
            model_state(Some(&info), None, Some(&choice), &Default::default()).unavailable,
            None
        );
    }

    #[test]
    fn two_model_pages_of_one_bot_show_and_save_one_choice() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let bot = Uuid::nil();
        let first = PICKERS.open(bot, || Ok(picker(bot))).unwrap();
        let second = PICKERS.open(bot, || Ok(picker(bot))).unwrap();
        leased(first).unwrap().load.mutate(ProfileInfo {
            providers: vec![provider(
                "a",
                true,
                &[("m1", &["low", "high"], &["default"])],
            )],
            saved: None,
        });
        pick(first, PickList::Effort, "high").unwrap();
        assert_eq!(effort_shown(second).as_deref(), Some("high"));
        pick(second, PickList::Effort, "low").unwrap();
        assert_eq!(effort_shown(first).as_deref(), Some("low"));
        assert!(leased(first).unwrap().state.get_untracked().can_save);
        PICKERS.release(first);
        assert_eq!(
            pick(first, PickList::Effort, "high"),
            Err("This picker is closed.".to_owned()),
            "a closed page's lease picks nothing"
        );
        assert_eq!(effort_shown(second).as_deref(), Some("low"));
    }
}
