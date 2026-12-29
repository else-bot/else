//! A saved server's picture in the server rail, as the GPUI desktop app
//! draws and stores it. Every server gets one generated from its name:
//! letters on a gradient whose colour and faint pattern come from a hash of
//! the name, or a laptop for this computer's server. The owner may pick
//! letters, a colour, a pattern, an emoji or a picture instead. The server
//! keeps the choice for every desktop; each desktop caches it beside the
//! registry in `desktop.icons.json`, pictures in `desktop.<id>.icon.png`
//! (the GPUI app's files, so an upgrade keeps them), and a server too old
//! to keep one uses only the cache.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use else_client::registry::{ProfileStore, ServerId, read_private_limited, replace_private};
use else_wire::settings::{LetterStyle, Shared, Stored};

/// The side of a stored picture: twice the largest size the rail draws.
pub const PICTURE_SIDE: u32 = 128;
const MAX_ICONS_BYTES: u64 = 64 * 1024;
const MAX_PICTURE_BYTES: u64 = 1024 * 1024;
const MAX_LETTERS: usize = 2;
const MAX_EMOJI_BYTES: usize = 32;

/// The colours the editor offers besides the one from the name.
pub const HUES: [u16; 12] = [0, 22, 40, 95, 145, 170, 195, 215, 235, 265, 295, 330];

/// The emoji the editor offers.
pub const EMOJI: [&str; 32] = [
    "🚀", "🛰️", "🏠", "🧪", "🔬", "🍓", "🐙", "🦊", "🐝", "🌊", "🔥", "⚡", "🌙", "⭐", "🍀", "🌵",
    "🎯", "🎛️", "🧠", "🤖", "💼", "📈", "🛠️", "🧰", "🗄️", "🖥️", "💻", "🎮", "🎨", "🏔️", "🌐", "🔒",
];

/// What a server's icon is drawn from.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ServerIcon {
    /// A laptop for this computer's server, gradient initials for the rest.
    /// It follows renames.
    #[default]
    Default,
    /// `None` fields follow the name.
    Letters {
        style: LetterStyle,
        letters: Option<String>,
        hue: Option<u16>,
    },
    Pattern {
        hue: Option<u16>,
    },
    Emoji {
        emoji: String,
        hue: Option<u16>,
    },
    /// A 128-pixel square PNG.
    Picture(Vec<u8>),
}

/// Up to two letters without control characters, or `None` for blank.
pub fn letters(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let valid = !trimmed.is_empty()
        && trimmed.chars().count() <= MAX_LETTERS
        && !trimmed.chars().any(char::is_control);
    valid.then(|| trimmed.to_owned())
}

impl From<&ServerIcon> for Stored {
    fn from(icon: &ServerIcon) -> Self {
        match icon.clone() {
            ServerIcon::Default => Self::Default {},
            ServerIcon::Letters {
                style,
                letters,
                hue,
            } => Self::Letters {
                style,
                letters,
                hue,
            },
            ServerIcon::Pattern { hue } => Self::Pattern { hue },
            ServerIcon::Emoji { emoji, hue } => Self::Emoji { emoji, hue },
            ServerIcon::Picture(_) => Self::Picture { digest: None },
        }
    }
}

/// The icon this entry describes, or `None` when it is invalid or its
/// picture is gone.
pub fn cached_icon(
    stored: Stored,
    picture: impl FnOnce() -> Option<Vec<u8>>,
) -> Option<ServerIcon> {
    let hue_ok = |hue: Option<u16>| hue.is_none_or(|hue| hue < 360);
    match stored {
        Stored::Letters {
            style,
            letters: chosen,
            hue,
        } if style != LetterStyle::Unknown
            && hue_ok(hue)
            && chosen.as_deref().is_none_or(|l| letters(l).is_some()) =>
        {
            Some(ServerIcon::Letters {
                style,
                letters: chosen,
                hue,
            })
        }
        Stored::Pattern { hue } if hue_ok(hue) => Some(ServerIcon::Pattern { hue }),
        Stored::Emoji { emoji, hue }
            if hue_ok(hue)
                && !emoji.is_empty()
                && emoji.len() <= MAX_EMOJI_BYTES
                && !emoji.chars().any(char::is_control) =>
        {
            Some(ServerIcon::Emoji { emoji, hue })
        }
        Stored::Default {} => Some(ServerIcon::Default),
        Stored::Picture { .. } => picture().map(ServerIcon::Picture),
        _ => None,
    }
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const PNG_END: &[u8] = b"\0\0\0\0IEND\xae\x42\x60\x82";

/// Whether `bytes` is a whole PNG of the stored picture's size, read from
/// its header and its end marker.
pub fn is_picture(bytes: &[u8]) -> bool {
    let side = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    bytes.len() as u64 <= MAX_PICTURE_BYTES
        && bytes.starts_with(PNG_SIGNATURE)
        && bytes.get(12..16) == Some(b"IHDR")
        && side(16) == Some(PICTURE_SIDE)
        && side(20) == Some(PICTURE_SIDE)
        && bytes.ends_with(PNG_END)
}

fn read_picture(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_PICTURE_BYTES {
        return None;
    }
    std::fs::read(path).ok().filter(|bytes| is_picture(bytes))
}

/// The icons the owner chose, by server. A server without one shows
/// [`ServerIcon::Default`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icons {
    chosen: HashMap<ServerId, ServerIcon>,
}

static DEFAULT: ServerIcon = ServerIcon::Default;

impl Icons {
    /// Entries that are invalid or whose picture is missing fall back to
    /// the default; an unreadable file is an error.
    pub fn load(store: &ProfileStore) -> Result<Self, String> {
        let path = store.server_icons_path();
        let Some(text) = read_private_limited(&path, MAX_ICONS_BYTES)? else {
            return Ok(Self::default());
        };
        let stored: BTreeMap<ServerId, serde_json::Value> =
            serde_json::from_str(&text).map_err(|err| {
                format!(
                    "The server icons in {} are not valid: {err}",
                    path.display()
                )
            })?;
        let chosen = stored
            .into_iter()
            .filter_map(|(id, value)| {
                let picture = store.server_picture_path(id);
                let stored = serde_json::from_value::<Stored>(value).ok()?;
                let icon = cached_icon(stored, || read_picture(&picture))?;
                Some((id, icon))
            })
            .collect();
        Ok(Self { chosen })
    }

    pub fn get(&self, id: ServerId) -> &ServerIcon {
        self.chosen.get(&id).unwrap_or(&DEFAULT)
    }

    /// Saves `icon` for `id`: its picture first, then the list, so the list
    /// never names a picture that wasn't written.
    pub fn set(
        &mut self,
        store: &ProfileStore,
        id: ServerId,
        icon: ServerIcon,
    ) -> Result<(), String> {
        let picture = store.server_picture_path(id);
        let fail = |err: std::io::Error| format!("Cannot save the server icon: {err}");
        if let ServerIcon::Picture(bytes) = &icon {
            if !is_picture(bytes) {
                return Err("The picture must be a 128-pixel square PNG.".into());
            }
            replace_private(&picture, bytes).map_err(fail)?;
        }
        let mut chosen = self.chosen.clone();
        match icon {
            ServerIcon::Default => chosen.remove(&id),
            icon => chosen.insert(id, icon),
        };
        Self::write(store, &chosen)?;
        let keeps_picture = matches!(chosen.get(&id), Some(ServerIcon::Picture(_)));
        self.chosen = chosen;
        if keeps_picture {
            return Ok(());
        }
        // The list no longer names the picture, so a leftover file is only
        // clutter; report it without undoing the saved choice.
        remove_if_present(&picture).map_err(fail)
    }

    /// Drops a removed server's icon and picture.
    pub fn forget(&mut self, store: &ProfileStore, id: ServerId) -> Result<(), String> {
        if self.chosen.contains_key(&id) {
            self.set(store, id, ServerIcon::Default)?;
        }
        Ok(())
    }

    fn write(store: &ProfileStore, chosen: &HashMap<ServerId, ServerIcon>) -> Result<(), String> {
        let stored: BTreeMap<ServerId, Stored> = chosen
            .iter()
            .filter(|(_, icon)| **icon != ServerIcon::Default)
            .map(|(id, icon)| (*id, Stored::from(icon)))
            .collect();
        let json = serde_json::to_vec_pretty(&stored).expect("icons serialize");
        replace_private(&store.server_icons_path(), &[&json[..], b"\n"].concat())
            .map_err(|err| format!("Cannot save the server icons: {err}"))
    }
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// The lowercase hex SHA-256 the server names a picture by.
pub use else_client::api::picture_digest as digest;

/// What a desktop does with the icon a saved server reports.
#[derive(Debug, PartialEq)]
pub enum Sync {
    Keep,
    Adopt(ServerIcon),
    /// Download the server's picture with this digest.
    Fetch(String),
    /// Offer this desktop's icon to a server nobody gave one yet.
    Carry,
}

impl Sync {
    pub fn of(cached: &ServerIcon, shared: &Shared) -> Self {
        let Shared::Set(stored) = shared else {
            return match (shared, cached) {
                (Shared::Unset, icon) if *icon != ServerIcon::Default => Self::Carry,
                _ => Self::Keep,
            };
        };
        match (stored, cached) {
            (Stored::Picture { digest: Some(want) }, ServerIcon::Picture(have))
                if *want == digest(have) =>
            {
                Self::Keep
            }
            (Stored::Picture { digest: Some(want) }, _) => Self::Fetch(want.clone()),
            (Stored::Picture { digest: None }, _) => Self::Keep,
            (stored, cached) if Stored::from(cached) == *stored => Self::Keep,
            (stored, _) => cached_icon(stored.clone(), || None).map_or(Self::Keep, Self::Adopt),
        }
    }
}

fn fnv(text: &str, salt: u32) -> u32 {
    text.to_lowercase()
        .bytes()
        .fold(0x811c_9dc5 ^ salt, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        })
}

/// The hue a name's generated icon uses.
pub fn name_hue(name: &str) -> u16 {
    (fnv(name, 0) % 360) as u16
}

/// The first letters of the first two words, or the first letter of one.
pub fn initials(name: &str) -> String {
    let mut words = name
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '.'))
        .filter_map(|word| word.chars().next());
    let first = words.next().unwrap_or('?');
    if !first.is_alphanumeric() {
        return first.to_string();
    }
    first
        .to_uppercase()
        .chain(words.next().into_iter().flat_map(char::to_uppercase))
        .collect()
}

/// A five by five grid, mirrored left to right, drawn from the name.
pub fn pattern(name: &str) -> [[bool; 5]; 5] {
    let bits = fnv(name, 0x9e37_79b9);
    std::array::from_fn(|row| {
        std::array::from_fn(|col| {
            let col = col.min(4 - col);
            bits >> (row * 3 + col) & 1 == 1
        })
    })
}

/// `hsla` as a CSS hex colour (`#rrggbbaa`, or `#rrggbb` when opaque).
pub fn hsla(hue: u16, saturation: f32, lightness: f32, alpha: f32) -> String {
    let h = f32::from(hue % 360) / 60.;
    let c = (1. - (2. * lightness - 1.).abs()) * saturation;
    let x = c * (1. - (h % 2. - 1.).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = lightness - c / 2.;
    let byte = |v: f32| ((v + m).clamp(0., 1.) * 255.).round() as u8;
    let alpha = (alpha.clamp(0., 1.) * 255.).round() as u8;
    if alpha == 255 {
        format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
    } else {
        format!("#{:02x}{:02x}{:02x}{alpha:02x}", byte(r), byte(g), byte(b))
    }
}

/// How the rail draws an icon: what TSX lays out, its colours already
/// worked out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    /// `"device"`, `"letters"`, `"pattern"`, `"emoji"` or `"picture"`.
    pub kind: &'static str,
    /// The letters or the emoji; empty otherwise.
    pub text: String,
    /// The tile's fill.
    pub background: Option<String>,
    /// A gradient drawn over the fill (`linear-gradient(...)`).
    pub gradient: Option<String>,
    /// The text's colour.
    pub foreground: Option<String>,
    /// A border's colour (the monogram's).
    pub border: Option<String>,
    /// The pattern's cells' colour, when the grid shows.
    pub cell: Option<String>,
    /// The pattern, row by row, when it shows.
    pub grid: Vec<bool>,
    /// The picture's file, for a picture.
    pub picture: Option<PathBuf>,
}

impl Face {
    /// How `icon` of the server called `name` looks. `device` is this
    /// computer's server; `picture` is where its picture is cached.
    pub fn of(icon: &ServerIcon, name: &str, device: bool, picture: PathBuf) -> Self {
        let auto_hue = |hue: Option<u16>| hue.unwrap_or_else(|| name_hue(name));
        let grid = || pattern(name).iter().flatten().copied().collect();
        match icon {
            ServerIcon::Default if device => Self {
                kind: "device",
                ..Self::default()
            },
            ServerIcon::Default
            | ServerIcon::Letters {
                style: LetterStyle::Gradient | LetterStyle::Unknown,
                ..
            } => {
                let (text, hue) = match icon {
                    ServerIcon::Letters { letters, hue, .. } => (
                        letters.clone().unwrap_or_else(|| initials(name)),
                        auto_hue(*hue),
                    ),
                    _ => (initials(name), name_hue(name)),
                };
                Self {
                    kind: "letters",
                    text,
                    background: Some(hsla(hue, 0.68, 0.58, 1.)),
                    gradient: Some(format!(
                        "linear-gradient(140deg, {}, {})",
                        hsla(hue, 0.68, 0.58, 1.),
                        hsla(hue + 32, 0.62, 0.40, 1.)
                    )),
                    foreground: Some("#ffffff".into()),
                    cell: Some("#ffffff1a".into()),
                    grid: grid(),
                    ..Self::default()
                }
            }
            ServerIcon::Letters {
                style: LetterStyle::Monogram,
                letters,
                hue,
            } => {
                let hue = auto_hue(*hue);
                Self {
                    kind: "letters",
                    text: letters.clone().unwrap_or_else(|| initials(name)),
                    background: Some(hsla(hue, 0.25, 0.16, 1.)),
                    border: Some(hsla(hue, 0.70, 0.60, 0.55)),
                    foreground: Some(hsla(hue, 0.85, 0.75, 1.)),
                    ..Self::default()
                }
            }
            ServerIcon::Pattern { hue } => {
                let hue = auto_hue(*hue);
                Self {
                    kind: "pattern",
                    background: Some(hsla(hue, 0.45, 0.30, 1.)),
                    cell: Some(hsla(hue, 0.80, 0.82, 0.9)),
                    grid: grid(),
                    ..Self::default()
                }
            }
            ServerIcon::Emoji { emoji, hue } => Self {
                kind: "emoji",
                text: emoji.clone(),
                background: Some(hsla(auto_hue(*hue), 0.30, 0.24, 1.)),
                ..Self::default()
            },
            ServerIcon::Picture(_) => Self {
                kind: "picture",
                picture: Some(picture),
                ..Self::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// A whole PNG header and end of `side` pixels square; enough for
    /// [`is_picture`], which reads no pixels.
    fn png(side: u32) -> Vec<u8> {
        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&side.to_be_bytes());
        bytes.extend_from_slice(&side.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(PNG_END);
        bytes
    }

    #[test]
    fn generated_icons_come_from_the_name() {
        assert_eq!(initials("Proliquid"), "P");
        assert_eq!(initials("Home Lab"), "HL");
        assert_eq!(initials("raspberry-pi"), "RP");
        assert_eq!(initials("else.proliquid.xyz"), "EP");
        assert_eq!(initials("  acme  research  cluster"), "AR");
        assert_eq!(initials("🚀 Launch"), "🚀");
        assert_eq!(initials(""), "?");
        assert_eq!(name_hue("Staging"), name_hue("staging"), "case-blind");
        assert_ne!(name_hue("Staging"), name_hue("Production"));
        for name in ["Staging", "Home Lab", "x"] {
            let grid = pattern(name);
            assert!(grid.iter().all(|row| row[0] == row[4] && row[1] == row[3]));
        }
    }

    #[test]
    fn colours_are_css_hex() {
        assert_eq!(hsla(0, 1., 0.5, 1.), "#ff0000");
        assert_eq!(hsla(120, 1., 0.5, 1.), "#00ff00");
        assert_eq!(hsla(240, 1., 0.25, 1.), "#000080");
        assert_eq!(hsla(0, 0., 1., 0.1), "#ffffff1a");
    }

    #[test]
    fn this_computers_server_shows_a_laptop_and_others_their_initials() {
        let path = PathBuf::from("/p.png");
        assert_eq!(
            Face::of(&ServerIcon::Default, "Home Lab", true, path.clone()).kind,
            "device"
        );
        let face = Face::of(&ServerIcon::Default, "Home Lab", false, path.clone());
        assert_eq!((face.kind, face.text.as_str()), ("letters", "HL"));
        assert_eq!(face.grid.len(), 25);
        let emoji = Face::of(
            &ServerIcon::Emoji {
                emoji: "🐙".into(),
                hue: Some(0),
            },
            "Home Lab",
            true,
            path.clone(),
        );
        assert_eq!(emoji.text, "🐙");
        assert_eq!(emoji.background.as_deref(), Some("#502b2b"));
        let picture = Face::of(&ServerIcon::Picture(png(128)), "x", false, path.clone());
        assert_eq!(picture.picture, Some(path));
    }

    #[test]
    fn letters_are_one_or_two_visible_characters() {
        assert_eq!(letters(" ab "), Some("ab".into()));
        assert_eq!(letters("é"), Some("é".into()));
        assert_eq!(letters("   "), None);
        assert_eq!(letters("abc"), None);
        assert_eq!(letters("a\u{7}"), None);
    }

    #[test]
    fn a_desktop_follows_the_server_and_offers_its_own_icon_only_to_a_server_without_one() {
        let bytes = png(PICTURE_SIDE);
        let picture = ServerIcon::Picture(bytes.clone());
        let shared_picture = Shared::Set(Stored::Picture {
            digest: Some(digest(&bytes)),
        });
        let pattern = ServerIcon::Pattern { hue: Some(145) };
        let shared_pattern = Shared::Set(Stored::Pattern { hue: Some(145) });
        let default = Shared::Set(Stored::Default {});
        let cases = [
            (&pattern, &Shared::Unsupported, Sync::Keep),
            (&pattern, &Shared::Unset, Sync::Carry),
            (&picture, &Shared::Unset, Sync::Carry),
            (&ServerIcon::Default, &Shared::Unset, Sync::Keep),
            (&pattern, &shared_pattern, Sync::Keep),
            (
                &ServerIcon::Default,
                &shared_pattern,
                Sync::Adopt(pattern.clone()),
            ),
            (&picture, &shared_pattern, Sync::Adopt(pattern.clone())),
            (&pattern, &default, Sync::Adopt(ServerIcon::Default)),
            (&ServerIcon::Default, &default, Sync::Keep),
            (&picture, &shared_picture, Sync::Keep),
            (&pattern, &shared_picture, Sync::Fetch(digest(&bytes))),
            (
                &ServerIcon::Default,
                &Shared::Set(Stored::Pattern { hue: Some(400) }),
                Sync::Keep,
            ),
        ];
        for (cached, shared, expected) in cases {
            assert_eq!(Sync::of(cached, shared), expected, "{cached:?} {shared:?}");
        }
    }

    fn store() -> (tempfile::TempDir, ProfileStore) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        (dir, store)
    }

    #[test]
    fn chosen_icons_and_pictures_survive_a_reload_and_are_cleaned_up() {
        let (_dir, store) = store();
        let (a, b, c) = (ServerId::new_v4(), ServerId::new_v4(), ServerId::new_v4());
        let mut icons = Icons::load(&store).unwrap();
        assert_eq!(icons.get(a), &ServerIcon::Default);
        let emoji = ServerIcon::Emoji {
            emoji: "🐙".into(),
            hue: Some(195),
        };
        icons.set(&store, a, emoji.clone()).unwrap();
        icons
            .set(&store, b, ServerIcon::Picture(png(PICTURE_SIDE)))
            .unwrap();
        icons
            .set(
                &store,
                c,
                ServerIcon::Letters {
                    style: LetterStyle::Monogram,
                    letters: Some("Q".into()),
                    hue: None,
                },
            )
            .unwrap();
        // Rejected: a picture of the wrong size changes nothing.
        assert_eq!(
            icons.set(&store, a, ServerIcon::Picture(png(64))),
            Err("The picture must be a 128-pixel square PNG.".into())
        );
        let reloaded = Icons::load(&store).unwrap();
        assert_eq!(reloaded.get(a), &emoji);
        assert_eq!(reloaded.get(b), &ServerIcon::Picture(png(PICTURE_SIDE)));
        assert!(matches!(
            reloaded.get(c),
            ServerIcon::Letters { letters: Some(l), .. } if l == "Q"
        ));
        icons
            .set(&store, b, ServerIcon::Pattern { hue: None })
            .unwrap();
        assert!(
            !store.server_picture_path(b).exists(),
            "old picture removed"
        );
        icons.forget(&store, a).unwrap();
        let reloaded = Icons::load(&store).unwrap();
        assert_eq!(reloaded.get(a), &ServerIcon::Default);
        assert_eq!(reloaded.get(b), &ServerIcon::Pattern { hue: None });
    }

    #[test]
    fn invalid_entries_and_missing_pictures_fall_back_to_the_default() {
        let (_dir, store) = store();
        let [good, bad_hue, too_long, gone, truncated, oversized] =
            std::array::from_fn(|_| ServerId::new_v4());
        let whole = png(PICTURE_SIDE);
        replace_private(
            &store.server_picture_path(truncated),
            &whole[..whole.len() - 4],
        )
        .unwrap();
        replace_private(&store.server_picture_path(oversized), &png(4096)).unwrap();
        let json = format!(
            r#"{{"{good}": {{"kind": "pattern", "hue": 145}},
                "{bad_hue}": {{"kind": "pattern", "hue": 400}},
                "{too_long}": {{"kind": "letters", "style": "gradient", "letters": "abc"}},
                "{gone}": {{"kind": "picture"}},
                "{truncated}": {{"kind": "picture"}},
                "{oversized}": {{"kind": "picture"}}}}"#
        );
        replace_private(&store.server_icons_path(), json.as_bytes()).unwrap();
        let icons = Icons::load(&store).unwrap();
        assert_eq!(icons.get(good), &ServerIcon::Pattern { hue: Some(145) });
        for id in [bad_hue, too_long, gone, truncated, oversized] {
            assert_eq!(icons.get(id), &ServerIcon::Default);
        }
        replace_private(&store.server_icons_path(), b"not json").unwrap();
        assert!(Icons::load(&store).is_err());
    }
}
