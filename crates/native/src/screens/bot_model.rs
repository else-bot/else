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
use super::routine::Change;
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
    /// A routine's picker: its name over the lists.
    pub title: Option<String>,
    /// A routine's picker: "Use bot model" is on, and the lists hide. None
    /// for the bot's own picker.
    pub follow: Option<bool>,
    /// What "Use bot model" does, under it.
    pub follow_detail: Option<String>,
    /// A routine's picker: when the change applies.
    pub applies_note: Option<String>,
}

/// What a routine's picker says of "Use bot model".
pub const FOLLOW_DETAIL: &str = "Follow the bot's model, including future changes.";

/// When a routine's new model applies.
pub const ROUTINE_APPLIES: &str =
    "Applies to future runs. Runs already queued or running keep their model.";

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
    target: Target,
    ready: Memo<bool>,
    state: Memo<ModelState>,
}

/// Whose model a picker picks.
#[derive(Clone, Copy)]
enum Target {
    /// The bot's, saved by the picker's own request.
    Bot {
        save: Signal<Request<ProfileChoice>>,
    },
    /// A routine's own, or the bot's to follow.
    Routine(RoutineTarget),
}

#[derive(Clone, Copy)]
struct RoutineTarget {
    id: Uuid,
    name: Signal<String>,
    /// "Use bot model" is on.
    follow: Signal<bool>,
    /// Its own model when the picker opened; none follows the bot.
    own: Signal<Option<ProfileChoice>>,
    /// The routine's change request, which its switches share.
    request: Signal<Request<Change>>,
}

impl RoutineTarget {
    /// What Apply saves: none follows the bot's model.
    fn chosen(&self, choice: Option<ProfileChoice>) -> Option<ProfileChoice> {
        if self.follow.get() { None } else { choice }
    }

    /// Apply changes something: a model picked, or following switched.
    fn dirty(&self, choice: Option<ProfileChoice>) -> bool {
        (self.follow.get() || choice.is_some()) && self.chosen(choice) != self.own.get()
    }
}

/// What a picker is open for: a bot, or one of its routines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Bot(Uuid),
    Routine(Uuid),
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
    static PICKERS: Scopes<Key, Picker> = Scopes::new("This picker is closed.");
}

/// Closes every picker, as a switch of servers does.
pub(crate) fn close_all() {
    PICKERS.close_all();
}

/// Opens `bot`'s picker, or shares it with the bot's other Model page;
/// the page's lease.
fn open_picker(bot: Uuid) -> Result<Lease, String> {
    if PICKERS.get(&Key::Bot(bot)).is_err() {
        session::current()?;
    }
    PICKERS.open(Key::Bot(bot), || Ok(picker(bot, None)))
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

/// A routine whose picker opens.
struct Routine {
    id: Uuid,
    name: String,
    /// Its own model; none follows the bot's.
    own: Option<ProfileChoice>,
    /// Its change request, which its switches share.
    request: Signal<Request<Change>>,
}

/// A new picker of `bot`'s model, or of `routine`'s, reading the bot's
/// profile.
fn picker(bot: Uuid, routine: Option<Routine>) -> Picker {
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
    let target = match routine {
        None => Target::Bot {
            save: signal(Request::Idle),
        },
        Some(r) => Target::Routine(RoutineTarget {
            id: r.id,
            name: signal(r.name),
            follow: signal(r.own.is_none()),
            own: signal(r.own),
            request: r.request,
        }),
    };
    // The picker opens on what the bot or the routine uses now, once it
    // has loaded.
    let opened = stored(false);
    effect(move || {
        if let Some(info) = load.get()
            && !opened.replace(true)
        {
            let bot_model = model::shown(&info.providers, info.saved.as_ref());
            choice.set(match target {
                Target::Bot { .. } => bot_model,
                Target::Routine(r) => r.own.get_untracked().or(bot_model),
            });
            new.set(crate::layout::see_models(&info.providers));
        }
    });
    let ready = computed(move || match target {
        // Changed from what the bot uses now, own or followed: opening
        // the screen and tapping Save cannot pin the defaults by accident.
        Target::Bot { save } => {
            let dirty = match load.get() {
                Some(ProfileInfo { saved, .. }) => {
                    let chosen = choice.get();
                    chosen.is_some() && chosen != saved.map(|s| s.choice)
                }
                None => false,
            };
            dirty && !save.with(Request::busy)
        }
        Target::Routine(r) => {
            load.with(|info| info.is_some())
                && r.dirty(choice.get())
                && !r.request.with(Request::busy)
        }
    });
    let state = computed(move || {
        let mut state = choice.with(|choice| {
            new.with(|new| load.with(|info| model_state(info, load.error(), choice.as_ref(), new)))
        });
        match target {
            Target::Bot { save } => save.with(|r| {
                state.save_label = if r.busy() { "Saving…" } else { "Save" }.to_owned();
                state.save_problem = session::problem(r, model::SAVE_UNCONFIRMED);
            }),
            Target::Routine(r) => {
                state.title = Some(r.name.get());
                state.follows_note = None;
                state.follow = Some(r.follow.get());
                state.follow_detail = Some(FOLLOW_DETAIL.to_owned());
                state.applies_note = Some(ROUTINE_APPLIES.to_owned());
                r.request.with(|request| {
                    state.save_label = if request.busy() {
                        "Applying…"
                    } else {
                        "Apply"
                    }
                    .to_owned();
                    state.save_problem =
                        super::problem(request).map(|p| format!("Couldn't apply. {p}"));
                });
            }
        }
        state.can_save = ready.get();
        state
    });
    Picker {
        bot,
        load,
        choice,
        target,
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

    /// Opens a picker of routine `routine`'s model, from `bot`'s open
    /// details: its own model, or "Use bot model". The page's lease.
    pub fn open_routine(bot: String, routine: String, _cx: &mut ModuleCx) -> Result<Lease, String> {
        let bot = parse_id(&bot, "bot")?;
        let id = parse_id(&routine, "routine")?;
        let page = super::bot::get(bot)?;
        let saved = super::routine::find_routine(&page, id)
            .ok_or_else(|| super::routine::GONE.to_owned())?;
        let opening = Routine {
            id,
            name: saved.name,
            own: saved.model,
            request: page.change(id),
        };
        PICKERS.open(Key::Routine(id), || {
            // The change request is the details'; they stay open for as long
            // as the picker reads it.
            let details = super::bot::open(bot)?;
            cleanup(move || super::bot::close(details));
            Ok(picker(bot, Some(opening)))
        })
    }

    /// Turns a routine picker's "Use bot model" on or off.
    pub fn follow_bot(lease: Lease, on: bool, _cx: &mut ModuleCx) -> Result<(), String> {
        match leased(lease)?.target {
            Target::Routine(r) => {
                r.follow.set(on);
                Ok(())
            }
            Target::Bot { .. } => Err("The bot's own model follows nothing.".to_owned()),
        }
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
        if !picker.ready.get_untracked() {
            return Ok(false);
        }
        let save = match picker.target {
            Target::Bot { save } => save,
            // A routine's model saves through its change, as its switches
            // do; the routine's update brings it as the server saved it.
            Target::Routine(r) => {
                let chosen = untracked(|| r.chosen(picker.choice.get()));
                let page = super::bot::get(bot)?;
                return Ok(
                    super::routine::send_change(bot, r.id, &page, Change::Model(chosen)).await,
                );
            }
        };
        let Some(picked) = picker.choice.get_untracked() else {
            return Ok(false);
        };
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
        let first = PICKERS
            .open(Key::Bot(bot), || Ok(picker(bot, None)))
            .unwrap();
        let second = PICKERS
            .open(Key::Bot(bot), || Ok(picker(bot, None)))
            .unwrap();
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

    #[test]
    fn a_routine_picker_applies_its_own_model_or_follows_the_bot() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let bot = Uuid::nil();
        let own = crate::screens::profile::tests::choice("a", "m1", "low", "default");
        let request = signal(Request::<Change>::Idle);
        let open = |own: Option<ProfileChoice>| {
            let routine = Routine {
                id: Uuid::from_u128(own.is_some() as u128 + 1),
                name: "Digest".into(),
                own,
                request,
            };
            let lease = PICKERS
                .open(Key::Routine(routine.id), || Ok(picker(bot, Some(routine))))
                .unwrap();
            leased(lease).unwrap().load.mutate(ProfileInfo {
                providers: vec![provider(
                    "a",
                    true,
                    &[("m1", &["low", "high"], &["default"])],
                )],
                saved: None,
            });
            lease
        };
        let state = |lease| leased(lease).unwrap().state.get_untracked();
        let target = |lease| match leased(lease).unwrap().target {
            Target::Routine(r) => r,
            Target::Bot { .. } => panic!("a routine's picker"),
        };

        // Its own model: opening and applying changes nothing.
        let custom = open(Some(own.clone()));
        let shown = state(custom);
        assert_eq!(shown.title.as_deref(), Some("Digest"));
        assert_eq!(shown.follow, Some(false));
        assert_eq!(shown.save_label, "Apply");
        assert!(!shown.can_save);
        pick(custom, PickList::Effort, "high").unwrap();
        assert!(state(custom).can_save);
        // Following the bot again saves no model.
        target(custom).follow.set(true);
        assert!(state(custom).can_save);
        assert_eq!(untracked(|| target(custom).chosen(Some(own.clone()))), None);

        // Following the bot: turning it off picks a model of its own.
        let follows = open(None);
        assert_eq!(state(follows).follow, Some(true));
        assert!(!state(follows).can_save);
        target(follows).follow.set(false);
        assert!(state(follows).can_save);

        // Not while another change of the routine is under way.
        request.update(|r| {
            r.begin(Change::Enable(true));
        });
        assert!(!state(follows).can_save);
        assert_eq!(state(follows).save_label, "Applying…");
    }
}
