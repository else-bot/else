//! The skill, social and connection cards: their wording and requests,
//! shared by the Rust cards and TSX, and what TSX imports for them as
//! `Asks`. Their state lives in the bot's open chat (`crate::room`).

pub mod connection;
pub mod skill;
pub mod social;

use nsh_core::prelude::*;
use uuid::Uuid;

use crate::room::{self, SkillFiles};
use crate::tsx::SecretValue;

fn id(id: &str, what: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id).map_err(|_| format!("{id} is not a {what} id."))
}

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
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        room::set_skill_scope(id(&bot, "bot")?, &key, &scope)
    }

    /// Installs a skill with the keys typed: every one, or none to add them
    /// later. A lost install is sent again as it was. Whether it went:
    /// then clear the fields.
    pub fn install_skill(
        bot: String,
        key: String,
        keys: Vec<SecretValue>,
        cx: &mut ModuleCx,
    ) -> Result<bool, String> {
        let _ = cx;
        let typed = keys.into_iter().map(|k| (k.name, k.value)).collect();
        room::install_skill(id(&bot, "bot")?, &key, typed)
    }

    /// Declines a skill.
    pub fn decline_skill(bot: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        room::decline_skill(id(&bot, "bot")?, &key)
    }

    /// A skill card's files to review, fetched by the server.
    pub async fn skill_files(bot: String, key: String) -> Result<SkillFiles, String> {
        room::skill_files(id(&bot, "bot")?, key).await
    }

    /// Creates a Telegram or Discord connection with `token`, then finishes
    /// the setup with it. Clear the field.
    pub fn connect_social(
        bot: String,
        key: String,
        token: String,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        room::connect_social(id(&bot, "bot")?, &key, token)
    }

    /// Finishes a setup with `connection`: one already connected, or
    /// WhatsApp's once linked.
    pub fn use_connection(
        bot: String,
        key: String,
        connection: String,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        room::use_connection(id(&bot, "bot")?, &key, id(&connection, "connection")?)
    }

    /// Declines a social setup.
    pub fn decline_social(bot: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        room::decline_social(id(&bot, "bot")?, &key)
    }

    /// Asks WhatsApp for a new code.
    pub fn new_pairing(bot: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        room::new_pairing(id(&bot, "bot")?, &key)
    }

    /// Does what a connection card's main button says; `password` is the
    /// app-specific password field's, when it shows. Clear the field.
    pub fn connection_press(
        bot: String,
        key: String,
        password: String,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        room::connection_press(id(&bot, "bot")?, &key, password)
    }

    /// Declines a connection card.
    pub fn decline_connection(bot: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        room::decline_connection(id(&bot, "bot")?, &key)
    }
}
