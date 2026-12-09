//! else.bot's desktop-only OS glue for the NSH desktop app
//! (`apps/desktop-nsh`): what macOS and Linux offer that the phone has no
//! use for. Client logic both apps share lives in `else-native`. TSX
//! imports this crate as `else-native-desktop`.

mod dock;
mod notifications;
mod picture;

use nsh_core::prelude::*;

/// The desktop app itself.
#[module]
pub struct Desktop;

#[module]
impl Desktop {
    /// The app's version, as the About window shows it.
    pub fn version(_cx: &mut ModuleCx) -> String {
        env!("CARGO_PKG_VERSION").to_owned()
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

    /// A server icon's picture from the image file at `path`: a 128-pixel
    /// square PNG, cropped around the centre.
    pub async fn square_picture(path: String) -> Result<Vec<u8>, String> {
        let path = std::path::PathBuf::from(path);
        blocking(move || picture::square(&path))
            .await
            .map_err(|err| err.to_string())?
    }
}

/// What TSX imports from `else-native-desktop`.
#[native_module("else-native-desktop")]
fn native(registry: &mut Registry) {
    registry.module::<Desktop>();
}
