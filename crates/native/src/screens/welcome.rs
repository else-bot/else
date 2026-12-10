//! The welcome step a new installation shows before anything else: name
//! the main bot and choose its provider and model, which become the
//! defaults. The server repeats a completed onboarding safely (it changes
//! the settings again without a second greeting), so a resend after a lost
//! answer is the same request.

use else_client::request::Request;
use else_wire::settings::{Capabilities, ProfileChoice, ProviderInfo};
use nsh_core::prelude::*;

use super::profile::{self, PickList, ProfileLists};
use crate::forms;
use crate::session;

/// What the welcome step found on the server.
#[derive(Debug, Clone, PartialEq)]
enum Load {
    Loading,
    Failed(String),
    /// The installation is onboarded: no welcome step.
    Done,
    /// The step is to be shown, with these providers.
    Required(Vec<ProviderInfo>),
}

impl Load {
    fn of(caps: Capabilities) -> Self {
        if caps.onboarding_required {
            Self::Required(caps.offered())
        } else {
            Self::Done
        }
    }
}

struct Welcome {
    load: Signal<Load>,
    /// The server's defaults, as it reported them.
    defaults: Signal<Option<ProfileChoice>>,
    name: Signal<String>,
    pick: Signal<Option<ProfileChoice>>,
    request: Signal<Request<(String, ProfileChoice)>>,
    /// The main bot's id once the server took the step.
    done: Signal<Option<String>>,
}

/// The profile shown before the owner picks one: the server's defaults
/// as the catalog applies them, else the first provider that can run.
fn first_choice(
    providers: &[ProviderInfo],
    defaults: Option<&ProfileChoice>,
) -> Option<ProfileChoice> {
    defaults
        .and_then(|wanted| {
            providers
                .iter()
                .find(|p| p.state.id == wanted.provider_id)
                .and_then(|p| p.choice(Some(wanted)))
        })
        .or_else(|| {
            providers
                .iter()
                .find(|p| p.state.cli_available)
                .and_then(|p| p.choice(None))
        })
}

impl Welcome {
    fn providers(&self) -> Vec<ProviderInfo> {
        match self.load.get() {
            Load::Required(providers) => providers,
            _ => Vec::new(),
        }
    }

    fn choice(&self) -> Option<ProfileChoice> {
        self.pick
            .get()
            .or_else(|| first_choice(&self.providers(), self.defaults.get().as_ref()))
    }

    fn busy(&self) -> bool {
        self.request.with(Request::busy)
    }
}

/// The welcome step's state.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WelcomeState {
    /// `"loading"`, `"failed"`, `"done"` (no welcome step) or `"required"`.
    pub status: String,
    /// Why the server's settings could not be read.
    pub problem: Option<String>,
    /// What the name field holds.
    pub name: String,
    /// The provider, model, reasoning and speed lists.
    pub lists: ProfileLists,
    /// No provider can run here: Get started stays off.
    pub unavailable: Option<String>,
    /// "Get started" or "Starting…".
    pub action: String,
    /// The request is under way.
    pub busy: bool,
    /// Why the last attempt did not go through, or what is missing.
    pub request_problem: Option<String>,
    /// The main bot's id once the server took the step.
    pub done: Option<String>,
}

const UNCONFIRMED: &str = "It may have been saved. Getting started again is safe.";

fn state(w: &Welcome) -> WelcomeState {
    let busy = w.busy();
    let mut state = WelcomeState {
        name: w.name.get(),
        action: if busy { "Starting…" } else { "Get started" }.to_owned(),
        busy,
        request_problem: w.request.with(|r| session::problem(r, UNCONFIRMED)),
        done: w.done.get(),
        ..WelcomeState::default()
    };
    match w.load.get() {
        Load::Loading => state.status = "loading".to_owned(),
        Load::Failed(problem) => {
            state.status = "failed".to_owned();
            state.problem = Some(problem);
        }
        Load::Done => state.status = "done".to_owned(),
        Load::Required(providers) => {
            state.status = "required".to_owned();
            state.lists =
                profile::lists(&providers, w.choice().as_ref(), &profile::NewModels::new());
            if !providers.iter().any(|p| p.state.cli_available) {
                state.unavailable = Some(
                    "No provider can run on the server yet. Install one, then check again."
                        .to_owned(),
                );
            }
        }
    }
    state
}

/// What a submit sends, or why it cannot.
fn validate(
    name: &str,
    choice: Option<ProfileChoice>,
) -> Result<(String, ProfileChoice), &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give your assistant a name.");
    }
    let choice = choice.ok_or("Choose a model.")?;
    Ok((name.to_owned(), choice))
}

fn load(welcome: &Welcome) {
    let (load, defaults) = (welcome.load, welcome.defaults);
    let Ok(server) = session::current() else {
        load.set(Load::Failed("No server is connected.".to_owned()));
        return;
    };
    load.set(Load::Loading);
    let client = server.client.clone();
    spawn(async move {
        match client.capabilities().await {
            Ok(caps) => {
                defaults.try_set(caps.defaults.clone());
                load.try_set(Load::of(caps));
            }
            Err(error) => {
                load.try_set(Load::Failed(session::redact_keys(error.to_string())));
            }
        }
    });
}

/// The welcome step, for TSX: open it once connected, show it while its
/// state is `required`, and close it when it goes.
#[module]
pub struct WelcomeStep;

#[module]
impl WelcomeStep {
    /// Opens the step on the server connected and reads whether it is
    /// needed; the step's id. The name starts as the main bot's.
    pub fn open(_cx: &mut ModuleCx) -> Result<u32, String> {
        session::current()?;
        let main = session::bots().with_untracked(|bots| {
            bots.default_bot_id
                .and_then(|id| bots.list.iter().find(|bot| bot.id == id))
                .map(|bot| bot.name.clone())
        });
        let id = forms::open(move || Welcome {
            load: signal(Load::Loading),
            defaults: signal(None),
            name: signal(main.unwrap_or_default()),
            pick: signal(None),
            request: signal(Request::Idle),
            done: signal(None),
        });
        load(&*forms::get::<Welcome>(id)?);
        Ok(id)
    }

    /// Reads the server's settings again (after installing a provider, or
    /// when they failed to load).
    pub fn reload(step: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        load(&*forms::get::<Welcome>(step)?);
        Ok(())
    }

    /// Closes the step. A request it sent goes on.
    pub fn close(step: u32, _cx: &mut ModuleCx) {
        forms::close(step);
    }

    /// The step, live.
    pub fn state(step: u32, _cx: &mut ModuleCx) -> Result<Memo<WelcomeState>, String> {
        forms::state::<Welcome, _>(step, state)
    }

    /// The owner typed in the name field; a failed attempt is forgotten.
    pub fn set_name(step: u32, name: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let w = forms::get::<Welcome>(step)?;
        w.name.set(name);
        if matches!(w.request.get_untracked(), Request::Failed(_)) {
            w.request.set(Request::Idle);
        }
        Ok(())
    }

    /// Picks option `id` of `list`; rejects a pick the lists do not offer
    /// or that the provider cannot run.
    pub fn pick(step: u32, list: PickList, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let w = forms::get::<Welcome>(step)?;
        let (providers, current) = untracked(|| (w.providers(), w.choice()));
        let next = profile::pick(&providers, current.as_ref(), list, &id)?;
        w.pick.set(Some(next));
        Ok(())
    }

    /// Names the main bot and gives it the profile chosen; the state's
    /// `done` holds the main bot once the server took it.
    pub fn submit(step: u32, _cx: &mut ModuleCx) -> Result<(), String> {
        let w = forms::get::<Welcome>(step)?;
        if untracked(|| w.busy()) {
            return Ok(());
        }
        let op = match untracked(|| validate(&w.name.get(), w.choice())) {
            Ok(op) => op,
            Err(why) => {
                w.request.set(Request::Failed(why.to_owned()));
                return Ok(());
            }
        };
        let client = session::current()?.client.clone();
        let (request, done, load) = (w.request, w.done, w.load);
        session::submit(
            request,
            op,
            move |(name, choice)| client.onboard(name, choice),
            move |main| {
                if request.try_set(Request::Idle) {
                    done.try_set(Some(main.to_string()));
                    load.try_set(Load::Done);
                }
                // The main bot's new name, as the sidebar shows it.
                if session::current().is_ok() {
                    session::refresh_bots();
                }
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::profile::tests::{choice, provider};

    #[test]
    fn a_name_and_a_model_are_required() {
        let picked = choice("codex", "gpt", "medium", "");
        assert_eq!(
            validate("  ", Some(picked.clone())),
            Err("Give your assistant a name.")
        );
        assert_eq!(validate("Jarvis", None), Err("Choose a model."));
        assert_eq!(
            validate("  Jarvis ", Some(picked.clone())),
            Ok(("Jarvis".to_owned(), picked))
        );
    }

    #[test]
    fn shows_the_defaults_else_the_first_provider_that_runs() {
        let providers = vec![
            provider("claude", false, &[("opus", &["high"], &["default"])]),
            provider("codex", true, &[("gpt", &["low", "medium"], &["default"])]),
        ];
        assert_eq!(
            first_choice(&providers, None),
            Some(choice("codex", "gpt", "medium", "default"))
        );
        let defaults = choice("claude", "opus", "high", "default");
        assert_eq!(first_choice(&providers, Some(&defaults)), Some(defaults));
    }
}
