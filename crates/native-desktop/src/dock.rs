//! The app icon's badge in the macOS Dock and Cmd+Tab switcher. NSH's
//! `Notifications.setBadge` takes only a count, while the desktop shows
//! `!` beside it when something waits on the owner, so the label is set on
//! the Dock tile directly. Elsewhere there is no badge.

/// Shows `label` on the app's icon; `None` clears it. Runs on the main
/// thread.
#[cfg(target_os = "macos")]
pub fn set_label(label: Option<&str>) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let label = label.map(NSString::from_str);
    NSApplication::sharedApplication(main)
        .dockTile()
        .setBadgeLabel(label.as_deref());
}

#[cfg(not(target_os = "macos"))]
pub fn set_label(_: Option<&str>) {}
