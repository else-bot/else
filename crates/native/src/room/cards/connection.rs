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
}

pub(super) fn show(item: &mut AskItem, question: &Question, state: &ConnectionState) {
    let phase = state.phase.get();
    let copy = connection::copy(&state.flow);
    let takes_password = state.flow.takes_password();
    let note = phase.note(&copy);
    item.kind = "connection".into();
    item.id = question.id.to_string();
    item.eyebrow = "CONNECT AN ACCOUNT".into();
    item.title = question.title.clone();
    item.connection = Some(ConnectionCard {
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
    });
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
                phase.set(Phase::SigningIn);
                session::spawn_held(async move {
                    let exchanging = move || {
                        phase.try_set(Phase::Exchanging);
                    };
                    let confirming = move || {
                        phase.try_set(Phase::Confirming);
                    };
                    phase.try_set(connection::sign_in(&flow, exchanging, confirming).await);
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
