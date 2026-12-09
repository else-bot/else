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

pub mod appearance;
pub mod clipboard;
mod dock;
mod notifications;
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
    /// The app's version, as the About window shows it.
    pub fn version(_cx: &mut ModuleCx) -> String {
        env!("ELSE_VERSION").to_owned()
    }

    /// Shows `label` on the app's icon in the macOS Dock ("3", "99+!",
    /// "!"); none clears it. Elsewhere it does nothing.
    pub fn set_dock_badge(label: Option<String>, cx: &mut ModuleCx) {
        drop(cx.run_on_main_thread(move || dock::set_label(label.as_deref())));
    }

    /// Whether this crate posts the system notifications (Linux, over
    /// D-Bus); elsewhere the app uses NSH's `Notifications`.
    pub fn posts_notifications(_cx: &mut ModuleCx) -> bool {
        cfg!(target_os = "linux")
    }

    /// Posts a notification on Linux, replacing the one showing under
    /// `tag`; does nothing elsewhere.
    pub fn notify(tag: String, title: String, body: String, _cx: &mut ModuleCx) {
        #[cfg(target_os = "linux")]
        notifications::show(tag, title, body);
        #[cfg(not(target_os = "linux"))]
        drop((tag, title, body));
    }

    /// Takes down the notification showing under `tag` on Linux.
    pub fn close_notification(tag: String, _cx: &mut ModuleCx) {
        #[cfg(target_os = "linux")]
        notifications::close(tag);
        #[cfg(not(target_os = "linux"))]
        drop(tag);
    }

    /// Resolves with the tag of the next notification the owner clicks on
    /// Linux; never elsewhere. Call it again for the one after.
    pub async fn next_notification_press() -> Option<String> {
        #[cfg(target_os = "linux")]
        return notifications::on_press().await;
        #[cfg(not(target_os = "linux"))]
        std::future::pending().await
    }

    /// A server icon's picture from an image file's bytes: a 128-pixel
    /// square PNG, cropped around the centre.
    pub async fn square_picture(image: Vec<u8>) -> Result<Vec<u8>, String> {
        blocking(move || picture::square(&image))
            .await
            .map_err(|err| err.to_string())?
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
