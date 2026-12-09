//! else.bot's client layer for the NSH apps (iOS now, the desktop next):
//! the server connection, the saved servers, and the connected server's
//! state as signals, and the logic of every screen. TSX imports it as
//! `else-native`; Rust can use it as a crate.

pub mod api;
pub mod asks;
pub mod avatar;
pub mod bot_forms;
pub mod bots;
pub mod categories;
pub mod conversation;
pub mod files;
pub mod forms;
mod ids;
pub mod mentions;
pub mod room;
pub mod screens;
pub mod server;
pub mod session;
pub mod tsx;

/// What TSX imports from `else-native`.
#[nsh_core::prelude::native_module("else-native")]
fn native(registry: &mut nsh_core::prelude::Registry) {
    registry
        .register::<avatar::BotAvatar>()
        .module::<tsx::Session>()
        .module::<tsx::Chats>()
        .module::<bot_forms::BotForms>()
        .module::<categories::Categories>()
        .module::<screens::search::Search>()
        .module::<screens::mail::Mail>()
        .module::<screens::waits::Waits>()
        .module::<screens::swipe::Swipe>()
        .module::<asks::Asks>()
        .register::<asks::social::QrCode>()
        .module::<screens::Details>()
        .module::<screens::BotModel>();
}
