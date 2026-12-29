//! else.bot's desktop-only OS glue for the NSH desktop app
//! (`apps/desktop`): what macOS and Linux offer that the phone has no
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

pub mod appearance;
pub mod clipboard;
#[cfg(target_os = "macos")]
mod dock;
mod picture;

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
    /// The window's title: `ELSE_DESKTOP_TITLE` from the launch settings,
    /// as the GPUI app reads it, else "else.bot".
    pub fn window_title(_cx: &mut ModuleCx) -> String {
        crate::launch::launch_settings()("ELSE_DESKTOP_TITLE").unwrap_or_else(|| "else.bot".into())
    }

    /// The app's version, as the About window shows it.
    pub fn version(_cx: &mut ModuleCx) -> String {
        env!("ELSE_VERSION").to_owned()
    }

    /// Shows the app icon's badge: `label` in the macOS Dock ("3", "99+!",
    /// "!"), `unread` through NSH's `Notifications.setBadge` elsewhere (a
    /// Linux dock's Unity launcher count, which has no `!`). None and 0
    /// clear it.
    pub fn set_dock_badge(label: Option<String>, unread: u32, cx: &mut ModuleCx) {
        #[cfg(target_os = "macos")]
        {
            let _ = unread;
            drop(cx.run_on_main_thread(move || dock::set_label(label.as_deref())));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (label, cx);
            set_badge(unread);
        }
    }

    /// A server icon's picture from an image file's bytes: a 128-pixel
    /// square PNG, cropped around the centre.
    pub async fn square_picture(image: Vec<u8>) -> Result<Vec<u8>, String> {
        blocking(move || picture::square(&image))
            .await
            .map_err(|err| err.to_string())?
    }

    /// The largest image file a server icon's picture is made from, in
    /// bytes; a picker reads no larger one.
    pub fn picture_limit() -> f64 {
        picture::MAX_SOURCE_BYTES as f64
    }

    /// Why a larger image file is refused.
    pub fn picture_too_large() -> String {
        picture::TOO_LARGE.to_owned()
    }

    /// On Linux, draws the app in Omarchy's live palette while Omarchy is
    /// installed, and in the UI and monospaced fonts the GPUI app prefers
    /// when they are installed. Elsewhere it does nothing.
    pub fn follow_linux_appearance(_cx: &mut ModuleCx) {
        #[cfg(target_os = "linux")]
        appearance::live::follow();
    }

    /// On Linux, the files a file manager copied (`text/uri-list` or
    /// GNOME's list), as `file:` URLs in order; empty when the clipboard
    /// holds none, and always elsewhere, where NSH's paste has them.
    pub async fn copied_files() -> Result<Vec<String>, String> {
        #[cfg(target_os = "linux")]
        return match blocking(clipboard::wayland::file_paths).await {
            Ok(Some(Ok(paths))) => Ok(paths.iter().map(|p| clipboard::file_url(p)).collect()),
            Ok(Some(Err(err))) => Err(err),
            Ok(None) => Ok(Vec::new()),
            Err(err) => Err(err.to_string()),
        };
        #[cfg(not(target_os = "linux"))]
        Ok(Vec::new())
    }

    /// Copies the picture at `path` on Linux's Wayland clipboard in its own
    /// format, with a PNG beside it unless it is one. Elsewhere it rejects:
    /// NSH's clipboard copies there.
    pub async fn copy_image_file(path: String) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        return blocking(move || {
            let image = std::fs::read(&path).map_err(|err| err.to_string())?;
            clipboard::wayland::copy_image(image)
        })
        .await
        .map_err(|err| err.to_string())?;
        #[cfg(not(target_os = "linux"))]
        {
            drop(path);
            Err("Only Linux copies through this crate.".to_owned())
        }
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
