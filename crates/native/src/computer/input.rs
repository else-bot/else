//! The owner's mouse and keyboard as the guest receives them: X keysyms
//! for keys (NSH's `KeyEvent` spells them as the DOM does), screen pixels
//! for a point in the letterboxed screen, and wheel notches as button 4-7
//! clicks.

use nsh_core::prelude::*;
use xkeysym::Keysym;

/// The keys held besides the one pressed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    /// Command on a Mac, Super elsewhere.
    pub platform: bool,
}

impl Modifiers {
    /// Each modifier's keysym and whether `self` holds it.
    pub fn keys(self) -> [(u32, bool); 4] {
        [
            (Keysym::Control_L.raw(), self.control),
            (Keysym::Shift_L.raw(), self.shift),
            (Keysym::Alt_L.raw(), self.alt),
            (Keysym::Super_L.raw(), self.platform),
        ]
    }
}

/// The keysym the guest receives for `key`, NSH's (the DOM's) name of a
/// key or the character it types; `None` for the modifiers themselves,
/// which [`Modifiers`] sends, and for keys the guest has no keysym for.
pub fn keysym(key: &str, modifiers: Modifiers) -> Option<u32> {
    let named = match key {
        "Backspace" => Keysym::BackSpace,
        "Tab" if modifiers.shift => Keysym::ISO_Left_Tab,
        "Tab" => Keysym::Tab,
        "Enter" => Keysym::Return,
        "Escape" => Keysym::Escape,
        "Delete" => Keysym::Delete,
        "Insert" => Keysym::Insert,
        "Home" => Keysym::Home,
        "End" => Keysym::End,
        "PageUp" => Keysym::Page_Up,
        "PageDown" => Keysym::Page_Down,
        "ArrowLeft" => Keysym::Left,
        "ArrowUp" => Keysym::Up,
        "ArrowRight" => Keysym::Right,
        "ArrowDown" => Keysym::Down,
        " " | "Space" | "Spacebar" => Keysym::space,
        key if key.len() > 1
            && key.starts_with('F')
            && key[1..].parse::<u32>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            Keysym::new(Keysym::F1.raw() + key[1..].parse::<u32>().ok()? - 1)
        }
        _ => {
            let mut chars = key.chars();
            let ch = chars.next()?;
            if chars.next().is_some() || ch.is_control() {
                return None;
            }
            // A shortcut's letter goes as its key, not its shifted case:
            // Ctrl+L is `l`.
            let ch = if modifiers.control || modifiers.platform {
                ch.to_lowercase().next().unwrap_or(ch)
            } else {
                ch
            };
            Keysym::from_char(ch)
        }
    };
    Some(named.raw())
}

/// Whether `key` with `modifiers` pastes in a Linux app: Ctrl+V (with Shift
/// in terminals), Shift+Insert, or the Mac's Cmd+V.
pub fn pastes(key: &str, modifiers: Modifiers) -> bool {
    match key {
        "v" | "V" => modifiers.control || modifiers.platform,
        "Insert" => modifiers.shift && !modifiers.control,
        _ => false,
    }
}

/// What a Mac's Cmd+V sends: the guest pastes with Ctrl+V, and Cmd stays
/// held, so it is pressed again after.
pub fn mac_paste() -> [(u32, bool); 6] {
    let (command, control, v) = (
        Keysym::Super_L.raw(),
        Keysym::Control_L.raw(),
        Keysym::v.raw(),
    );
    [
        (command, false),
        (control, true),
        (v, true),
        (v, false),
        (control, false),
        (command, true),
    ]
}

/// A point `(x, y)` in a screen view of `width` × `height` points.
#[derive(Debug, Clone, Copy, Default, PartialEq, JsObject)]
pub struct At {
    /// The view's width.
    pub width: f64,
    /// The view's height.
    pub height: f64,
    /// From the view's left edge.
    pub x: f64,
    /// From the view's top edge.
    pub y: f64,
}

impl At {
    /// The guest pixel under it, for a `resolution` screen.
    pub fn pixel(self, resolution: (u16, u16)) -> Option<(u16, u16)> {
        screen_point(self.width, self.height, resolution, self.x, self.y)
    }
}

/// The guest pixel under `(x, y)`, a point in a view of `width` × `height`
/// that shows a `resolution` screen letterboxed (object-fit: contain);
/// `None` in the margins or before the screen's size is known.
pub fn screen_point(
    width: f64,
    height: f64,
    resolution: (u16, u16),
    x: f64,
    y: f64,
) -> Option<(u16, u16)> {
    let (screen_w, screen_h) = (f64::from(resolution.0), f64::from(resolution.1));
    if screen_w == 0. || screen_h == 0. || width <= 0. || height <= 0. {
        return None;
    }
    let scale = (width / screen_w).min(height / screen_h);
    let gx = (x - (width - screen_w * scale) / 2.) / scale;
    let gy = (y - (height - screen_h * scale) / 2.) / scale;
    (gx >= 0. && gy >= 0. && gx < screen_w && gy < screen_h).then_some((gx as u16, gy as u16))
}

/// A mouse button's bit in the guest's button mask, by NSH's name.
pub fn button_mask(button: &str) -> u8 {
    match button {
        "left" => 1,
        "middle" => 2,
        "right" => 4,
        _ => 0,
    }
}

/// Wheel movement kept between events, so a touchpad's small deltas add up
/// to whole notches.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Wheel {
    x: f64,
    y: f64,
}

impl Wheel {
    /// The notches `(dx, dy)` moves, at most 8 each way per event: points
    /// count 40 to a notch, lines one.
    pub fn notches(&mut self, dx: f64, dy: f64, lines: bool) -> (i32, i32) {
        let per = if lines { 1. } else { 40. };
        self.x += dx / per;
        self.y += dy / per;
        let nx = self.x.trunc().clamp(-8., 8.);
        let ny = self.y.trunc().clamp(-8., 8.);
        self.x -= nx;
        self.y -= ny;
        (nx as i32, ny as i32)
    }
}

/// The button bits a notch clicks: down, up, right, left.
pub fn notch_mask(vertical: bool, positive: bool) -> u8 {
    match (vertical, positive) {
        (true, true) => 16,
        (true, false) => 8,
        (false, true) => 64,
        (false, false) => 32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers {
        control: false,
        shift: false,
        alt: false,
        platform: false,
    };

    #[test]
    fn keys_map_to_keysyms_for_names_symbols_shortcuts_and_unicode() {
        let ctrl = Modifiers {
            control: true,
            ..NONE
        };
        let shift = Modifiers {
            shift: true,
            ..NONE
        };
        assert_eq!(keysym("l", ctrl), Some(0x6c));
        assert_eq!(
            keysym(
                "L",
                Modifiers {
                    shift: true,
                    ..ctrl
                }
            ),
            Some(0x6c)
        );
        assert_eq!(keysym("A", shift), Some(0x41));
        assert_eq!(keysym("Tab", NONE), Some(0xff09));
        assert_eq!(keysym("Tab", shift), Some(0xfe20));
        assert_eq!(keysym("Enter", NONE), Some(0xff0d));
        assert_eq!(keysym("ArrowLeft", NONE), Some(0xff51));
        assert_eq!(keysym(" ", NONE), Some(0x20));
        assert_eq!(keysym("F12", NONE), Some(0xffc9));
        assert_eq!(keysym("é", NONE), Some(0xe9));
        assert_eq!(keysym("€", NONE), Some(0x20ac));
        assert_eq!(keysym("漢", NONE), Some(0x0100_6f22));
        assert_eq!(keysym("Shift", NONE), None);
        assert_eq!(keysym("Unidentified", NONE), None);
        assert_eq!(keysym("F13", NONE), None);
    }

    #[test]
    fn paste_chords_share_the_clipboard_and_other_chords_do_not() {
        let with = |control, shift, platform| Modifiers {
            control,
            shift,
            alt: false,
            platform,
        };
        for (key, modifiers) in [
            ("v", with(true, false, false)),
            ("V", with(true, true, false)),
            ("v", with(false, false, true)),
            ("Insert", with(false, true, false)),
        ] {
            assert!(pastes(key, modifiers), "{key} {modifiers:?}");
        }
        for (key, modifiers) in [
            ("v", NONE),
            ("V", with(false, true, false)),
            ("c", with(true, false, false)),
            ("Insert", NONE),
            ("Insert", with(true, true, false)),
        ] {
            assert!(!pastes(key, modifiers), "{key} {modifiers:?}");
        }
    }

    #[test]
    fn a_pointer_maps_into_the_letterboxed_screen_and_not_its_margins() {
        // An 800 × 800 view shows a 1280 × 800 screen 500 points tall,
        // with 150-point bars above and below.
        assert_eq!(
            screen_point(800., 800., (1280, 800), 400., 400.),
            Some((640, 400))
        );
        assert_eq!(
            screen_point(800., 800., (1280, 800), 0., 150.),
            Some((0, 0))
        );
        assert_eq!(screen_point(800., 800., (1280, 800), 400., 10.), None);
        assert_eq!(screen_point(800., 800., (1280, 800), 400., 790.), None);
        assert_eq!(screen_point(800., 800., (0, 0), 10., 20.), None);
    }

    #[test]
    fn touchpad_deltas_add_up_to_notches() {
        let mut wheel = Wheel::default();
        assert_eq!(wheel.notches(0., 30., false), (0, 0));
        assert_eq!(wheel.notches(0., 30., false), (0, 1));
        assert_eq!(wheel.notches(-45., 0., false), (-1, 0));
        assert_eq!(wheel.notches(0., 20., true), (0, 8));
        assert_eq!((notch_mask(true, true), notch_mask(false, false)), (16, 32));
    }
}
