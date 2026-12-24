//! The desktop's saved servers: their identities, owner keys and names in
//! a private registry file (`desktop.servers.json` beside the profile
//! path), written atomically, owner-only, never through a symbolic link.
//! The desktop app keeps its servers here (through `else-native`), where
//! the GPUI app it replaced kept them, so an upgrade keeps them.
//!
//! The token never appears in URLs, logs, or error messages, and it is only
//! ever sent to the one configured origin.

use std::collections::HashSet;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use url::Url;
use uuid::Uuid;

pub use crate::origin::{Origin, OwnerToken};

const MAX_SERVERS: usize = 64;
const MAX_REGISTRY_BYTES: u64 = 256 * 1024;
const REGISTRY_SCHEMA: u32 = 1;

/// The server the desktop uses, as saved by the connection editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub origin: Origin,
    pub token: OwnerToken,
}

impl Profile {
    pub fn parse(origin: &str, token: &str) -> Result<Self, String> {
        Ok(Self {
            origin: Origin::parse(origin)?,
            token: OwnerToken::parse(token)?,
        })
    }
}

pub type ServerId = Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedServer {
    pub id: ServerId,
    pub name: String,
    pub profile: Profile,
}

impl SavedServer {
    /// Whether the name is the one the desktop made up from the address.
    pub fn has_default_name(&self) -> bool {
        self.name == default_server_name(&self.profile.origin)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerRegistry {
    pub servers: Vec<SavedServer>,
    pub selected: Option<ServerId>,
    pub legacy_server: Option<ServerId>,
}

impl ServerRegistry {
    pub fn find(&self, id: ServerId) -> Option<&SavedServer> {
        self.servers.iter().find(|server| server.id == id)
    }

    pub fn upsert(
        &mut self,
        profile: Profile,
        name: Option<String>,
        editing: Option<ServerId>,
    ) -> Result<ServerId, String> {
        let existing = self
            .servers
            .iter()
            .position(|server| server.profile.origin == profile.origin);
        let target = match editing {
            Some(id) => {
                let index = self
                    .servers
                    .iter()
                    .position(|server| server.id == id)
                    .ok_or("This saved server no longer exists.")?;
                if existing.is_some_and(|other| other != index) {
                    return Err("A connection to this server address is already saved.".into());
                }
                Some(index)
            }
            None => existing,
        };
        let name = name.map(|name| server_name(&name)).transpose()?;
        if let Some(index) = target {
            let server = &mut self.servers[index];
            server.profile = profile;
            if let Some(name) = name {
                server.name = name;
            }
            return Ok(server.id);
        }
        if self.servers.len() >= MAX_SERVERS {
            return Err(format!(
                "You can save up to {MAX_SERVERS} servers. Remove a connection before adding another."
            ));
        }
        let id = Uuid::new_v4();
        let name = name.unwrap_or_else(|| default_server_name(&profile.origin));
        self.servers.push(SavedServer { id, name, profile });
        Ok(id)
    }

    pub fn rename(&mut self, id: ServerId, name: &str) -> Result<(), String> {
        let name = server_name(name)?;
        let server = self
            .servers
            .iter_mut()
            .find(|server| server.id == id)
            .ok_or("This saved server no longer exists.")?;
        server.name = name;
        Ok(())
    }

    /// Move `dragged` to `target`'s place: after it when moving down, before
    /// it when moving up, as a sidebar drop lands.
    pub fn reorder(&mut self, dragged: ServerId, target: ServerId) -> Result<(), String> {
        let at = |id| self.servers.iter().position(|server| server.id == id);
        let (Some(from), Some(to)) = (at(dragged), at(target)) else {
            return Err("This saved server no longer exists.".into());
        };
        let server = self.servers.remove(from);
        self.servers.insert(to, server);
        Ok(())
    }

    pub fn remove(&mut self, id: ServerId) -> Result<(), String> {
        if self.selected == Some(id) {
            return Err("Switch to another server before removing this connection.".into());
        }
        let index = self
            .servers
            .iter()
            .position(|server| server.id == id)
            .ok_or("This saved server no longer exists.")?;
        self.servers.remove(index);
        if self.legacy_server == Some(id) {
            self.legacy_server = None;
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), String> {
        if self.servers.len() > MAX_SERVERS {
            return Err(format!(
                "The registry contains more than {MAX_SERVERS} servers."
            ));
        }
        let mut ids = HashSet::new();
        let mut origins = HashSet::new();
        for server in &self.servers {
            if server.id.is_nil() || !ids.insert(server.id) {
                return Err("Saved servers must have distinct, nonempty IDs.".into());
            }
            if !origins.insert(server.profile.origin.as_str()) {
                return Err("The same server address is saved more than once.".into());
            }
            server_name(&server.name)?;
        }
        for id in [self.selected, self.legacy_server].into_iter().flatten() {
            if !ids.contains(&id) {
                return Err("The registry refers to a server that is not saved.".into());
            }
        }
        Ok(())
    }
}

fn server_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(
            "Give the server a name of 1 to 80 characters, without control characters.".into(),
        );
    }
    Ok(name.to_owned())
}

fn default_server_name(origin: &Origin) -> String {
    if origin.is_loopback() {
        return "This computer".into();
    }
    Url::parse(origin.as_str())
        .expect("validated origin")
        .host_str()
        .expect("origin has a host")
        .chars()
        .take(80)
        .collect()
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredProfile {
    origin: String,
    owner_token: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredServer {
    id: ServerId,
    name: String,
    origin: String,
    owner_token: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRegistry {
    schema_version: u32,
    selected: Option<ServerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_server: Option<ServerId>,
    servers: Vec<StoredServer>,
}

/// Where the profile is kept: `ELSE_DESKTOP_CONFIG_FILE` (an installation's
/// `config/desktop.json`), else `$XDG_CONFIG_HOME/else-bot/desktop.json`,
/// else `~/.config/else-bot/desktop.json`.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    path: PathBuf,
}

impl ProfileStore {
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// The profile path, beside which every other desktop file is kept.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where this desktop keeps its profile: a session that names its own
    /// server (any of [`EXPLICIT_SETTINGS`]) uses [`Self::from_env`];
    /// otherwise an installation's `config/desktop.json` when one is found
    /// ([`installation_home`]), else [`Self::from_env`]. `exe` is this
    /// executable, which inside the macOS app names its installation.
    pub fn discover(
        get: impl Fn(&str) -> Option<String>,
        exe: Option<&Path>,
    ) -> Result<Self, String> {
        if EXPLICIT_SETTINGS.iter().any(|name| get(name).is_some()) {
            return Self::from_env(&get);
        }
        match installation_home(&get, exe) {
            Some(home) if home.is_absolute() => Ok(Self::at(home.join("config/desktop.json"))),
            _ => Self::from_env(&get),
        }
    }

    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let path = match (
            get("ELSE_DESKTOP_CONFIG_FILE"),
            get("XDG_CONFIG_HOME"),
            get("HOME"),
        ) {
            (Some(file), _, _) => PathBuf::from(file),
            (None, Some(xdg), _) if Path::new(&xdg).is_absolute() => {
                Path::new(&xdg).join("else-bot/desktop.json")
            }
            (None, _, Some(home)) => Path::new(&home).join(".config/else-bot/desktop.json"),
            _ => {
                return Err(
                    "There is no home directory for the desktop profile; set ELSE_DESKTOP_CONFIG_FILE."
                        .into(),
                );
            }
        };
        Ok(Self { path })
    }

    pub fn preferences_path(&self) -> PathBuf {
        self.path.with_extension("layout.json")
    }

    pub fn window_path(&self) -> PathBuf {
        self.path.with_extension("window.json")
    }

    pub fn server_preferences_path(&self, id: ServerId) -> PathBuf {
        self.path.with_extension(format!("{id}.layout.json"))
    }

    /// Where a server's bots' latest conversation pages are saved.
    pub fn saved_conversations_dir(&self, id: ServerId) -> PathBuf {
        self.path.with_extension(format!("{id}.conversations"))
    }

    pub fn quick_switcher_path(&self) -> PathBuf {
        self.path.with_extension("switcher.json")
    }

    pub fn server_icons_path(&self) -> PathBuf {
        self.path.with_extension("icons.json")
    }

    pub fn server_picture_path(&self, id: ServerId) -> PathBuf {
        self.path.with_extension(format!("{id}.icon.png"))
    }

    /// The registry itself: `desktop.servers.json` beside `desktop.json`.
    pub fn registry_path(&self) -> PathBuf {
        self.path.with_extension("servers.json")
    }

    pub fn load(&self) -> Result<ServerRegistry, String> {
        let registry_path = self.registry_path();
        let canonical = read_private_limited(&registry_path, MAX_REGISTRY_BYTES)?;
        let migrated = canonical.is_some();
        let text = match canonical {
            Some(text) => text,
            None => match read_private_limited(&self.path, MAX_REGISTRY_BYTES)? {
                Some(text) => text,
                None => return Ok(ServerRegistry::default()),
            },
        };
        let shown = if migrated {
            registry_path.display()
        } else {
            self.path.display()
        };
        let invalid_json = |err: serde_json::Error| {
            format!(
                "The desktop profile {shown} is not valid (line {}, column {}).",
                err.line(),
                err.column()
            )
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(invalid_json)?;
        let profile = |stored: StoredProfile| {
            Profile::parse(&stored.origin, &stored.owner_token)
                .map_err(|err| format!("The desktop profile {shown} is not valid. {err}"))
        };
        if value.get("schema_version").is_some() {
            let stored: StoredRegistry = serde_json::from_str(&text).map_err(invalid_json)?;
            if stored.schema_version != REGISTRY_SCHEMA {
                return Err(format!(
                    "The desktop profile {shown} uses unsupported schema {}. Update the desktop app before opening it.",
                    stored.schema_version
                ));
            }
            let registry = ServerRegistry {
                servers: stored
                    .servers
                    .into_iter()
                    .map(|stored| {
                        Ok(SavedServer {
                            id: stored.id,
                            name: server_name(&stored.name)?,
                            profile: profile(StoredProfile {
                                origin: stored.origin,
                                owner_token: stored.owner_token,
                            })?,
                        })
                    })
                    .collect::<Result<_, String>>()?,
                selected: stored.selected,
                legacy_server: stored.legacy_server,
            };
            registry
                .validate()
                .map_err(|err| format!("The desktop profile {shown} is not valid. {err}"))?;
            if !migrated {
                self.save(&registry)?;
            }
            return Ok(registry);
        }
        let stored: StoredProfile = serde_json::from_str(&text).map_err(invalid_json)?;
        let mut registry = ServerRegistry::default();
        let id = registry.upsert(profile(stored)?, None, None)?;
        registry.selected = Some(id);
        registry.legacy_server = Some(id);
        self.save(&registry)?;
        Ok(registry)
    }

    /// Replace the profile atomically: a private temporary file in the same
    /// private directory, synced, then renamed over the old one.
    pub fn save(&self, registry: &ServerRegistry) -> Result<(), String> {
        registry.validate()?;
        let json = serde_json::to_vec_pretty(&StoredRegistry {
            schema_version: REGISTRY_SCHEMA,
            selected: registry.selected,
            legacy_server: registry.legacy_server,
            servers: registry
                .servers
                .iter()
                .map(|server| StoredServer {
                    id: server.id,
                    name: server.name.clone(),
                    origin: server.profile.origin.as_str().to_owned(),
                    owner_token: server.profile.token.expose().to_owned(),
                })
                .collect(),
        })
        .expect("registry serializes");
        if json.len() as u64 + 1 > MAX_REGISTRY_BYTES {
            return Err("The saved server registry is too large.".into());
        }
        Self::at(self.registry_path()).write_json(&json)?;
        match registry.selected.and_then(|id| registry.find(id)) {
            Some(selected) => {
                let legacy = serde_json::to_vec_pretty(&StoredProfile {
                    origin: selected.profile.origin.as_str().to_owned(),
                    owner_token: selected.profile.token.expose().to_owned(),
                })
                .expect("profile serializes");
                self.write_json(&legacy)?;
            }
            // Nothing selected (the last server removed): the older
            // desktops' single profile keeps no key of a server gone.
            None => match std::fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(format!(
                        "Cannot remove the old desktop profile {}: {err}",
                        self.path.display()
                    ));
                }
            },
        }
        Ok(())
    }

    fn write_json(&self, json: &[u8]) -> Result<(), String> {
        let shown = self.path.display();
        let fail = |err: std::io::Error| format!("Cannot save the desktop profile {shown}: {err}");
        let parent = match self.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(fail)?;
        let meta = std::fs::metadata(parent).map_err(fail)?;
        if !meta.is_dir() || meta.uid() != current_uid() || meta.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "Cannot save the desktop profile: {} must be a directory only you can access (mode 0700).",
                parent.display()
            ));
        }
        replace_private(&self.path, &[json, b"\n"].concat()).map_err(fail)
    }
}

/// Settings that make a development or test session name its own server
/// and profile, so it never sees an installation.
pub const EXPLICIT_SETTINGS: &[&str] = &[
    "ELSE_DESKTOP_CONFIG_FILE",
    "ELSE_API_URL",
    "ELSE_OWNER_TOKEN",
    "ELSE_OWNER_TOKEN_FILE",
    "OWNER_TOKEN_FILE",
    "ELSE_DATA_DIR",
];

/// The installation this desktop belongs to, found the same way from
/// Finder, the Dock, and a terminal: `ELSE_HOME`, else the installation
/// recorded inside the macOS app bundle (`exe`'s
/// `../Resources/installation.json`), else `~/.else` when it holds an
/// installation's `config/elsebot.env`. It may be relative (a mistaken
/// `ELSE_HOME`): callers refuse that.
pub fn installation_home(
    get: impl Fn(&str) -> Option<String>,
    exe: Option<&Path>,
) -> Option<PathBuf> {
    get("ELSE_HOME")
        .map(PathBuf::from)
        .or_else(|| exe.and_then(bundle_home))
        .or_else(|| {
            let home = Path::new(&get("HOME")?).join(".else");
            home.join("config/elsebot.env").is_file().then_some(home)
        })
}

fn bundle_home(exe: &Path) -> Option<PathBuf> {
    #[derive(serde::Deserialize)]
    struct Marker {
        home: PathBuf,
    }
    let marker = exe.parent()?.parent()?.join("Resources/installation.json");
    let text = std::fs::read(&marker).ok()?;
    if text.len() > 4096 {
        return None;
    }
    let marker: Marker = serde_json::from_slice(&text).ok()?;
    marker.home.is_absolute().then_some(marker.home)
}

/// Replace `path` with a new owner-only (0600) file holding `bytes`. The
/// file is written beside `path` under a fresh name, synced, renamed over
/// `path`, and the directory synced. A failed write leaves the old file and
/// removes the temporary one.
pub fn replace_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .map_or_else(Default::default, |n| n.to_string_lossy());
    let mut file = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".tmp")
        .tempfile_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    std::fs::File::open(dir)?.sync_all()
}

pub fn current_uid() -> u32 {
    rustix::process::getuid().as_raw()
}

pub fn read_private(path: &Path) -> Result<Option<String>, String> {
    read_private_limited(path, 16 * 1024)
}

pub fn read_private_limited(path: &Path, limit: u64) -> Result<Option<String>, String> {
    let shown = path.display();
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
            return Err(format!("{shown} is a symbolic link; refusing to read it."));
        }
        Err(err) => return Err(format!("Cannot read {shown}: {err}")),
    };
    let meta = file.metadata().map_err(|err| format!("{shown}: {err}"))?;
    if !meta.is_file() || meta.uid() != current_uid() || meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "{shown} must be a regular file owned by you with mode 0600."
        ));
    }
    let mut text = String::new();
    Read::by_ref(&mut file)
        .take(limit + 1)
        .read_to_string(&mut text)
        .map_err(|err| format!("{shown}: {err}"))?;
    if text.len() as u64 > limit {
        return Err(format!("{shown} exceeds the file size limit."));
    }
    Ok(Some(text))
}

pub fn read_token_file(path: &Path) -> Result<OwnerToken, String> {
    let text = read_private(path)?.ok_or_else(|| {
        format!(
            "Owner token file {} not found; run `else-api setup` or set ELSE_OWNER_TOKEN_FILE.",
            path.display()
        )
    })?;
    OwnerToken::parse(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn reads_the_registry_the_desktop_wrote_and_writes_it_back_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let written = format!(
            r#"{{
  "schema_version": 1,
  "selected": "6f1c2a52-8c0e-4c55-9d1e-0b9f3c8d2a41",
  "legacy_server": "6f1c2a52-8c0e-4c55-9d1e-0b9f3c8d2a41",
  "servers": [
    {{
      "id": "6f1c2a52-8c0e-4c55-9d1e-0b9f3c8d2a41",
      "name": "This computer",
      "origin": "http://127.0.0.1:7878",
      "owner_token": "{a}"
    }},
    {{
      "id": "0d6f8e4b-3c1a-4e7f-8b2d-5a9c1e3f7b60",
      "name": "Studio",
      "origin": "https://studio.example.com",
      "owner_token": "{b}"
    }}
  ]
}}
"#,
            a = "A".repeat(43),
            b = "B".repeat(43)
        );
        write_private(&store.registry_path(), &written);
        let loaded = store.load().unwrap();
        let local: ServerId = "6f1c2a52-8c0e-4c55-9d1e-0b9f3c8d2a41".parse().unwrap();
        let studio: ServerId = "0d6f8e4b-3c1a-4e7f-8b2d-5a9c1e3f7b60".parse().unwrap();
        assert_eq!(loaded.selected, Some(local));
        assert_eq!(loaded.legacy_server, Some(local));
        assert_eq!(loaded.servers.len(), 2);
        assert_eq!(loaded.find(studio).unwrap().name, "Studio");
        assert_eq!(
            loaded.find(studio).unwrap().profile,
            Profile::parse("https://studio.example.com", &"B".repeat(43)).unwrap()
        );
        store.save(&loaded).unwrap();
        assert_eq!(
            std::fs::read_to_string(store.registry_path()).unwrap(),
            written
        );
        assert_eq!(
            std::fs::read_to_string(store.path()).unwrap(),
            format!(
                "{{\n  \"origin\": \"http://127.0.0.1:7878\",\n  \"owner_token\": \"{}\"\n}}\n",
                "A".repeat(43)
            )
        );
    }

    #[test]
    fn unknown_fields_are_refused_without_rewriting_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let bytes = format!(
            r#"{{"schema_version":1,"selected":null,"servers":[{{"id":"0d6f8e4b-3c1a-4e7f-8b2d-5a9c1e3f7b60","name":"Studio","origin":"https://studio.example.com","owner_token":"{}","pinned":true}}]}}"#,
            "A".repeat(43)
        );
        write_private(&store.registry_path(), &bytes);
        let err = store.load().unwrap_err();
        assert!(
            err.contains("not valid") && !err.contains(&"A".repeat(43)),
            "{err}"
        );
        assert_eq!(
            std::fs::read_to_string(store.registry_path()).unwrap(),
            bytes
        );
    }

    #[test]
    fn removing_the_selection_removes_the_old_single_profile() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let mut registry = ServerRegistry::default();
        let id = registry
            .upsert(profile("https://studio.example.com"), None, None)
            .unwrap();
        registry.selected = Some(id);
        store.save(&registry).unwrap();
        assert!(store.path().exists());
        registry.selected = None;
        registry.remove(id).unwrap();
        store.save(&registry).unwrap();
        assert!(!store.path().exists());
        assert_eq!(store.load().unwrap(), ServerRegistry::default());
    }

    #[test]
    fn discovery_prefers_explicit_settings_then_an_installation() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".else/config")).unwrap();
        let path = |pairs: Vec<(&'static str, String)>, exe: Option<&Path>| {
            let get = move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.clone())
            };
            ProfileStore::discover(get, exe).map(|store| store.path)
        };
        let h = home.to_str().unwrap().to_owned();
        assert_eq!(
            path(vec![("HOME", h.clone())], None).unwrap(),
            home.join(".config/else-bot/desktop.json"),
            "no installation yet"
        );
        std::fs::write(home.join(".else/config/elsebot.env"), "").unwrap();
        assert_eq!(
            path(vec![("HOME", h.clone())], None).unwrap(),
            home.join(".else/config/desktop.json")
        );
        assert_eq!(
            path(vec![("HOME", h.clone()), ("ELSE_HOME", "/i".into())], None).unwrap(),
            Path::new("/i/config/desktop.json")
        );
        assert_eq!(
            path(
                vec![("HOME", h.clone()), ("ELSE_HOME", "relative".into())],
                None
            )
            .unwrap(),
            home.join(".config/else-bot/desktop.json"),
            "a relative ELSE_HOME is not an installation"
        );
        assert_eq!(
            path(
                vec![
                    ("HOME", h.clone()),
                    ("ELSE_HOME", "/i".into()),
                    ("ELSE_API_URL", "http://127.0.0.1:1".into())
                ],
                None
            )
            .unwrap(),
            home.join(".config/else-bot/desktop.json"),
            "a session naming its own server never sees an installation"
        );
        let app = dir.path().join("else bot.app/Contents");
        std::fs::create_dir_all(app.join("MacOS")).unwrap();
        std::fs::create_dir_all(app.join("Resources")).unwrap();
        // The marker the installer writes beside the NSH app's runner, with
        // the digest of the bundle it copied.
        std::fs::write(
            app.join("Resources/installation.json"),
            r#"{"home":"/bundled","source":"0123abcd"}"#,
        )
        .unwrap();
        assert_eq!(
            path(vec![("HOME", h)], Some(&app.join("MacOS/elsebot"))).unwrap(),
            Path::new("/bundled/config/desktop.json")
        );
    }

    #[test]
    fn profile_round_trips_privately_and_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config/desktop.json");
        let store = ProfileStore { path: path.clone() };
        assert_eq!(
            store.load().unwrap(),
            ServerRegistry::default(),
            "nothing saved yet"
        );
        let profile = Profile {
            origin: Origin::parse("else.example.com").unwrap(),
            token: OwnerToken::parse(&"A".repeat(43)).unwrap(),
        };
        let mut registry = ServerRegistry::default();
        let id = registry
            .upsert(profile.clone(), Some("Studio".into()), None)
            .unwrap();
        registry.selected = Some(id);
        store.save(&registry).unwrap();
        assert_eq!(store.load().unwrap(), registry);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        let replaced = Profile {
            origin: Origin::parse("127.0.0.1:7878").unwrap(),
            ..profile.clone()
        };
        registry.upsert(replaced.clone(), None, Some(id)).unwrap();
        store.save(&registry).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.find(id).unwrap().profile, replaced);
        assert_eq!(loaded.find(id).unwrap().name, "Studio");
        assert_eq!(loaded.selected, Some(id));
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let mut names = names;
        names.sort();
        assert_eq!(
            names,
            ["desktop.json", "desktop.servers.json"],
            "no temporary file is left behind"
        );
        assert!(!format!("{profile:?}").contains(&"A".repeat(43)));
    }

    #[test]
    fn profile_refuses_shared_files_and_hides_malformed_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop.json");
        let store = ProfileStore { path: path.clone() };
        let secret = "S".repeat(43);
        std::fs::write(
            &path,
            format!("{{\"origin\": 5, \"owner_token\": \"{secret}\""),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let err = store.load().unwrap_err();
        assert!(err.contains("not valid") && !err.contains(&secret), "{err}");
        std::fs::write(
            &path,
            format!("{{\"origin\": \"http://10.0.0.2\", \"owner_token\": \"{secret}\"}}"),
        )
        .unwrap();
        let err = store.load().unwrap_err();
        assert!(
            err.contains("unencrypted") && !err.contains(&secret),
            "{err}"
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.load().unwrap_err().contains("0600"));
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(
            ProfileStore { path: link }
                .load()
                .unwrap_err()
                .contains("symbolic link")
        );

        let shared = dir.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
        let profile = Profile {
            origin: Origin::parse("127.0.0.1:7878").unwrap(),
            token: OwnerToken::parse(&secret).unwrap(),
        };
        let mut registry = ServerRegistry::default();
        registry.upsert(profile, None, None).unwrap();
        let err = ProfileStore {
            path: shared.join("desktop.json"),
        }
        .save(&registry)
        .unwrap_err();
        assert!(err.contains("0700"), "{err}");
        assert!(!shared.join("desktop.json").exists());
    }

    fn profile(address: &str) -> Profile {
        Profile::parse(address, &"A".repeat(43)).unwrap()
    }

    fn write_private(path: &Path, bytes: impl AsRef<[u8]>) {
        std::fs::write(path, bytes).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn legacy_profile_migrates_once_without_changing_credentials() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("desktop.json");
        let store = ProfileStore::at(path.clone());
        write_private(
            &path,
            format!(
                r#"{{"origin":"https://studio.example.com","owner_token":"{}"}}"#,
                "A".repeat(43)
            ),
        );
        let migrated = store.load().unwrap();
        let id = migrated.selected.unwrap();
        assert_eq!(migrated.legacy_server, Some(id));
        assert_eq!(
            migrated.find(id).unwrap().profile,
            profile("https://studio.example.com")
        );
        let bytes = std::fs::read(store.registry_path()).unwrap();
        let second = store.load().unwrap();
        assert_eq!(second, migrated);
        assert_eq!(std::fs::read(store.registry_path()).unwrap(), bytes);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["schema_version"],
            1
        );
    }

    #[test]
    fn older_desktop_reconnections_cannot_overwrite_saved_servers() {
        #[derive(serde::Deserialize)]
        struct LegacyProfile {
            origin: String,
            owner_token: String,
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let mut registry = ServerRegistry::default();
        let a = registry
            .upsert(
                profile("https://a.example.com"),
                Some("Studio".into()),
                None,
            )
            .unwrap();
        registry
            .upsert(profile("https://b.example.com"), Some("Build".into()), None)
            .unwrap();
        registry.selected = Some(a);
        store.save(&registry).unwrap();
        let legacy: LegacyProfile =
            serde_json::from_slice(&std::fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(legacy.origin, "https://a.example.com");
        assert_eq!(legacy.owner_token, "A".repeat(43));
        write_private(
            store.path(),
            serde_json::to_vec(&StoredProfile {
                origin: "https://c.example.com".into(),
                owner_token: "B".repeat(43),
            })
            .unwrap(),
        );
        assert_eq!(store.load().unwrap(), registry);
    }

    #[test]
    fn registry_preserves_identity_and_names_and_rejects_duplicate_edits() {
        let mut registry = ServerRegistry::default();
        let first = registry
            .upsert(
                profile("https://studio.example.com"),
                Some(" Studio ".into()),
                None,
            )
            .unwrap();
        let second = registry
            .upsert(
                profile("https://home.example.com"),
                Some("Home".into()),
                None,
            )
            .unwrap();
        registry.selected = Some(first);
        let reconnected = registry
            .upsert(profile("https://STUDIO.example.com:443/"), None, None)
            .unwrap();
        assert_eq!(reconnected, first);
        assert_eq!(registry.servers.len(), 2);
        assert_eq!(registry.find(first).unwrap().name, "Studio");
        let before = registry.clone();
        assert!(
            registry
                .upsert(
                    profile("https://home.example.com"),
                    Some("Renamed".into()),
                    Some(first)
                )
                .is_err()
        );
        assert!(
            registry
                .upsert(
                    profile("https://third.example.com"),
                    Some(" ".into()),
                    Some(first)
                )
                .is_err()
        );
        assert_eq!(registry, before);
        assert!(registry.remove(first).is_err());
        registry.remove(second).unwrap();
        assert!(registry.find(second).is_none());
        assert_eq!(registry.selected, Some(first));
        assert_eq!(
            registry
                .upsert(
                    profile("https://new.example.com"),
                    Some("Renamed".into()),
                    Some(first)
                )
                .unwrap(),
            first
        );
        assert_eq!(registry.find(first).unwrap().name, "Renamed");
        assert_eq!(
            registry.find(first).unwrap().profile.origin.as_str(),
            "https://new.example.com"
        );
    }

    #[test]
    fn reordered_servers_land_where_dropped_and_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let mut registry = ServerRegistry::default();
        let [a, b, c] = ["a", "b", "c"].map(|host| {
            registry
                .upsert(profile(&format!("https://{host}.example.com")), None, None)
                .unwrap()
        });
        let order = |registry: &ServerRegistry| -> Vec<ServerId> {
            registry.servers.iter().map(|server| server.id).collect()
        };
        registry.reorder(a, c).unwrap();
        assert_eq!(order(&registry), [b, c, a], "moving down lands after");
        registry.reorder(a, b).unwrap();
        assert_eq!(order(&registry), [a, b, c], "moving up lands before");
        registry.reorder(b, b).unwrap();
        assert_eq!(order(&registry), [a, b, c]);
        assert!(registry.reorder(Uuid::new_v4(), a).is_err());
        assert_eq!(order(&registry), [a, b, c]);
        registry.reorder(c, a).unwrap();
        registry.selected = Some(b);
        store.save(&registry).unwrap();
        assert_eq!(order(&store.load().unwrap()), [c, a, b]);
    }

    #[test]
    fn invalid_registries_are_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop.json");
        let store = ProfileStore::at(path.clone());
        let id = Uuid::new_v4();
        let saved = serde_json::json!({
            "id": id,
            "name": "Studio",
            "origin": "https://studio.example.com",
            "owner_token": "A".repeat(43),
        });
        let different_id = {
            let mut value = saved.clone();
            value["id"] = serde_json::json!(Uuid::new_v4());
            value
        };
        for invalid in [
            serde_json::json!({"schema_version":2,"selected":id,"servers":[saved.clone()]}),
            serde_json::json!({"schema_version":1,"selected":Uuid::new_v4(),"servers":[saved.clone()]}),
            serde_json::json!({"schema_version":1,"selected":id,"servers":[saved.clone(),saved.clone()]}),
            serde_json::json!({"schema_version":1,"selected":id,"servers":[saved.clone(),different_id]}),
            serde_json::json!({"schema_version":1,"selected":id,"legacy_server":Uuid::new_v4(),"servers":[saved]}),
        ] {
            let bytes = serde_json::to_vec(&invalid).unwrap();
            write_private(&path, &bytes);
            assert!(store.load().is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        write_private(&path, vec![b' '; MAX_REGISTRY_BYTES as usize + 1]);
        assert!(store.load().unwrap_err().contains("size limit"));
    }

    #[test]
    fn registry_size_and_invalid_selection_are_checked_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let mut registry = ServerRegistry::default();
        for index in 0..MAX_SERVERS {
            registry
                .upsert(
                    profile(&format!("https://server-{index}.example.com")),
                    None,
                    None,
                )
                .unwrap();
        }
        let before = registry.clone();
        assert!(
            registry
                .upsert(profile("https://extra.example.com"), None, None)
                .is_err()
        );
        assert_eq!(registry, before);
        store.save(&registry).unwrap();
        assert_eq!(store.load().unwrap(), registry);
        let bytes = std::fs::read(store.registry_path()).unwrap();
        registry.selected = Some(Uuid::new_v4());
        assert!(store.save(&registry).is_err());
        assert_eq!(std::fs::read(store.registry_path()).unwrap(), bytes);
    }

    #[test]
    fn profile_location() {
        let path = |pairs| ProfileStore::from_env(env(pairs)).unwrap().path;
        assert_eq!(
            path(&[
                ("ELSE_DESKTOP_CONFIG_FILE", "/i/config/desktop.json"),
                ("HOME", "/h")
            ]),
            Path::new("/i/config/desktop.json")
        );
        assert_eq!(
            path(&[("XDG_CONFIG_HOME", "/x"), ("HOME", "/h")]),
            Path::new("/x/else-bot/desktop.json")
        );
        assert_eq!(
            path(&[("HOME", "/h")]),
            Path::new("/h/.config/else-bot/desktop.json")
        );
        assert!(ProfileStore::from_env(env(&[])).is_err());
    }

    #[test]
    fn token_file_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owner-token");
        let token = "A".repeat(43);
        std::fs::write(&path, format!("{token}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_token_file(&path).unwrap_err().contains("0600"));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_token_file(&path).unwrap().expose(), token);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(
            read_token_file(&link)
                .unwrap_err()
                .contains("symbolic link")
        );
        assert!(
            read_token_file(&dir.path().join("missing"))
                .unwrap_err()
                .contains("else-api setup")
        );
        let fifo = dir.path().join("fifo");
        let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert!(read_token_file(&fifo).unwrap_err().contains("regular file"));
        std::fs::write(&path, "short").unwrap();
        let err = read_token_file(&path).unwrap_err();
        assert!(err.contains("malformed") && !err.contains("short"));
        assert_eq!(
            format!("{:?}", OwnerToken::parse(&token).unwrap()),
            "OwnerToken(<redacted>)"
        );
    }
}
