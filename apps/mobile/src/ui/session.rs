//! The connected server's state, shared with the desktop in `else-native`,
//! plus what only the phone's screens do with it.

use uuid::Uuid;

pub use else_native::session::*;

/// Removes the server in use, its key and its downloaded files from the
/// phone, then opens the next saved server, or the connect screen when
/// none is left.
pub fn disconnect() {
    // The files first: once the server is forgotten nothing would find them.
    let origin = server().profile.origin.as_str().to_owned();
    let _ = std::fs::remove_dir_all(super::files::server_dir(&origin));
    else_native::session::disconnect();
}

/// Closes every screen of `bot`: its chat and what was opened from it.
pub fn close_bot_screens(bot: Uuid) {
    let id = bot.to_string();
    super::routes().update(|r| r.0.retain(|route| !route.key.contains(&id)));
    super::sheet::close_if(|key| key.contains(&id));
}
