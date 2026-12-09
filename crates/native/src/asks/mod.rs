//! The skill, social and connection cards: their wording and requests,
//! and what TSX imports for them as
//! `Asks`. Their state lives in the bot's open chat (`crate::room`).

pub mod connection;
pub mod skill;
pub mod social;

use nsh_core::prelude::*;

use crate::ids::{card_key, parse_id};
use crate::room::SkillFiles;
use crate::tsx::SecretValue;

/// The actions of a chat's skill, social and connection cards, by the
/// card's key. The cards themselves come with the chat (`Chats.state`).
#[module]
pub struct Asks;

#[module]
impl Asks {
    /// Picks who may use a skill: `"all"` bots or only this `"bot"`.
    pub fn set_skill_scope(
        bot: String,
        key: String,
        scope: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        crate::room::room(parse_id(&bot, "bot")?)?.set_skill_scope(card_key(&key)?, &scope)
    }

    /// Installs a skill with the keys typed: every one, or none to add them
    /// later. A lost install is sent again as it was. Whether it went:
    /// then clear the fields.
    pub fn install_skill(
        bot: String,
        key: String,
        keys: Vec<SecretValue>,
        _cx: &mut ModuleCx,
    ) -> Result<bool, String> {
        let typed = keys.into_iter().map(|k| (k.name, k.value)).collect();
        crate::room::room(parse_id(&bot, "bot")?)?.install_skill(card_key(&key)?, typed)
    }

    /// Declines a skill.
    pub fn decline_skill(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        crate::room::room(parse_id(&bot, "bot")?)?.decline_skill(card_key(&key)?)
    }

    /// A skill card's files to review, fetched by the server.
    pub async fn skill_files(bot: String, key: String) -> Result<SkillFiles, String> {
        crate::room::room(parse_id(&bot, "bot")?)?
            .skill_files(card_key(&key)?)
            .await
    }

    /// Creates a Telegram or Discord connection with `token`, then finishes
    /// the setup with it. Clear the field.
    pub fn connect_social(
        bot: String,
        key: String,
        token: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        crate::room::room(parse_id(&bot, "bot")?)?.connect_social(card_key(&key)?, token)
    }

    /// Finishes a setup with `connection`: one already connected, or
    /// WhatsApp's once linked.
    pub fn use_connection(
        bot: String,
        key: String,
        connection: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        crate::room::room(parse_id(&bot, "bot")?)?
            .use_connection(card_key(&key)?, parse_id(&connection, "connection")?)
    }

    /// Declines a social setup.
    pub fn decline_social(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        crate::room::room(parse_id(&bot, "bot")?)?.decline_social(card_key(&key)?)
    }

    /// Asks WhatsApp for a new code.
    pub fn new_pairing(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        crate::room::room(parse_id(&bot, "bot")?)?.new_pairing(card_key(&key)?)
    }

    /// Does what a connection card's main button says; `password` is the
    /// app-specific password field's, when it shows. Clear the field.
    pub fn connection_press(
        bot: String,
        key: String,
        password: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        crate::room::room(parse_id(&bot, "bot")?)?.connection_press(card_key(&key)?, password)
    }

    /// Declines a connection card.
    pub fn decline_connection(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        crate::room::room(parse_id(&bot, "bot")?)?.decline_connection(card_key(&key)?)
    }
}
