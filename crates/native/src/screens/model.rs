//! A bot's provider and model: the profile in a few words, reading it with
//! the providers that label it, and what a save whose outcome is unknown
//! finds on the server before it saves again.

use std::sync::Arc;

use else_wire::settings::{
    BotProfile, FAST_TIER, ProfileChoice, ProviderInfo, effort_label, initial_choice, model_label,
};
use uuid::Uuid;

use crate::api::{Client, ClientError};

/// A profile in a few words, such as "Claude Opus 5.5, High".
pub fn summary(providers: &[ProviderInfo], choice: &ProfileChoice) -> String {
    let model = providers
        .iter()
        .find(|p| p.state.id == choice.provider_id)
        .and_then(|p| p.catalog.model(&choice.model))
        .map_or_else(|| model_label(&choice.model), |m| m.label.clone());
    let fast = if choice.service_tier == FAST_TIER {
        ", Fast"
    } else {
        ""
    };
    format!("{model}, {}{fast}", effort_label(&choice.reasoning_effort))
}

/// The providers a bot can pick from and its profile as the server reports
/// it (its own, or the defaults it follows).
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileInfo {
    pub providers: Vec<ProviderInfo>,
    pub saved: Option<BotProfile>,
}

/// Reads a bot's profile and the providers to label it with, together.
pub async fn load_profile(client: Arc<Client>, bot: Uuid) -> Result<ProfileInfo, String> {
    let (caps, saved) = tokio::join!(client.clone().capabilities(), client.bot_profile(bot));
    Ok(ProfileInfo {
        providers: caps.map_err(|err| err.to_string())?.offered(),
        saved: saved.map_err(|err| err.to_string())?,
    })
}

/// What a retry of a save whose outcome is unknown finds on the server
/// before saving again, so it neither repeats a save that landed nor
/// overwrites a change made meanwhile on another device.
pub enum Reconciled {
    /// The earlier save landed.
    Saved(BotProfile),
    /// Someone changed the profile since it was loaded.
    Changed(Option<BotProfile>),
    /// Nothing changed: saving again is safe.
    Unchanged,
    /// The profile could not be read back, so the save stays unconfirmed.
    Unread(String),
}

/// What a save that found the profile changed on another device says.
pub const CHANGED_ELSEWHERE: &str = "The model was changed on another device. This shows it now.";

/// Saves `picked` as the bot's profile. A `retry` of a save whose outcome
/// is unknown reads the profile back first; a read that fails says nothing
/// of the earlier save, so it stays unconfirmed and the next Save reads
/// again instead of writing blind.
pub async fn save(
    client: Arc<Client>,
    bot: Uuid,
    picked: ProfileChoice,
    retry: bool,
    loaded: Option<BotProfile>,
) -> Result<Reconciled, ClientError> {
    if retry {
        match reconcile(&client, bot, &picked, loaded.as_ref()).await {
            Ok(Reconciled::Unchanged) => {}
            Ok(found) => return Ok(found),
            Err(err) => return Ok(Reconciled::Unread(err.to_string())),
        }
    }
    client
        .set_bot_profile(bot, picked)
        .await
        .map(Reconciled::Saved)
}

/// The choice the screen opens on: the bot's profile as the server's
/// catalog applies it now, else the first runnable provider. A provider
/// the server no longer offers opens with nothing picked.
pub fn shown(providers: &[ProviderInfo], saved: Option<&BotProfile>) -> Option<ProfileChoice> {
    let gone = saved.is_some_and(|s| !providers.iter().any(|p| p.state.id == s.choice.provider_id));
    if gone {
        return None;
    }
    initial_choice(providers, saved.map(|s| &s.choice))
}

/// Reads the profile back after a save whose outcome is unknown.
async fn reconcile(
    client: &Arc<Client>,
    bot: Uuid,
    tried: &ProfileChoice,
    loaded: Option<&BotProfile>,
) -> Result<Reconciled, ClientError> {
    let now = client.clone().bot_profile(bot).await?;
    Ok(match now {
        Some(now) if now.own && now.choice == *tried => Reconciled::Saved(now),
        now if now.as_ref().map(|p| (p.own, p.revision)) != loaded.map(|p| (p.own, p.revision)) => {
            Reconciled::Changed(now)
        }
        _ => Reconciled::Unchanged,
    })
}

/// Why a provider cannot be picked, or none when it can.
pub fn unusable(provider: &ProviderInfo) -> Option<String> {
    (!provider.state.cli_available).then(|| {
        provider
            .state
            .cli_unavailable_reason
            .clone()
            .unwrap_or_else(|| "Not set up on the server.".to_owned())
    })
}

/// The footnote over the lists when the bot's provider is gone.
pub fn gone_note(info: &ProfileInfo) -> Option<String> {
    info.saved
        .as_ref()
        .filter(|s| {
            !info
                .providers
                .iter()
                .any(|p| p.state.id == s.choice.provider_id)
        })
        .map(|s| {
            format!(
                "The server no longer offers {}, which this bot uses. Pick another provider.",
                s.choice.provider_id
            )
        })
}

/// The footnote under the lists while the bot follows the defaults.
pub const FOLLOWS_NOTE: &str = "The bot follows the server's defaults until you save a model here.";

/// What a failed save says.
pub fn save_problem(failed: Option<&str>, unconfirmed: Option<&str>) -> Option<String> {
    match (failed, unconfirmed) {
        (_, Some(error)) => Some(format!(
            "{error} It may have saved. Save checks the server before saving again."
        )),
        (Some(error), None) => Some(error.to_owned()),
        (None, None) => None,
    }
}
