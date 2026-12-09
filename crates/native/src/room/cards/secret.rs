//! A secret request's card: the values it asks for, saved in the server's
//! vault, or declined. The card keeps no copy of them.

use std::collections::BTreeMap;

use else_client::api::{SaveSecret, validate_secret_metadata};
use else_client::request::Request;
use else_wire::secrets::SecretRequest;
use nsh_core::prelude::*;

use super::{AskItem, CardOp, CardState};
use crate::conversation::{Ask, AskKey};
use crate::room::Room;

/// A secret request's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SecretCard {
    /// Why the bot needs it.
    pub reason: String,
    /// What the bot says the secret is.
    pub detail: Option<String>,
    /// The site it is for.
    pub site: Option<String>,
    /// The variables it asks for, one masked field each.
    pub env: Vec<String>,
}

pub(super) fn show(item: &mut AskItem, asked: &SecretRequest) {
    item.kind = "secret".into();
    item.id = asked.id.to_string();
    item.eyebrow = "NEEDS A SECRET".into();
    item.title = asked.name.clone();
    item.secret = Some(SecretCard {
        reason: asked.reason.clone(),
        detail: asked.description.clone().filter(|d| !d.trim().is_empty()),
        site: asked.website.clone(),
        env: asked.env.clone(),
    });
}

impl Room {
    /// Saves the secret's values in the server's vault, or declines it
    /// (`None`). The card keeps no copy of them.
    pub fn answer_secret(
        &self,
        key: AskKey,
        values: Option<BTreeMap<String, String>>,
    ) -> Result<(), String> {
        let (Ask::Secret(asked), CardState::Plain { request }) = self.card(key)? else {
            return Err("This card is not a secret request.".into());
        };
        // Saved with the description and website the bot gave, as the
        // desktop saves them; the phone does not edit them.
        let description = asked.description.clone().unwrap_or_default();
        let website = asked.website.clone().unwrap_or_default();
        let secret = match values {
            Some(env) => {
                if !asked
                    .env
                    .iter()
                    .all(|name| env.get(name).is_some_and(|v| !v.is_empty()))
                {
                    return Err("Fill in every value first.".into());
                }
                let website = validate_secret_metadata(&description, &website)?;
                Some(SaveSecret {
                    env,
                    description,
                    website,
                })
            }
            None => None,
        };
        let id = asked.id;
        self.submit_card(request, CardOp::Secret(id, secret), self.bot, move || {
            // Once accepted, the card keeps no copy of the values while it
            // waits for the server's update to remove it.
            request.try_set(Request::Accepted(CardOp::Secret(id, None)));
        })
    }
}
