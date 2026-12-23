//! The owner's messages sent from the desktop composer that the server has
//! not confirmed yet, as the GPUI app keeps them: each shows in the
//! transcript at once under the request ID it was frozen with, and stays
//! there until the server confirms it, refuses it or the owner dismisses
//! it. A send whose outcome is unknown is looked up by that ID after a
//! reconnect, and resent under it only when the server has no record of
//! it, so a message is never lost nor posted twice.
//!
//! They are kept per server and bot outside the chat, so a send survives
//! its chat closing and a switch of servers, which cuts its request off:
//! it is looked up when that server is live again. Removing the server from the
//! device forgets them.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use else_client::model::Conversation;
use else_wire::conversation::Sent;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::quotes::Quote;
use crate::api::{ClientError, Message, SendRequest};
use crate::session;

/// The API's code for a message refused because its bot's provider cannot
/// run now, such as a CLI signed out on the server. The server checks the
/// CLI again when the same message is sent again.
pub(super) const PROVIDER_UNAVAILABLE: &str = "provider_unavailable";

/// Where an unconfirmed message stands. Each state has its own data; the
/// transitions are [`Unsent`]'s methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// Its request is on its way.
    Sending,
    /// The request may have reached the server: only a lookup or a resend
    /// under the same ID settles it.
    Unknown { reason: String },
    /// Looking up whether the server has it, after a reconnect.
    Checking { reason: String },
    /// The server refused it.
    Rejected {
        reason: String,
        code: Option<String>,
    },
}

/// How a send failed.
pub(super) enum Failure {
    /// Its outcome is unknown.
    Unknown(String),
    Rejected {
        reason: String,
        code: Option<String>,
    },
}

impl Failure {
    fn of(error: &ClientError) -> Self {
        let reason = session::redact_keys(match error {
            ClientError::Api { message, .. } => message.clone(),
            error => error.to_string(),
        });
        if error.outcome_unknown() {
            Self::Unknown(reason)
        } else {
            Self::Rejected {
                reason,
                code: error.code().map(str::to_owned),
            }
        }
    }
}

/// What a lookup of an unknown send found, short of the message itself.
pub(super) enum Lookup {
    /// The server has no record of it: it was not taken.
    Missing,
    /// The lookup failed too.
    Failed,
}

/// An owner message the server has not confirmed, frozen under one request
/// ID.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unsent {
    pub(crate) request_id: Uuid,
    /// What goes to the server: the owner's words after the quote.
    pub(crate) message: Message,
    /// The owner's own words, which Edit puts back in the composer.
    pub(crate) typed: String,
    /// What it quotes, which Edit puts back too.
    pub(super) quotes: Vec<Quote>,
    pub(crate) sent_at: DateTime<Utc>,
    delivery: Delivery,
}

impl Unsent {
    pub(super) fn new(message: Message, typed: String, quotes: Vec<Quote>) -> Self {
        Self {
            request_id: Uuid::new_v4(),
            message,
            typed,
            quotes,
            sent_at: Utc::now(),
            delivery: Delivery::Sending,
        }
    }

    pub(crate) fn delivery(&self) -> &Delivery {
        &self.delivery
    }

    pub(super) fn request(&self) -> SendRequest {
        self.message.request(self.request_id)
    }

    /// Whether Edit takes it back to the composer: the server refused it.
    pub(crate) fn is_rejected(&self) -> bool {
        matches!(self.delivery, Delivery::Rejected { .. })
    }

    /// Whether Dismiss drops it: only one not on its way or being looked
    /// up. Dropping an unconfirmed one forgets the local copy; if the
    /// server did store it, the conversation shows it.
    pub(crate) fn is_dismissible(&self) -> bool {
        matches!(
            self.delivery,
            Delivery::Unknown { .. } | Delivery::Rejected { .. }
        )
    }

    /// Whether sending again under the same request ID can settle it: its
    /// delivery is unknown, or its provider could not run and may now.
    pub(crate) fn is_retryable(&self) -> bool {
        match &self.delivery {
            Delivery::Unknown { .. } => true,
            Delivery::Rejected { code, .. } => code.as_deref() == Some(PROVIDER_UNAVAILABLE),
            Delivery::Sending | Delivery::Checking { .. } => false,
        }
    }

    /// Its request failed; only a request on its way can.
    pub(super) fn failed(&mut self, failure: Failure) -> bool {
        if self.delivery != Delivery::Sending {
            return false;
        }
        self.delivery = match failure {
            Failure::Unknown(reason) => Delivery::Unknown { reason },
            Failure::Rejected { reason, code } => Delivery::Rejected { reason, code },
        };
        true
    }

    /// Its request or lookup ended without an answer (the connection went):
    /// whether it reached the server is unknown.
    pub(super) fn interrupted(&mut self) -> bool {
        let reason = match &mut self.delivery {
            Delivery::Sending => "The connection dropped before the server answered.".to_owned(),
            Delivery::Checking { reason } => std::mem::take(reason),
            Delivery::Unknown { .. } | Delivery::Rejected { .. } => return false,
        };
        self.delivery = Delivery::Unknown { reason };
        true
    }

    /// Starts looking it up; only an unknown one is, once.
    pub(super) fn begin_check(&mut self) -> bool {
        let Delivery::Unknown { reason } = &mut self.delivery else {
            return false;
        };
        let reason = std::mem::take(reason);
        self.delivery = Delivery::Checking { reason };
        true
    }

    /// What the lookup found: a message the server has not is sent again
    /// under its ID (the request to send); a failed lookup leaves it
    /// unknown.
    pub(super) fn checked(&mut self, lookup: Lookup) -> Option<SendRequest> {
        let Delivery::Checking { reason } = &mut self.delivery else {
            return None;
        };
        match lookup {
            Lookup::Missing => {
                self.delivery = Delivery::Sending;
                Some(self.request())
            }
            Lookup::Failed => {
                let reason = std::mem::take(reason);
                self.delivery = Delivery::Unknown { reason };
                None
            }
        }
    }

    /// Sends it again under its ID, when that can settle it.
    pub(super) fn retry(&mut self) -> Option<SendRequest> {
        if !self.is_retryable() {
            return None;
        }
        self.delivery = Delivery::Sending;
        Some(self.request())
    }
}

/// The conversation a message goes to: a bot of one saved server, since
/// two servers may hold the same bot (a restored backup).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Place {
    origin: String,
    bot: Uuid,
}

impl Place {
    /// `bot`'s conversation on the server in use.
    pub(crate) fn here(bot: Uuid) -> Result<Self, String> {
        let origin = session::current()?.profile.origin.as_str().to_owned();
        Ok(Self { origin, bot })
    }
}

/// Every conversation's unconfirmed messages, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Outbox(HashMap<Place, Vec<Unsent>>);

impl Outbox {
    /// `place`'s unconfirmed messages, oldest first.
    pub(crate) fn of(&self, place: &Place) -> &[Unsent] {
        self.0.get(place).map_or(&[], Vec::as_slice)
    }

    fn find(&mut self, place: &Place, request: Uuid) -> Option<&mut Unsent> {
        self.0
            .get_mut(place)?
            .iter_mut()
            .find(|unsent| unsent.request_id == request)
    }

    /// Takes out `place`'s message `request` when `pick` takes it.
    fn take(
        &mut self,
        place: &Place,
        request: Uuid,
        pick: impl Fn(&Unsent) -> bool,
    ) -> Option<Unsent> {
        let list = self.0.get_mut(place)?;
        let at = list
            .iter()
            .position(|unsent| unsent.request_id == request && pick(unsent))?;
        Some(list.remove(at))
    }
}

pub(crate) fn outbox() -> Signal<Outbox> {
    global::<Outbox>()
}

/// Changes `bot`'s message `request` with `change`; what it returned, none
/// when the message is gone.
fn change<T>(place: &Place, request: Uuid, change: impl FnOnce(&mut Unsent) -> T) -> Option<T> {
    let mut out = None;
    session::try_update(outbox(), |o| {
        out = o.find(place, request).map(change);
    });
    out
}

/// Forgets the unconfirmed messages of the server at `origin`, as its
/// removal from the device does.
pub(crate) fn forget(origin: &str) {
    session::try_update(outbox(), |o| {
        o.0.retain(|place, _| place.origin != origin);
    });
}

/// Whether the server at `origin` has a message it has not confirmed.
pub(crate) fn any_at(origin: &str) -> bool {
    outbox().with_untracked(|o| {
        o.0.iter()
            .any(|(place, unsent)| place.origin == origin && !unsent.is_empty())
    })
}

/// Adds `unsent` to `bot`'s messages and sends it.
pub(super) fn post(bot: Uuid, unsent: Unsent) -> Result<(), String> {
    let place = Place::here(bot)?;
    let client = session::current()?.client.clone();
    let (request_id, request) = (unsent.request_id, unsent.request());
    outbox().update(|o| o.0.entry(place.clone()).or_default().push(unsent));
    submit(client, place, request_id, request);
    Ok(())
}

/// While armed, the request of `bot`'s message `request` has not been
/// answered: dropped so (the connection went, and the held task with it),
/// its outcome is unknown.
struct Unanswered {
    place: Place,
    request: Uuid,
    armed: bool,
}

impl Drop for Unanswered {
    fn drop(&mut self) {
        if self.armed {
            change(&self.place, self.request, Unsent::interrupted);
        }
    }
}

/// Sends `request` for `bot`'s message `request_id`, held by the server
/// rather than the chat, and records how it went.
fn submit(
    client: std::sync::Arc<crate::api::Client>,
    place: Place,
    request_id: Uuid,
    request: SendRequest,
) {
    session::spawn_held(async move {
        let mut unanswered = Unanswered {
            place: place.clone(),
            request: request_id,
            armed: true,
        };
        let result = client.send(place.bot, request).await;
        unanswered.armed = false;
        match result {
            Ok(sent) => accept(&place, request_id, sent),
            Err(error) => {
                change(&place, request_id, |unsent| {
                    unsent.failed(Failure::of(&error))
                });
            }
        }
    });
}

/// The server has `bot`'s message: it joins the chat, when open, and
/// leaves the outbox.
fn accept(place: &Place, request: Uuid, sent: Sent) {
    batch(|| {
        if let Ok(room) = super::room(place.bot) {
            room.insert_sent(sent);
        }
        session::try_update(outbox(), |o| {
            o.take(place, request, |_| true);
        });
    });
}

/// Drops `bot`'s messages its conversation holds already, as when the live
/// update brought one whose answer was lost: they are confirmed.
pub(super) fn prune(bot: Uuid, conversation: &Conversation) {
    let Ok(place) = Place::here(bot) else { return };
    let held = |unsent: &Unsent| conversation.has_request(unsent.request_id);
    if outbox().with_untracked(|o| o.of(&place).iter().any(held)) {
        session::try_update(outbox(), |o| {
            if let Some(list) = o.0.get_mut(&place) {
                list.retain(|unsent| !held(unsent));
            }
        });
    }
}

/// [`resolve`]s every bot of the server in use, as when its live
/// connection is back: a message of a bot whose chat is closed settles too.
pub(crate) fn resolve_all() {
    let Ok(server) = session::current() else {
        return;
    };
    let origin = server.profile.origin.as_str();
    let bots: Vec<Uuid> = outbox().with_untracked(|o| {
        o.0.keys()
            .filter(|place| place.origin == origin)
            .map(|place| place.bot)
            .collect()
    });
    bots.into_iter().for_each(resolve);
}

/// Looks up each of `bot`'s messages whose outcome is unknown, as after a
/// reconnect: one the server has joins the chat, one it has not is sent
/// again under its ID.
pub(super) fn resolve(bot: Uuid) {
    // Its chat closes with the server's link, which may already be gone.
    let (Ok(place), Ok(server)) = (Place::here(bot), session::current()) else {
        return;
    };
    let checking: Vec<Uuid> = {
        let mut started = Vec::new();
        session::try_update(outbox(), |o| {
            for unsent in o.0.get_mut(&place).into_iter().flatten() {
                if unsent.begin_check() {
                    started.push(unsent.request_id);
                }
            }
        });
        started
    };
    for request_id in checking {
        let (client, place) = (server.client.clone(), place.clone());
        session::spawn_held(async move {
            let mut unanswered = Unanswered {
                place: place.clone(),
                request: request_id,
                armed: true,
            };
            let found = client.clone().by_request(place.bot, request_id).await;
            unanswered.armed = false;
            let lookup = match found {
                Ok(Some(sent)) => return accept(&place, request_id, sent),
                Ok(None) => Lookup::Missing,
                Err(_) => Lookup::Failed,
            };
            if let Some(request) = change(&place, request_id, |u| u.checked(lookup)).flatten() {
                submit(client, place, request_id, request);
            }
        });
    }
}

/// Sends `bot`'s message `request_id` again under its ID, when that can
/// settle it; a repeat while it is on its way sends nothing.
pub(super) fn retry(bot: Uuid, request_id: Uuid) -> Result<(), String> {
    let place = Place::here(bot)?;
    let client = session::current()?.client.clone();
    if let Some(request) = change(&place, request_id, Unsent::retry).flatten() {
        submit(client, place, request_id, request);
    }
    Ok(())
}

/// Drops `bot`'s message `request_id`, unless it is on its way or being
/// looked up.
pub(super) fn dismiss(bot: Uuid, request_id: Uuid) {
    let Ok(place) = Place::here(bot) else { return };
    session::try_update(outbox(), |o| {
        o.take(&place, request_id, Unsent::is_dismissible);
    });
}

/// Takes back `bot`'s refused message `request_id`, for the composer.
pub(super) fn take_rejected(bot: Uuid, request_id: Uuid) -> Option<Unsent> {
    let place = Place::here(bot).ok()?;
    let mut taken = None;
    session::try_update(outbox(), |o| {
        taken = o.take(&place, request_id, Unsent::is_rejected);
    });
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(text: &str) -> Message {
        Message {
            text: text.into(),
            files: Vec::new(),
            draft: None,
            answers_notice: None,
            reaction: None,
        }
    }

    fn unsent() -> Unsent {
        Unsent::new(message("hello"), "hello".into(), Vec::new())
    }

    fn uncertain() -> Unsent {
        let mut unsent = unsent();
        assert!(unsent.failed(Failure::Unknown("connection reset".into())));
        unsent
    }

    fn provider_refused(reason: &str) -> Failure {
        Failure::Rejected {
            reason: reason.into(),
            code: Some(PROVIDER_UNAVAILABLE.into()),
        }
    }

    #[test]
    fn a_repeated_retry_resends_the_uncertain_message_once_under_its_id() {
        let mut unsent = uncertain();
        let first = unsent.retry().map(|request| request.request_id);
        assert_eq!(first, Some(unsent.request_id));
        assert!(unsent.retry().is_none(), "a second press while sending");
        assert_eq!(unsent.delivery(), &Delivery::Sending);
    }

    #[test]
    fn overlapping_reconnects_look_the_message_up_once() {
        let mut unsent = uncertain();
        assert!(unsent.begin_check());
        assert!(!unsent.begin_check());
        assert!(unsent.retry().is_none(), "no resend while it is looked up");
        let resent = unsent.checked(Lookup::Missing);
        assert_eq!(resent.map(|r| r.request_id), Some(unsent.request_id));
        assert!(unsent.checked(Lookup::Missing).is_none());
    }

    #[test]
    fn a_failed_lookup_leaves_the_message_unknown_with_its_reason() {
        let mut unsent = uncertain();
        assert!(unsent.begin_check());
        assert!(unsent.checked(Lookup::Failed).is_none());
        assert_eq!(
            unsent.delivery(),
            &Delivery::Unknown {
                reason: "connection reset".into()
            }
        );
        assert!(unsent.retry().is_some());
    }

    #[test]
    fn a_request_cut_off_leaves_the_message_unknown() {
        let mut unsent = unsent();
        assert!(unsent.interrupted());
        assert_eq!(
            unsent.delivery(),
            &Delivery::Unknown {
                reason: "The connection dropped before the server answered.".into()
            }
        );
        // A lookup cut off goes back to unknown with its reason.
        assert!(unsent.begin_check());
        assert!(unsent.interrupted());
        assert!(
            matches!(unsent.delivery(), Delivery::Unknown { reason } if reason.starts_with("The connection"))
        );
        // A settled one is not.
        assert!(!unsent.interrupted());
    }

    #[test]
    fn only_a_settled_failure_is_dismissible() {
        let mut unsent = unsent();
        assert!(!unsent.is_dismissible());
        unsent.failed(Failure::Unknown("paused".into()));
        assert!(unsent.is_dismissible());
        assert!(unsent.begin_check());
        assert!(!unsent.is_dismissible());
        unsent.checked(Lookup::Failed);
        assert!(unsent.is_dismissible());
        unsent.retry();
        assert!(!unsent.is_dismissible());
    }

    #[test]
    fn a_refused_message_is_never_resent_and_only_it_is_edited() {
        let mut unsent = unsent();
        assert!(!unsent.is_rejected());
        assert!(unsent.failed(Failure::Rejected {
            reason: "too long".into(),
            code: None,
        }));
        assert!(unsent.is_rejected());
        assert!(!unsent.begin_check());
        assert!(unsent.retry().is_none());
        assert!(!unsent.failed(Failure::Unknown("late".into())));
        assert!(unsent.is_rejected());
    }

    #[test]
    fn a_message_refused_for_its_provider_retries_once_under_its_id() {
        let mut unsent = unsent();
        unsent.failed(provider_refused(
            "Claude Code is not logged in on the host.",
        ));
        let resent = unsent.retry().map(|request| request.request_id);
        assert_eq!(resent, Some(unsent.request_id));
        assert!(unsent.retry().is_none(), "a second press while sending");
        unsent.failed(provider_refused("Claude Code is still not logged in."));
        assert_eq!(
            unsent.delivery(),
            &Delivery::Rejected {
                reason: "Claude Code is still not logged in.".into(),
                code: Some(PROVIDER_UNAVAILABLE.into()),
            }
        );
        assert!(unsent.retry().is_some());
    }
}
