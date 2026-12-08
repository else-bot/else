//! The connected server's state, shared with the desktop in `else-native`,
//! plus what only the phone's screens do with it.

use uuid::Uuid;

pub use else_native::session::*;

/// Closes every screen of `bot`: its chat and what was opened from it.
pub fn close_bot_screens(bot: Uuid) {
    let id = bot.to_string();
    super::routes().update(|r| r.0.retain(|route| !route.key.contains(&id)));
    super::sheet::close_if(|key| key.contains(&id));
}
