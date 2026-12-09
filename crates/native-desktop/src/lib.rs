//! else.bot's desktop-only OS glue for the NSH desktop app
//! (`apps/desktop-nsh`): what macOS and Linux offer that the phone has no
//! use for. Client logic both apps share lives in `else-native`. TSX
//! imports this crate as `else-native-desktop`.
//!
//! - [`launch`]: the installation on this machine, its local server, and
//!   starting that server through its own `bin/elsebot start`.
//! - [`local`]: the welcome screen's attempt to connect to or start it.
//! - [`updates`]: the app's, the local server's and a remote server's
//!   updates, each owned by a bounded actor.
//! - [`window_frame`]: the main window's frame on macOS, in the GPUI
//!   app's `desktop.window.json`.
//! - `tsx`: what TSX sees of them (`Local`, `Updates`, `WindowFrame`).

use nsh_core::prelude::*;

pub mod launch;
pub mod local;
mod runtime;
mod tsx;
pub mod updates;
pub mod window_frame;

/// The desktop app itself.
#[module]
pub struct Desktop;

#[module]
impl Desktop {
    /// The app's version, as the About window shows it.
    pub fn version(_cx: &mut ModuleCx) -> String {
        env!("ELSE_VERSION").to_owned()
    }
}

/// What TSX imports from `else-native-desktop`.
#[native_module("else-native-desktop")]
fn native(registry: &mut Registry) {
    registry
        .module::<Desktop>()
        .module::<tsx::Local>()
        .module::<tsx::Updates>()
        .module::<tsx::WindowFrame>();
}
