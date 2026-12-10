//! Linux's look, as the GPUI app takes it: Omarchy's live palette and a UI
//! font installed on the machine.
//!
//! Omarchy keeps its theme's colors in
//! `~/.local/state/omarchy/current/theme/colors.toml` (or the legacy
//! `~/.config/omarchy/current`). While it is installed, the app is drawn in
//! that palette, mapped onto the app's own tokens, and follows a theme
//! switch within a second; when it goes, the app's theme comes back. The
//! parsing and the mapping are plain functions, tested everywhere; the
//! following and the font lookup run on Linux only.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A `#rrggbb` color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.trim().strip_prefix('#')?;
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
        Some(Self(byte(0)?, byte(2)?, byte(4)?))
    }

    /// `self` moved `amount` (0..=1) of the way toward `other`.
    pub fn mix(self, other: Self, amount: f32) -> Self {
        let at =
            |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;
        Self(
            at(self.0, other.0),
            at(self.1, other.1),
            at(self.2, other.2),
        )
    }

    /// WCAG relative luminance.
    pub fn luminance(self) -> f32 {
        let channel = |c: u8| {
            let c = f32::from(c) / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.0) + 0.7152 * channel(self.1) + 0.0722 * channel(self.2)
    }

    /// WCAG contrast ratio with `other`.
    pub fn contrast(self, other: Self) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

/// An Omarchy theme's palette.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub background: Rgb,
    pub surface: Rgb,
    pub raised: Rgb,
    pub foreground: Rgb,
    pub muted_foreground: Rgb,
    pub border: Rgb,
    pub accent: Rgb,
    pub selection: Rgb,
    pub red: Rgb,
    pub yellow: Rgb,
    pub green: Rgb,
}

/// Where Omarchy's current theme is, when it is installed.
pub fn current(home: &Path) -> Option<PathBuf> {
    let present = |path: &Path| path.symlink_metadata().is_ok();
    let modern = home.join(".local/state/omarchy");
    if present(&modern) {
        return Some(modern.join("current"));
    }
    let legacy = home.join(".config/omarchy/current");
    present(&legacy).then_some(legacy)
}

/// The `key = "value"` pairs of a flat TOML file, which colors.toml is.
fn pairs(text: &str) -> HashMap<&str, &str> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with('#') || line.starts_with('[') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.split_once('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.split_once('\'')))
                .map(|(inside, _)| inside)?;
            Some((key.trim(), value))
        })
        .collect()
}

/// The palette colors.toml describes, or why it cannot be used.
pub fn parse(text: &str) -> Result<Palette, String> {
    let table = pairs(text);
    let color = |keys: &[&str]| -> Result<Option<Rgb>, String> {
        for key in keys {
            if let Some(value) = table.get(key) {
                return Rgb::parse(value)
                    .map(Some)
                    .ok_or_else(|| format!("colors.toml: {key} is not a #rrggbb color"));
            }
        }
        Ok(None)
    };
    let required =
        |keys: &[&str]| color(keys)?.ok_or_else(|| format!("colors.toml has no {}", keys[0]));
    let background = required(&["background"])?;
    let foreground = required(&["foreground"])?;
    let accent = required(&["accent"])?;
    let red = required(&["red", "color1"])?;
    let green = required(&["green", "color2"])?;
    let yellow = required(&["yellow", "color3"])?;
    let border = color(&["muted", "color8"])?.unwrap_or(background.mix(foreground, 0.18));
    let surface = color(&["dark_background"])?.unwrap_or(background.mix(foreground, 0.04));
    let raised = color(&["lighter_background"])?.unwrap_or(background.mix(foreground, 0.07));
    let selection =
        color(&["selection", "selection_background"])?.unwrap_or(background.mix(accent, 0.25));
    let readable = |c: &Rgb| background.contrast(*c) >= 4.5;
    let muted_foreground = color(&["dark_foreground"])?
        .filter(readable)
        .or(Some(foreground.mix(background, 0.3)).filter(readable))
        .unwrap_or(foreground);
    if background.contrast(foreground) < 3.0 {
        return Err("colors.toml: the foreground does not read on the background".to_owned());
    }
    let dark = match table.get("mode") {
        None => background.luminance() < foreground.luminance(),
        Some(&"dark") => true,
        Some(&"light") => false,
        Some(_) => return Err("colors.toml: mode must be \"light\" or \"dark\"".to_owned()),
    };
    Ok(Palette {
        dark,
        background,
        surface,
        raised,
        foreground,
        muted_foreground,
        border,
        accent,
        selection,
        red,
        yellow,
        green,
    })
}

/// The app's color tokens (theme.json's names) in `palette`.
pub fn token_colors(p: &Palette) -> Vec<(&'static str, Rgb)> {
    let on_accent = if p.accent.contrast(p.background) >= p.accent.contrast(p.foreground) {
        p.background
    } else {
        p.foreground
    };
    vec![
        ("background", p.background),
        ("foreground", p.foreground),
        ("card", p.raised),
        ("card-foreground", p.foreground),
        ("popover", p.raised),
        ("popover-foreground", p.foreground),
        ("primary", p.accent),
        ("primary-foreground", on_accent),
        ("primary-hover", p.accent.mix(p.foreground, 0.12)),
        ("secondary", p.raised),
        ("secondary-foreground", p.foreground),
        ("muted", p.raised),
        ("muted-foreground", p.muted_foreground),
        (
            "faint-foreground",
            p.muted_foreground.mix(p.background, 0.3),
        ),
        ("accent", p.selection),
        ("accent-foreground", p.foreground),
        ("hover", p.background.mix(p.foreground, 0.06)),
        ("selected", p.selection),
        ("destructive", p.red),
        ("destructive-foreground", p.background),
        ("warning", p.yellow),
        ("success", p.green),
        ("border", p.border),
        ("input", p.border),
        ("ring", p.accent),
        ("sidebar", p.surface),
        ("rail", p.surface.mix(p.background, 0.5)),
        ("sidebar-foreground", p.foreground),
        ("sidebar-border", p.border),
        ("bubble-owner", p.raised),
        ("star", p.yellow),
    ]
}

/// The UI font the GPUI app prefers on Linux, then a monospaced one: the
/// first of each list that is installed.
pub const UI_FONTS: &[&str] = &[
    "Inter",
    "Noto Sans",
    "Cantarell",
    "Ubuntu",
    "DejaVu Sans",
    "Liberation Sans",
];
pub const MONO_FONTS: &[&str] = &[
    "JetBrains Mono",
    "JetBrainsMono Nerd Font",
    "Geist Mono",
    "Cascadia Mono",
    "CaskaydiaMono Nerd Font",
    "Fira Code",
    "Source Code Pro",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
];

/// The first of `candidates` among the `installed` families.
pub fn first_installed(candidates: &[&str], installed: &[String]) -> Option<String> {
    candidates
        .iter()
        .find(|family| installed.iter().any(|name| name == *family))
        .map(|family| (*family).to_owned())
}

#[cfg(target_os = "linux")]
pub mod live {
    //! Following Omarchy and the font while the app runs (Linux).

    use std::time::{Duration, SystemTime};

    use nsh_core::element::Tokens;
    use nsh_core::element::tokens::{FONT_MONO, FONT_SANS};
    use nsh_core::platform::Appearance;
    use nsh_core::prelude::*;

    use super::*;

    /// What the theme file is now: its real path and when it changed.
    fn stamp(home: &Path) -> Option<(PathBuf, SystemTime)> {
        let file = current(home)?.join("theme/colors.toml");
        let real = std::fs::canonicalize(&file).ok()?;
        let changed = std::fs::metadata(&real).ok()?.modified().ok()?;
        Some((real, changed))
    }

    fn rgb(c: Rgb) -> Hsla {
        nsh_core::prelude::rgb(u32::from(c.0) << 16 | u32::from(c.1) << 8 | u32::from(c.2)).into()
    }

    fn apply(base: &Tokens, palette: Option<&Palette>, fonts: &(Option<String>, Option<String>)) {
        let mut tokens = base.clone();
        if let Some(palette) = palette {
            for (name, color) in token_colors(palette) {
                tokens.set_color(name, AdaptiveColor::new(rgb(color), rgb(color)));
            }
            set_color_scheme(if palette.dark {
                Appearance::Dark
            } else {
                Appearance::Light
            });
        } else {
            set_color_scheme(Appearance::System);
        }
        if let Some(sans) = &fonts.0 {
            tokens.set_font(FONT_SANS, sans.as_str());
        }
        if let Some(mono) = &fonts.1 {
            tokens.set_font(FONT_MONO, mono.as_str());
        }
        set_tokens(tokens);
    }

    /// The font families fontconfig lists.
    fn installed_families() -> Vec<String> {
        std::process::Command::new("fc-list")
            .args([":", "family"])
            .output()
            .ok()
            .map(|out| {
                String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .flat_map(|line| line.split(','))
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Draws the app in Omarchy's palette and the preferred fonts, and
    /// follows a theme switch, while the current owner lives.
    pub fn follow() {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        let base = (*tokens()).clone();
        let families = installed_families();
        let fonts = (
            first_installed(UI_FONTS, &families),
            first_installed(MONO_FONTS, &families),
        );
        let mut seen = None;
        let mut tick = move || {
            let now = stamp(&home);
            if now == seen {
                return;
            }
            let palette = now.as_ref().and_then(|(file, _)| {
                std::fs::read_to_string(file)
                    .map_err(|err| err.to_string())
                    .and_then(|text| parse(&text))
                    .inspect_err(|err| log::warn!("Omarchy theme: {err}"))
                    .ok()
            });
            apply(&base, palette.as_ref(), &fonts);
            seen = now;
        };
        tick();
        let tick = std::cell::RefCell::new(tick);
        set_interval(Duration::from_secs(1), move || (tick.borrow_mut())());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKYO: &str = r##"
accent = "#7aa2f7"
cursor = "#c0caf5"
foreground = "#a9b1d6"
background = "#1a1b26"
selection_background = "#7aa2f7"
color1 = "#f7768e"
color2 = "#9ece6a"
color3 = "#e0af68"
color8 = "#444b6a"
"##;

    #[test]
    fn an_omarchy_theme_reads_as_a_dark_palette() {
        let palette = parse(TOKYO).expect("a palette");
        assert!(palette.dark, "light text on a dark background");
        assert_eq!(palette.accent, Rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(palette.red, Rgb(0xf7, 0x76, 0x8e));
        assert_eq!(palette.border, Rgb(0x44, 0x4b, 0x6a));
        assert_eq!(palette.selection, Rgb(0x7a, 0xa2, 0xf7));
        let tokens = token_colors(&palette);
        let named = |name: &str| {
            tokens
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, c)| c.hex())
        };
        assert_eq!(named("primary").as_deref(), Some("#7aa2f7"));
        assert_eq!(named("primary-foreground").as_deref(), Some("#1a1b26"));
        assert_eq!(named("destructive").as_deref(), Some("#f7768e"));
    }

    #[test]
    fn a_theme_it_cannot_use_says_why() {
        assert_eq!(
            parse("background = \"#000000\"\n"),
            Err("colors.toml has no foreground".to_owned())
        );
        assert_eq!(
            parse(&TOKYO.replace("#a9b1d6", "#1b1c27")),
            Err("colors.toml: the foreground does not read on the background".to_owned())
        );
        assert_eq!(
            parse(&format!("{TOKYO}mode = \"dim\"\n")),
            Err("colors.toml: mode must be \"light\" or \"dark\"".to_owned())
        );
    }

    #[test]
    fn the_modern_theme_folder_wins_over_the_legacy_one() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(current(home.path()), None);
        std::fs::create_dir_all(home.path().join(".config/omarchy/current")).unwrap();
        assert_eq!(
            current(home.path()),
            Some(home.path().join(".config/omarchy/current"))
        );
        std::fs::create_dir_all(home.path().join(".local/state/omarchy")).unwrap();
        assert_eq!(
            current(home.path()),
            Some(home.path().join(".local/state/omarchy/current"))
        );
    }

    #[test]
    fn the_first_installed_font_is_picked() {
        let installed = ["DejaVu Sans".to_owned(), "Noto Sans".to_owned()];
        assert_eq!(
            first_installed(UI_FONTS, &installed).as_deref(),
            Some("Noto Sans")
        );
        assert_eq!(first_installed(MONO_FONTS, &installed), None);
    }
}
