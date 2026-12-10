//! The main window's last frame on macOS, in the GPUI app's
//! `desktop.window.json` beside the desktop profile, so an upgrade opens
//! the window where the old app left it and the other way round.
//!
//! The file names the display by its CoreGraphics UUID and keeps the bounds
//! relative to that display's top left; NSH names displays by its own
//! stable id and places windows in screen coordinates. [`display_uuids`]
//! pairs the two ids for the displays connected now; [`place`] and
//! [`Frame::capture`] convert the bounds.

use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The window's smallest size, as the app's `minSize`.
pub const MIN_WIDTH: f32 = 640.;
pub const MIN_HEIGHT: f32 = 420.;

/// The main window's last frame on one display (the GPUI app's format).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub display: Uuid,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub full_screen: bool,
}

/// A rectangle in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A connected display: its UUID and its area in screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub uuid: Uuid,
    pub bounds: Rect,
}

/// Where to open the window: its windowed bounds in screen coordinates,
/// and whether it goes full screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub bounds: Rect,
    pub full_screen: bool,
}

impl Frame {
    /// The frame of a window with screen `bounds` on `screen`.
    pub fn capture(bounds: Rect, full_screen: bool, screen: Screen) -> Self {
        Self {
            display: screen.uuid,
            x: bounds.x - screen.bounds.x,
            y: bounds.y - screen.bounds.y,
            width: bounds.width,
            height: bounds.height,
            full_screen,
        }
    }
}

/// Where `frame` opens among `screens`: on its display, its size clamped
/// between the window's minimum and the display's, or nowhere when that
/// display is gone or the window would be off it, as the GPUI app does.
pub fn place(frame: Frame, screens: &[Screen]) -> Option<Placement> {
    let screen = screens.iter().find(|screen| screen.uuid == frame.display)?;
    let area = screen.bounds;
    let width = frame.width.clamp(MIN_WIDTH, area.width.max(MIN_WIDTH));
    let height = frame.height.clamp(MIN_HEIGHT, area.height.max(MIN_HEIGHT));
    let finite = [frame.x, frame.y, width, height]
        .iter()
        .all(|v| v.is_finite());
    let visible = frame.x < area.width
        && frame.y < area.height
        && frame.x + width > 0.
        && frame.y + height > 0.;
    if !finite || !visible {
        return None;
    }
    Some(Placement {
        bounds: Rect {
            x: area.x + frame.x,
            y: area.y + frame.y,
            width,
            height,
        },
        full_screen: frame.full_screen,
    })
}

/// The frame saved at `path`, if it reads.
pub fn read(path: &Path) -> Option<Frame> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Saves `frame` at `path`, readable by this user only.
pub fn save(path: &Path, frame: Frame) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    else_client::registry::replace_private(path, &serde_json::to_vec(&frame)?)
}

/// The connected displays' NSH ids (sixteen hex digits, as TSX's
/// `displays()` gives them) with their CoreGraphics UUIDs.
#[cfg(target_os = "macos")]
pub fn display_uuids() -> Vec<(String, Uuid)> {
    macos::displays()
        .into_iter()
        .map(|display| (format!("{:016x}", nsh_id(&display.name())), display.uuid))
        .collect()
}

/// Off macOS the GPUI app keeps no frame.
#[cfg(not(target_os = "macos"))]
pub fn display_uuids() -> Vec<(String, Uuid)> {
    Vec::new()
}

/// NSH's id of a display named `name` (`nsh_core::desktop::DisplayId::from_name`:
/// FNV-1a over its vendor, model and serial or unit number).
#[cfg(any(target_os = "macos", test))]
fn nsh_id(name: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    use uuid::Uuid;

    type DisplayId = u32;

    #[repr(C)]
    struct UuidBytes([u8; 16]);

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGGetActiveDisplayList(max: u32, displays: *mut DisplayId, count: *mut u32) -> i32;
        fn CGDisplayVendorNumber(display: DisplayId) -> u32;
        fn CGDisplayModelNumber(display: DisplayId) -> u32;
        fn CGDisplaySerialNumber(display: DisplayId) -> u32;
        fn CGDisplayUnitNumber(display: DisplayId) -> u32;
        fn CGDisplayCreateUUIDFromDisplayID(display: DisplayId) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFUUIDGetUUIDBytes(uuid: *const c_void) -> UuidBytes;
        fn CFRelease(value: *const c_void);
    }

    pub(super) struct Display {
        id: DisplayId,
        pub(super) uuid: Uuid,
    }

    impl Display {
        /// The name NSH hashes into its display id.
        pub(super) fn name(&self) -> String {
            // SAFETY: plain queries of an active display's id.
            let (vendor, model, serial) = unsafe {
                (
                    CGDisplayVendorNumber(self.id),
                    CGDisplayModelNumber(self.id),
                    CGDisplaySerialNumber(self.id),
                )
            };
            if serial != 0 {
                format!("{vendor:x}:{model:x}:{serial:x}")
            } else {
                // SAFETY: as above.
                let unit = unsafe { CGDisplayUnitNumber(self.id) };
                format!("{vendor:x}:{model:x}:unit{unit}")
            }
        }
    }

    pub(super) fn displays() -> Vec<Display> {
        let mut ids = [0 as DisplayId; 32];
        let mut count = 0u32;
        // SAFETY: the buffer holds `ids.len()` ids and `count` says how
        // many were written.
        let status =
            unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
        if status != 0 {
            return Vec::new();
        }
        ids[..count as usize]
            .iter()
            .filter_map(|&id| {
                // SAFETY: a "Create" function: the UUID is ours to release.
                let uuid = unsafe { CGDisplayCreateUUIDFromDisplayID(id) };
                if uuid.is_null() {
                    return None;
                }
                // SAFETY: `uuid` is a live CFUUID, released once.
                let bytes = unsafe {
                    let bytes = CFUUIDGetUUIDBytes(uuid);
                    CFRelease(uuid);
                    bytes
                };
                Some(Display {
                    id,
                    uuid: Uuid::from_bytes(bytes.0),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: Uuid = Uuid::from_u128(0x6f1d_6a3e_0000_4000_8000_0000_0000_0001);

    fn screen(x: f32, y: f32) -> Screen {
        Screen {
            uuid: DISPLAY,
            bounds: Rect {
                x,
                y,
                width: 1512.,
                height: 982.,
            },
        }
    }

    fn frame(x: f32, y: f32, width: f32, height: f32) -> Frame {
        Frame {
            display: DISPLAY,
            x,
            y,
            width,
            height,
            full_screen: false,
        }
    }

    #[test]
    fn reads_the_gpui_apps_file() {
        let json = r#"{"display":"6f1d6a3e-0000-4000-8000-000000000001","x":120.0,"y":80.0,"width":1100.0,"height":720.0,"full_screen":true}"#;
        let frame: Frame = serde_json::from_str(json).unwrap();
        assert_eq!(
            place(frame, &[screen(-1512., 0.)]),
            Some(Placement {
                bounds: Rect {
                    x: -1392.,
                    y: 80.,
                    width: 1100.,
                    height: 720.
                },
                full_screen: true,
            })
        );
    }

    #[test]
    fn captures_bounds_relative_to_the_display() {
        let bounds = Rect {
            x: 1712.,
            y: 40.,
            width: 900.,
            height: 600.,
        };
        let saved = Frame::capture(bounds, false, screen(1512., 0.));
        assert_eq!(saved, frame(200., 40., 900., 600.));
        assert_eq!(
            serde_json::to_string(&saved).unwrap(),
            r#"{"display":"6f1d6a3e-0000-4000-8000-000000000001","x":200.0,"y":40.0,"width":900.0,"height":600.0,"full_screen":false}"#
        );
    }

    #[test]
    fn clamps_the_size_between_the_minimum_and_the_display() {
        let placed = place(frame(0., 0., 300., 4000.), &[screen(0., 0.)]).unwrap();
        assert_eq!((placed.bounds.width, placed.bounds.height), (640., 982.));
    }

    #[test]
    fn opens_nowhere_on_a_missing_display_or_off_it() {
        let other = Screen {
            uuid: Uuid::from_u128(2),
            ..screen(0., 0.)
        };
        assert_eq!(place(frame(0., 0., 900., 600.), &[other]), None);
        assert_eq!(place(frame(1600., 0., 900., 600.), &[screen(0., 0.)]), None);
        assert_eq!(place(frame(-900., 0., 900., 600.), &[screen(0., 0.)]), None);
    }

    #[test]
    fn hashes_display_names_as_nsh_does() {
        assert_eq!(nsh_id(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(nsh_id("a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn saves_privately_and_reads_back() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config/desktop.window.json");
        save(&path, frame(10., 20., 900., 600.)).unwrap();
        assert_eq!(read(&path), Some(frame(10., 20., 900., 600.)));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
