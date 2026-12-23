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
    /// The desktop's title: "Save {description or name}".
    pub heading: String,
    /// The Vault description the field starts from.
    pub description: String,
    /// The website host the field starts from.
    pub website: String,
    /// What "About saving" shows.
    pub about: String,
}

pub(super) fn show(item: &mut AskItem, asked: &SecretRequest, bot: &str) {
    item.kind = "secret".into();
    item.id = asked.id.to_string();
    item.eyebrow = "NEEDS A SECRET".into();
    item.title = asked.name.clone();
    item.secret = Some(SecretCard {
        reason: asked.reason.clone(),
        detail: asked.description.clone().filter(|d| !d.trim().is_empty()),
        site: asked.website.clone(),
        env: asked.env.clone(),
        heading: format!(
            "Save {}",
            asked
                .description
                .as_deref()
                .filter(|d| !d.is_empty())
                .unwrap_or(&asked.name)
        ),
        description: asked.description.clone().unwrap_or_default(),
        website: asked.website.clone().unwrap_or_default(),
        about: format!(
            "Saved in the Vault as {} for every bot on this server, replacing one with the \
             same name. {bot} never sees the values. Paste multi-line values such as private \
             keys whole.",
            asked.name
        ),
    });
}

/// What a secret card saves, checked as the GPUI card checks it: every
/// variable asked for filled within 4096 bytes, and the description and
/// website valid.
fn checked(
    asked: &SecretRequest,
    description: String,
    website: &str,
    values: &BTreeMap<String, String>,
) -> Result<SaveSecret, String> {
    let website = validate_secret_metadata(&description, website)?;
    let env = crate::settings::vault::collect_fields(asked.env.iter().map(|name| {
        (
            name.clone(),
            values.get(name).cloned().unwrap_or_default(),
            false,
        )
    }))?;
    Ok(SaveSecret {
        env,
        description,
        website,
    })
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
        self.submit_secret(asked.id, request, secret)
    }

    /// Saves the secret's values in the server's vault with the Vault
    /// description and website host the owner may have edited.
    pub fn save_secret(
        &self,
        key: AskKey,
        description: String,
        website: String,
        values: BTreeMap<String, String>,
    ) -> Result<(), String> {
        let (Ask::Secret(asked), CardState::Plain { request }) = self.card(key)? else {
            return Err("This card is not a secret request.".into());
        };
        let secret = checked(&asked, description, &website, &values)?;
        self.submit_secret(asked.id, request, Some(secret))
    }

    pub(super) fn submit_secret(
        &self,
        id: uuid::Uuid,
        request: Signal<Request<CardOp>>,
        secret: Option<SaveSecret>,
    ) -> Result<(), String> {
        self.submit_card(request, CardOp::Secret(id, secret), self.bot, move || {
            // Once accepted, the card keeps no copy of the values while it
            // waits for the server's update to remove it.
            request.try_set(Request::Accepted(CardOp::Secret(id, None)));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asked() -> SecretRequest {
        serde_json::from_value(json!({
            "id": uuid::Uuid::nil(), "name": "X_LOGIN", "reason": "To post for you",
            "env": ["USERNAME", "PASSWORD"], "description": "X, @acme", "website": "x.com",
            "status": "pending",
        }))
        .unwrap()
    }

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn the_card_starts_from_what_the_bot_said() {
        let mut item = AskItem::default();
        show(&mut item, &asked(), "Scout");
        let card = item.secret.unwrap();
        assert_eq!(card.heading, "Save X, @acme");
        assert_eq!(card.description, "X, @acme");
        assert_eq!(card.website, "x.com");
        assert!(card.about.contains("Scout never sees the values."));
    }

    #[test]
    fn a_save_takes_every_asked_value_within_its_limit_and_a_valid_host() {
        let asked = asked();
        let saved = checked(
            &asked,
            "Mine".into(),
            "X.com",
            &values(&[("USERNAME", "acme"), ("PASSWORD", "a\nb")]),
        )
        .unwrap();
        assert_eq!(saved.website.as_deref(), Some("x.com"));
        assert_eq!(saved.env["PASSWORD"], "a\nb");
        assert_eq!(
            checked(&asked, String::new(), "", &values(&[("USERNAME", "acme")])).unwrap_err(),
            "Fill in PASSWORD first."
        );
        let long = "a".repeat(4097);
        assert_eq!(
            checked(
                &asked,
                String::new(),
                "",
                &values(&[("USERNAME", "acme"), ("PASSWORD", &long)])
            )
            .unwrap_err(),
            "Keep PASSWORD within 4096 bytes."
        );
        assert_eq!(
            checked(
                &asked,
                String::new(),
                "https://x.com/login",
                &values(&[("USERNAME", "acme"), ("PASSWORD", "pw12")])
            )
            .unwrap_err(),
            "Enter a website host, such as x.com."
        );
    }
}
