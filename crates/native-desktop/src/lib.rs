//! else.bot's desktop-only OS glue for the NSH desktop app
//! (`apps/desktop-nsh`): what macOS and Linux offer that the phone has no
//! use for. Client logic both apps share lives in `else-native`. TSX
//! imports this crate as `else-native-desktop`.
//!
//! - [`launch`]: the installation on this machine, its local server, and
//!   starting that server through its own `bin/elsebot start`.
//! - [`updates`]: the app's, the local server's and a remote server's
//!   updates, each owned by a bounded actor.

use nsh_core::prelude::*;

pub mod launch;
pub mod updates;

/// The desktop app itself.
#[module]
pub struct Desktop;

#[module]
impl Desktop {
    /// The app's version, as the About window shows it.
    pub fn version(_cx: &mut ModuleCx) -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }
}

/// What TSX imports from `else-native-desktop`.
#[native_module("else-native-desktop")]
fn native(registry: &mut Registry) {
    registry.module::<Desktop>();
}
