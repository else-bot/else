//! else.bot's client layer for the NSH apps (iOS and the desktop):
//! the server connection, the saved servers, and the connected server's
//! state as signals, and the logic of every screen. TSX imports it as
//! `else-native`.

mod api;
mod asks;
mod avatar;
mod bots;
mod chat_files;
mod computer;
mod conversation;
mod files;
mod forms;
mod host_disk;
mod ids;
mod layout;
mod links;
mod mentions;
mod pages;
mod pause;
mod room;
mod scopes;
mod screens;
mod server;
mod servers;
mod session;
mod settings;
#[cfg(test)]
mod testing;
mod tsx;

/// What TSX imports from `else-native`.
#[nsh_core::prelude::native_module("else-native")]
fn native(registry: &mut nsh_core::prelude::Registry) {
    registry
        .register::<avatar::BotAvatar>()
        .module::<tsx::Session>()
        .module::<servers::Servers>()
        .module::<room::Chats>()
        .module::<room::Cards>()
        .module::<screens::bot_forms::BotForms>()
        .module::<screens::categories::Categories>()
        .module::<screens::search::Search>()
        .module::<screens::mail::Mail>()
        .module::<screens::waits::Waits>()
        .register::<asks::social::QrCode>()
        .module::<screens::details::Details>()
        .module::<screens::rules::BotRules>()
        .module::<screens::routine::BotRoutines>()
        .module::<screens::bot_model::BotModel>()
        .module::<screens::welcome::WelcomeStep>()
        .module::<pause::ServerPauses>()
        .module::<host_disk::ServerDisks>()
        .module::<links::Links>()
        .module::<pages::Pages>()
        .module::<chat_files::ChatFiles>()
        .module::<settings::email::SettingsEmail>()
        .module::<settings::socials::SettingsSocials>()
        .module::<settings::mcp::SettingsMcp>()
        .module::<settings::skills::SettingsSkills>()
        .module::<settings::vault::SettingsVault>()
        .module::<layout::Layout>()
        .module::<computer::Computer>()
        .register::<computer::ComputerScreen>()
        .module::<settings::providers::ProvidersPane>()
        .module::<settings::usage::UsagePane>()
        .module::<settings::computers::ComputersPane>()
        .module::<settings::backups::BackupsPane>();
}
