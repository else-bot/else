//! A connection question's card: signing in to an account the bot asks
//! for, or saving an inbox's app-specific password. The password leaves
//! with the request that sends it.

use else_client::connect::{Consent, Flow};
use else_wire::questions::Question;
use nsh_core::prelude::*;

use super::{AskItem, CardState};
use crate::asks::connection::{self, Action, Phase};
use crate::conversation::AskKey;
use crate::room::Room;
use crate::session;

#[derive(Clone)]
pub(in crate::room) struct ConnectionState {
    pub(super) phase: Signal<Phase>,
    flow: Flow,
}

impl ConnectionState {
    /// The card's state when `question` asks for a connection, first
    /// reading whether the account is connected already (from another card
    /// or bot). Runs under the room's owner.
    pub(super) fn make(room: &Room, question: &Question) -> Option<Self> {
        let consent = Consent::of(question)?;
        let client = session::current().ok()?.client.clone();
        let state = Self {
            phase: signal(Phase::Checking),
            flow: connection::flow(client, room.bot, question.id, consent),
        };
        // The phase starts as Checking, so only the read is left to start.
        state.recover();
        Some(state)
    }

    /// Reads back whether the account is connected.
    fn check(&self) {
        self.phase.set(Phase::Checking);
        self.recover();
    }

    fn recover(&self) {
        let (phase, flow) = (self.phase, self.flow.clone());
        session::spawn_held(async move {
            let result = flow.recover().await;
            phase.try_set(Phase::of(result, None));
        });
    }
}

/// A connection question's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ConnectionCard {
    /// What the bot adds under its question.
    pub context: Option<String>,
    /// The inbox it connects.
    pub account: Option<String>,
    /// What the card says while it works, in place of its buttons.
    pub working: Option<String>,
    /// The main button's label, when it shows.
    pub action: Option<String>,
    /// Decline shows beside it.
    pub can_decline: bool,
    /// The app-specific password field shows.
    pub password: bool,
    /// The line under the buttons.
    pub note: Option<String>,
    /// The note says what failed.
    pub note_failed: bool,
    /// The desktop's header icon: `"mail"` or `"plug"`.
    pub icon: String,
    /// "Gmail · requested by Scout": where the request points.
    pub source: String,
    /// The status pill.
    pub status: StatusPill,
    /// What the failure says, in a callout in place of the steps and facts.
    pub error: Option<String>,
    /// The sign-in's three steps, while one is under way.
    pub steps: Vec<StepItem>,
    /// What connecting gives: account, scopes, who uses it, where it is kept.
    pub facts: Vec<Fact>,
    /// The scopes it asks for, shown as code.
    pub scopes: Vec<String>,
    /// "Reopen browser" shows (the desktop's, while signing in), and can
    /// open the sign-in page again once it opened.
    pub reopen: Option<bool>,
}

/// A connection card's status: what it says and its color, `"danger"`,
/// `"warning"`, `"info"`, `"success"` or `"muted"`.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct StatusPill {
    pub label: String,
    pub tone: String,
    /// It is at work: its dots move.
    pub working: bool,
}

/// One step of a sign-in.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct StepItem {
    pub label: String,
    /// `"done"`, `"now"` or `"later"`.
    pub state: String,
}

/// A label and its value on a connection card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

/// The desktop's parts of a connection card, as the GPUI card draws them.
fn desktop(
    card: &mut ConnectionCard,
    phase: &Phase,
    consent: &Consent,
    action: &str,
    takes_password: bool,
    bot: &str,
) {
    card.reopen = match phase {
        Phase::SigningIn(url) => Some(url.is_some()),
        _ => None,
    };
    let (icon, source, address, scopes) = match consent {
        Consent::Email(email) => (
            "mail",
            email.provider.label().to_owned(),
            Some(email.address.clone()),
            Vec::new(),
        ),
        Consent::Mcp(mcp) => {
            let host = mcp
                .provider
                .as_deref()
                .map(|p| {
                    p.trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .trim_end_matches('/')
                        .to_owned()
                })
                .filter(|host| !host.is_empty());
            (
                "plug",
                host.unwrap_or_else(|| mcp.id.clone()),
                None,
                mcp.scopes.clone(),
            )
        }
    };
    let error = match phase {
        Phase::Ready(Some(error))
        | Phase::CheckFailed(error)
        | Phase::ConfirmationRequired(error) => Some(session::redact_keys(error.clone())),
        _ => None,
    };
    let (label, tone, working) = match phase {
        _ if error.is_some() => ("Needs attention", "danger", false),
        Phase::Ready(_) => ("Waiting for you", "warning", false),
        Phase::SigningIn(_) => ("Signing in", "info", true),
        Phase::Exchanging | Phase::Confirming => ("Connecting", "info", true),
        Phase::Done => ("Connected", "success", false),
        Phase::Cancelling => ("Cancelling", "muted", true),
        _ => ("Checking", "muted", true),
    };
    let now = match phase {
        _ if error.is_some() || takes_password => None,
        Phase::Ready(_) => Some(0),
        Phase::SigningIn(_) => Some(1),
        Phase::Exchanging | Phase::Confirming | Phase::Done => Some(2),
        _ => None,
    };
    let done_all = matches!(phase, Phase::Done);
    card.icon = icon.into();
    card.source = format!("{source} · requested by {bot}");
    card.status = StatusPill {
        label: label.into(),
        tone: tone.into(),
        working,
    };
    card.steps = now.map_or_else(Vec::new, |now| {
        [
            if now > 0 { "Browser opened" } else { action },
            "Grant access",
            "Confirm",
        ]
        .into_iter()
        .enumerate()
        .map(|(ix, label)| {
            let done = ix < now || done_all;
            StepItem {
                label: if done {
                    label.to_owned()
                } else {
                    format!("{} · {label}", ix + 1)
                },
                state: if done {
                    "done"
                } else if ix == now {
                    "now"
                } else {
                    "later"
                }
                .into(),
            }
        })
        .collect()
    });
    if error.is_none() {
        let fact = |label: &str, value: &str| Fact {
            label: label.into(),
            value: value.into(),
        };
        card.facts = address
            .iter()
            .map(|address| fact("Account", address))
            .chain([
                fact("Used by", "Every bot on this server, when you ask"),
                fact("Credentials", "Stored on the server, never in chat"),
            ])
            .collect();
        card.scopes = scopes;
    }
    card.error = error;
}

pub(super) fn show(item: &mut AskItem, question: &Question, state: &ConnectionState, bot: &str) {
    let phase = state.phase.get();
    let copy = connection::copy(&state.flow);
    let takes_password = state.flow.takes_password();
    let note = phase.note(&copy);
    item.kind = "connection".into();
    item.id = question.id.to_string();
    item.eyebrow = "CONNECT AN ACCOUNT".into();
    item.title = question.title.clone();
    let action = copy.action;
    let mut card = ConnectionCard {
        context: question.context.clone().filter(|c| !c.trim().is_empty()),
        account: connection::account(&state.flow.consent),
        working: phase.working().map(str::to_owned),
        action: phase
            .action(&copy, takes_password)
            .map(|(label, _)| label.to_owned()),
        can_decline: phase.can_decline(),
        password: takes_password && matches!(phase, Phase::Ready(_)),
        note_failed: note.as_ref().is_some_and(|(_, failed)| *failed),
        note: note.map(|(message, _)| session::redact_keys(message)),
        ..ConnectionCard::default()
    };
    desktop(
        &mut card,
        &phase,
        &state.flow.consent,
        action,
        takes_password,
        bot,
    );
    item.connection = Some(card);
}

impl Room {
    fn connection(&self, key: AskKey) -> Result<ConnectionState, String> {
        match self.card(key)?.1 {
            CardState::Connection(state) => Ok(state),
            _ => Err("This card is another kind.".into()),
        }
    }

    /// Does what the connection card's main button says: signs in, saves
    /// the app-specific password typed, confirms, or checks again. The
    /// password leaves with the request.
    pub fn connection_press(&self, key: AskKey, password: String) -> Result<(), String> {
        let state = self.connection(key)?;
        let (phase, flow) = (state.phase, state.flow.clone());
        let copy = connection::copy(&flow);
        let Some((_, action)) = phase.get_untracked().action(&copy, flow.takes_password()) else {
            return Ok(());
        };
        match action {
            Action::Check => state.check(),
            Action::Confirm => {
                phase.set(Phase::Confirming);
                session::spawn_held(async move {
                    phase.try_set(connection::confirm(&flow).await);
                });
            }
            Action::SignIn => {
                phase.set(Phase::SigningIn(None));
                session::spawn_held(async move {
                    let opened = move |url: &str| {
                        if phase.try_get() == Some(Phase::SigningIn(None)) {
                            phase.try_set(Phase::SigningIn(Some(url.to_owned())));
                        }
                    };
                    let exchanging = move || {
                        phase.try_set(Phase::Exchanging);
                    };
                    let confirming = move || {
                        phase.try_set(Phase::Confirming);
                    };
                    phase.try_set(connection::sign_in(&flow, opened, exchanging, confirming).await);
                });
            }
            Action::SavePassword => {
                let typed = password.trim().to_owned();
                if typed.is_empty() {
                    phase.set(Phase::Ready(Some(
                        "Paste the app-specific password first.".into(),
                    )));
                    return Ok(());
                }
                phase.set(Phase::Exchanging);
                session::spawn_held(async move {
                    let confirming = move || {
                        phase.try_set(Phase::Confirming);
                    };
                    phase.try_set(connection::save_password(&flow, typed, confirming).await);
                });
            }
        }
        Ok(())
    }

    /// Opens the provider's sign-in page again, while the sign-in waits on
    /// it.
    pub async fn reopen_sign_in(&self, key: AskKey) -> Result<(), String> {
        let state = self.connection(key)?;
        let Phase::SigningIn(Some(url)) = state.phase.get_untracked() else {
            return Ok(());
        };
        if open_url(&url).await {
            Ok(())
        } else {
            Err("The sign-in page could not open.".into())
        }
    }

    /// Declines the connection.
    pub fn decline_connection(&self, key: AskKey) -> Result<(), String> {
        let state = self.connection(key)?;
        if !state.phase.with_untracked(Phase::can_decline) {
            return Ok(());
        }
        let (phase, flow) = (state.phase, state.flow);
        phase.set(Phase::Cancelling);
        session::spawn_held(async move {
            phase.try_set(Phase::of(flow.cancel().await, None));
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::questions::{EmailConsent, McpConsent};

    fn shown(phase: Phase, consent: &Consent, takes_password: bool) -> ConnectionCard {
        let mut card = ConnectionCard::default();
        desktop(
            &mut card,
            &phase,
            consent,
            "Sign in",
            takes_password,
            "Scout",
        );
        card
    }

    #[test]
    fn a_sign_in_shows_its_steps_and_what_connecting_gives() {
        let mcp = Consent::Mcp(McpConsent {
            id: "linear".into(),
            provider: Some("https://mcp.linear.app/".into()),
            scopes: vec!["read".into()],
        });
        let ready = shown(Phase::Ready(None), &mcp, false);
        assert_eq!(ready.icon, "plug");
        assert_eq!(ready.source, "mcp.linear.app · requested by Scout");
        assert_eq!(ready.status.label, "Waiting for you");
        let steps: Vec<_> = ready
            .steps
            .iter()
            .map(|s| (s.label.as_str(), s.state.as_str()))
            .collect();
        assert_eq!(
            steps,
            [
                ("1 · Sign in", "now"),
                ("2 · Grant access", "later"),
                ("3 · Confirm", "later")
            ]
        );
        assert_eq!(ready.scopes, ["read"]);
        assert_eq!(ready.facts[0].label, "Used by");
        assert_eq!(ready.reopen, None);
        let signing = shown(Phase::SigningIn(None), &mcp, false);
        // Reopen browser shows, and works once the page has opened.
        assert_eq!(signing.reopen, Some(false));
        let opened = shown(
            Phase::SigningIn(Some("https://x.example".into())),
            &mcp,
            false,
        );
        assert_eq!(opened.reopen, Some(true));
        assert_eq!(signing.steps[0].label, "Browser opened");
        assert_eq!(signing.steps[0].state, "done");
        assert_eq!(signing.steps[1].state, "now");
        let failed = shown(Phase::CheckFailed("Offline".into()), &mcp, false);
        assert_eq!(failed.status.label, "Needs attention");
        assert_eq!(failed.error.as_deref(), Some("Offline"));
        assert!(failed.steps.is_empty() && failed.facts.is_empty());
    }

    #[test]
    fn an_inbox_names_its_account_and_takes_no_steps_with_a_password() {
        let email: Consent = Consent::Email(
            serde_json::from_value::<EmailConsent>(serde_json::json!({
                "provider": "icloud", "address": "me@icloud.com"}))
            .unwrap(),
        );
        let card = shown(Phase::Ready(None), &email, true);
        assert_eq!(card.icon, "mail");
        assert!(card.steps.is_empty());
        assert_eq!(card.facts[0].label, "Account");
        assert_eq!(card.facts[0].value, "me@icloud.com");
    }
}
