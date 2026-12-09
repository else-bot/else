//! The servers the app connects to: each one's origin and owner key, as
//! the shared client checks them. The phone saves them in its storage with
//! the key in the Keychain; the desktop app saves them in the desktop's
//! server registry (`desktop.servers.json`, shared with the GPUI desktop
//! app through [`else_client::registry`]) once it chose it with
//! [`use_registry`].
//!
//! The key never appears in URLs, logs or error messages, and it is only
//! ever sent to the one saved origin.

use std::net::IpAddr;

pub use else_client::origin::{Origin, OwnerToken};

/// Whether this phone has a Tailscale address on a VPN tunnel (`utun*`):
/// Tailscale is connected, so a Tailscale IP routes into the tailnet. A
/// carrier can hand out `100.64.0.0/10` addresses too, but on its cellular
/// interface (`pdp_ip*`), never on a tunnel.
pub fn tailnet_connected() -> bool {
    let mut addresses: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list we free with freeifaddrs below.
    if unsafe { libc::getifaddrs(&mut addresses) } != 0 {
        return false;
    }
    let mut found = false;
    let mut cursor = addresses;
    while !cursor.is_null() {
        // SAFETY: cursor walks the list getifaddrs returned.
        let entry = unsafe { &*cursor };
        // SAFETY: ifa_name is a NUL-terminated interface name.
        let name = unsafe { std::ffi::CStr::from_ptr(entry.ifa_name) };
        if name.to_bytes().starts_with(b"utun") && !entry.ifa_addr.is_null() {
            // SAFETY: ifa_addr points to a sockaddr of the family it names.
            let ip = unsafe {
                match i32::from((*entry.ifa_addr).sa_family) {
                    libc::AF_INET => {
                        let addr = &*(entry.ifa_addr as *const libc::sockaddr_in);
                        Some(IpAddr::from(
                            u32::from_be(addr.sin_addr.s_addr).to_be_bytes(),
                        ))
                    }
                    libc::AF_INET6 => {
                        let addr = &*(entry.ifa_addr as *const libc::sockaddr_in6);
                        Some(IpAddr::from(addr.sin6_addr.s6_addr))
                    }
                    _ => None,
                }
            };
            found |= ip.is_some_and(else_tailnet::is_tailscale_ip);
        }
        cursor = entry.ifa_next;
    }
    // SAFETY: addresses came from getifaddrs.
    unsafe { libc::freeifaddrs(addresses) };
    found
}

/// The server this phone uses.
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

const ORIGIN_KEY: &str = "server-origin";

/// Where the owner key is kept: the iOS Keychain, so it stays out of the
/// app's files and backups. A build signed without a Keychain group (the
/// simulator, the Mac dev runner) keeps it in the app's storage instead.
mod vault {
    use nsh_core::storage::Storage;

    fn slot(origin: &str) -> String {
        format!("owner-key:{origin}")
    }

    #[cfg(target_os = "ios")]
    mod keychain {
        const SERVICE: &str = "bot.else.mobile.owner-key";
        /// `errSecMissingEntitlement`: the build has no Keychain group.
        const MISSING_ENTITLEMENT: i32 = -34018;

        pub fn read(origin: &str) -> Option<String> {
            let bytes =
                security_framework::passwords::get_generic_password(SERVICE, origin).ok()?;
            String::from_utf8(bytes).ok()
        }

        /// `Ok(false)` when this build cannot use the Keychain at all. The
        /// item stays on this device (never in backups or other devices) and
        /// opens once the phone was unlocked after a restart.
        pub fn write(origin: &str, key: &str) -> Result<bool, String> {
            use security_framework::access_control::{ProtectionMode, SecAccessControl};
            use security_framework::passwords::{PasswordOptions, set_generic_password_options};
            let access = SecAccessControl::create_with_protection(
                Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
                0,
            )
            .map_err(|err| format!("Cannot protect the owner key: {err}"))?;
            let mut options = PasswordOptions::new_generic_password(SERVICE, origin);
            options.set_access_control(access);
            // An item's protection cannot change in place: replace it.
            remove(origin);
            match set_generic_password_options(key.as_bytes(), options) {
                Ok(()) => Ok(true),
                Err(err) if err.code() == MISSING_ENTITLEMENT => Ok(false),
                Err(err) => Err(format!("Cannot save the owner key in the Keychain: {err}")),
            }
        }

        pub fn remove(origin: &str) {
            let _ = security_framework::passwords::delete_generic_password(SERVICE, origin);
        }
    }

    #[cfg(not(target_os = "ios"))]
    mod keychain {
        pub fn read(_: &str) -> Option<String> {
            None
        }
        pub fn write(_: &str, _: &str) -> Result<bool, String> {
            Ok(false)
        }
        pub fn remove(_: &str) {}
    }

    pub fn read(origin: &str) -> Option<String> {
        keychain::read(origin).or_else(|| Storage::get_item(&slot(origin)))
    }

    pub fn write(origin: &str, key: &str) -> Result<(), String> {
        if keychain::write(origin, key)? {
            Storage::remove_item(&slot(origin));
            return Ok(());
        }
        log::warn!("no Keychain group in this build; keeping the owner key in app storage");
        Storage::set_item(slot(origin), key)
            .map_err(|err| format!("Cannot save the owner key: {err}"))
    }

    pub fn remove(origin: &str) {
        keychain::remove(origin);
        Storage::remove_item(&slot(origin));
    }
}

/// The servers saved on this phone, by origin, in the order they were
/// added, and the one in use. Their keys live in the vault.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Saved {
    pub origins: Vec<String>,
    pub active: Option<String>,
}

const SERVERS_KEY: &str = "servers";

impl Saved {
    fn load() -> Self {
        use nsh_core::storage::Storage;
        let active = Storage::get_item(ORIGIN_KEY);
        let origins = match Storage::get_item(SERVERS_KEY) {
            Some(json) => serde_json::from_str(&json).unwrap_or_default(),
            // Builds before several servers saved only the one in use.
            None => active.iter().cloned().collect(),
        };
        Self { origins, active }
    }

    fn store(&self) -> Result<(), String> {
        use nsh_core::storage::Storage;
        let json = serde_json::to_string(&self.origins).expect("origins serialize");
        Storage::set_item(SERVERS_KEY, json)
            .map_err(|err| format!("Cannot save the server list: {err}"))?;
        match &self.active {
            Some(origin) => Storage::set_item(ORIGIN_KEY, origin)
                .map_err(|err| format!("Cannot save the server address: {err}")),
            None => {
                Storage::remove_item(ORIGIN_KEY);
                Ok(())
            }
        }
    }

    /// Adds `origin` (once) and uses it.
    fn select(&mut self, origin: &str) {
        if !self.origins.iter().any(|o| o == origin) {
            self.origins.push(origin.to_owned());
        }
        self.active = Some(origin.to_owned());
    }

    /// Removes `origin`; when it was in use, the first one left is used
    /// instead, if any.
    fn remove(&mut self, origin: &str) {
        self.origins.retain(|o| o != origin);
        if self.active.as_deref() == Some(origin) {
            self.active = self.origins.first().cloned();
        }
    }
}

/// Where this app keeps its servers: the app's storage and the Keychain
/// (the phone), until the desktop app chooses the desktop's registry. One
/// per surface, as the rest of the session's state.
#[derive(Debug, Clone, Default)]
struct Chosen(Option<ProfileStore>);

pub use else_client::registry::ProfileStore;

/// The desktop's registry in use, if the app chose it.
pub(crate) fn registry() -> Option<ProfileStore> {
    nsh_core::prelude::global::<Chosen>().get_untracked().0
}

/// Where the desktop keeps the latest page of each bot of the server at
/// `origin`, in the registry's `desktop.<id>.conversations` folder, the
/// GPUI app's format; none without the desktop's registry (the phone) or
/// for a server not in it.
pub(crate) fn saved_pages(
    origin: &Origin,
) -> Option<else_client::saved_conversations::SavedConversations> {
    pages_in(&registry()?, origin)
}

fn pages_in(
    store: &ProfileStore,
    origin: &Origin,
) -> Option<else_client::saved_conversations::SavedConversations> {
    let registry = store.load().ok()?;
    let server = registry
        .servers
        .iter()
        .find(|server| server.profile.origin == *origin)?;
    Some(else_client::saved_conversations::SavedConversations::new(
        &store.saved_conversations_dir(server.id),
        origin.as_str(),
    ))
}

/// Keeps this app's servers in the desktop's registry at `profile` (its
/// `desktop.json` path) from now on. Choosing the same one again does
/// nothing (a hot update runs the app's start again); another one is
/// refused, as servers already opened came from the first.
pub fn use_registry(profile: &std::path::Path) -> Result<(), String> {
    let chosen = nsh_core::prelude::global::<Chosen>();
    let mut store = chosen.get_untracked().0;
    choose(&mut store, profile)?;
    chosen.set(Chosen(store));
    Ok(())
}

fn choose(chosen: &mut Option<ProfileStore>, profile: &std::path::Path) -> Result<(), String> {
    match chosen {
        Some(store) if store.path() == profile => Ok(()),
        Some(store) => Err(format!(
            "This app already keeps its servers in {}.",
            store.path().display()
        )),
        None => {
            *chosen = Some(ProfileStore::at(profile.to_owned()));
            Ok(())
        }
    }
}

/// The desktop's profile path for this process: an installation's, or the
/// one its environment names ([`ProfileStore::discover`]).
pub fn desktop_profile() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().ok();
    ProfileStore::discover(|name| std::env::var(name).ok(), exe.as_deref())
        .map(|store| store.path().to_owned())
}

impl Profile {
    /// The server in use, if one is saved and its key is still there; an
    /// error when the desktop's registry cannot be read (it is left as it
    /// is, never overwritten).
    pub fn load() -> Result<Option<Self>, String> {
        if let Some(store) = registry() {
            return desktop::load(&store);
        }
        // Builds before the Keychain kept the key in this JSON entry.
        nsh_core::storage::Storage::remove_item("server-profile");
        // When the one in use lost its key, another saved server opens.
        let saved = Saved::load();
        Ok(saved
            .active
            .iter()
            .chain(&saved.origins)
            .find_map(|origin| Self::saved(origin)))
    }

    /// The saved server at `origin`, with its key.
    pub fn saved(origin: &str) -> Option<Self> {
        if let Some(store) = registry() {
            return desktop::saved(&store, origin)
                .inspect_err(|err| log::warn!("{err}"))
                .ok()
                .flatten();
        }
        let key = vault::read(origin)?;
        Self::parse(origin, &key).ok()
    }

    /// Every saved server's origin, the one in use among them.
    pub fn list() -> Saved {
        if let Some(store) = registry() {
            return desktop::list(&store)
                .inspect_err(|err| log::warn!("{err}"))
                .unwrap_or_default();
        }
        Saved::load()
    }

    /// Saves this server's key and makes it the one in use.
    pub fn save(&self) -> Result<(), String> {
        if let Some(store) = registry() {
            return desktop::save(&store, self);
        }
        let origin = self.origin.as_str();
        vault::write(origin, self.token.expose())?;
        let mut saved = Saved::load();
        saved.select(origin);
        saved.store()
    }

    /// Makes this saved server the one in use.
    pub fn activate(&self) -> Result<(), String> {
        if let Some(store) = registry() {
            return desktop::activate(&store, self.origin.as_str());
        }
        let mut saved = Saved::load();
        saved.select(self.origin.as_str());
        saved.store()
    }

    /// Removes the server at `origin` and its key; returns the server now
    /// in use, if another one is saved.
    pub fn forget(origin: &str) -> Option<Self> {
        if let Some(store) = registry() {
            return desktop::forget(&store, origin)
                .inspect_err(|err| log::warn!("{err}"))
                .ok()
                .flatten();
        }
        // The list first: a key left behind by a failed removal is unused,
        // while a listed server without its key would be the one opened.
        let mut saved = Saved::load();
        saved.remove(origin);
        if let Err(err) = saved.store() {
            log::warn!("{err}");
        }
        vault::remove(origin);
        Self::saved(saved.active.as_deref()?)
    }
}

/// The servers in the desktop's registry. Each change reads the file
/// again and writes it whole, atomically, so it starts from what another
/// desktop app (the GPUI one) wrote meanwhile; a registry that cannot be
/// read is refused and left as it is.
pub(crate) mod desktop {
    use else_client::registry::{Profile as Stored, ProfileStore, ServerRegistry};

    use super::{Profile, Saved};

    fn of(stored: &Stored) -> Profile {
        Profile {
            origin: stored.origin.clone(),
            token: stored.token.clone(),
        }
    }

    fn position(registry: &ServerRegistry, origin: &str) -> Option<usize> {
        registry
            .servers
            .iter()
            .position(|server| server.profile.origin.as_str() == origin)
    }

    /// The selected server, else the first saved.
    pub(super) fn in_use(registry: &ServerRegistry) -> Option<Profile> {
        registry
            .selected
            .and_then(|id| registry.find(id))
            .or(registry.servers.first())
            .map(|server| of(&server.profile))
    }

    pub(super) fn listed(registry: &ServerRegistry) -> Saved {
        Saved {
            origins: registry
                .servers
                .iter()
                .map(|server| server.profile.origin.as_str().to_owned())
                .collect(),
            active: in_use(registry).map(|profile| profile.origin.as_str().to_owned()),
        }
    }

    /// Adds `profile` (or gives a server saved at its origin its new key,
    /// keeping its id and name) and selects it.
    pub(super) fn added(registry: &mut ServerRegistry, profile: &Profile) -> Result<(), String> {
        let id = registry.upsert(
            Stored {
                origin: profile.origin.clone(),
                token: profile.token.clone(),
            },
            None,
            None,
        )?;
        registry.selected = Some(id);
        Ok(())
    }

    /// Selects the server saved at `origin`; refused when none is.
    pub(super) fn selected(registry: &mut ServerRegistry, origin: &str) -> Result<(), String> {
        let index = position(registry, origin).ok_or("This server is no longer saved here.")?;
        registry.selected = Some(registry.servers[index].id);
        Ok(())
    }

    /// Removes the server saved at `origin`; when it was selected, the
    /// first one left is selected instead, if any. `false` when none was
    /// saved there.
    pub(super) fn removed(registry: &mut ServerRegistry, origin: &str) -> Result<bool, String> {
        let Some(index) = position(registry, origin) else {
            return Ok(false);
        };
        let id = registry.servers[index].id;
        if registry.selected == Some(id) {
            registry.selected = registry
                .servers
                .iter()
                .map(|server| server.id)
                .find(|other| *other != id);
        }
        registry.remove(id)?;
        Ok(true)
    }

    pub(super) fn load(store: &ProfileStore) -> Result<Option<Profile>, String> {
        Ok(in_use(&store.load()?))
    }

    pub(super) fn saved(store: &ProfileStore, origin: &str) -> Result<Option<Profile>, String> {
        let registry = store.load()?;
        Ok(position(&registry, origin).map(|index| of(&registry.servers[index].profile)))
    }

    pub(super) fn list(store: &ProfileStore) -> Result<Saved, String> {
        Ok(listed(&store.load()?))
    }

    pub(crate) fn save(store: &ProfileStore, profile: &Profile) -> Result<(), String> {
        let mut registry = store.load()?;
        added(&mut registry, profile)?;
        store.save(&registry)
    }

    pub(super) fn activate(store: &ProfileStore, origin: &str) -> Result<(), String> {
        let mut registry = store.load()?;
        selected(&mut registry, origin)?;
        store.save(&registry)
    }

    pub(super) fn forget(store: &ProfileStore, origin: &str) -> Result<Option<Profile>, String> {
        let mut registry = store.load()?;
        let id = position(&registry, origin).map(|index| registry.servers[index].id);
        if removed(&mut registry, origin)? {
            store.save(&registry)?;
        }
        // Its saved pages go with it, as the GPUI app does.
        if let Some(id) = id {
            else_client::saved_conversations::SavedConversations::forget(
                &store.saved_conversations_dir(id),
            )?;
        }
        // What is in use now, as the file holds it.
        load(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_server_keeps_its_pages_where_the_gpui_app_does_and_forgetting_it_removes_them() {
        let dir = private_dir();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let profile = registry_profile("https://home.example", 'A');
        desktop::save(&store, &profile).unwrap();
        let id = store.load().unwrap().servers[0].id;
        let bot = uuid::Uuid::from_u128(7);
        let page = r#"{"event_cursor":"srv:bot:1","items":[],"turns":[],
            "activity":{"phase":"idle","active_turn_id":null,"queued_count":0}}"#;
        let pages = pages_in(&store, &profile.origin).unwrap();
        pages.save(bot, page, pages.ticket()).unwrap();
        let file = dir
            .path()
            .join(format!("desktop.{id}.conversations"))
            .join("https_3a_2f_2fhome_2eexample")
            .join(format!("{bot}.json"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), page);
        assert!(pages_in(&store, &Origin::parse("https://other.example").unwrap()).is_none());
        desktop::forget(&store, "https://home.example").unwrap();
        assert!(!file.exists());
    }

    fn registry_profile(origin: &str, key: char) -> Profile {
        Profile::parse(origin, &key.to_string().repeat(43)).unwrap()
    }

    fn private_dir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    #[test]
    fn the_desktop_registry_adds_selects_and_removes_servers_by_origin() {
        use else_client::registry::ServerRegistry;
        let mut registry = ServerRegistry::default();
        desktop::added(
            &mut registry,
            &registry_profile("https://home.example", 'A'),
        )
        .unwrap();
        desktop::added(&mut registry, &registry_profile("https://vps.example", 'A')).unwrap();
        let home = registry.servers[0].id;
        assert_eq!(
            desktop::listed(&registry),
            Saved {
                origins: vec!["https://home.example".into(), "https://vps.example".into()],
                active: Some("https://vps.example".into()),
            }
        );
        // The same origin again: its new key, same id and place.
        desktop::added(
            &mut registry,
            &registry_profile("https://home.example", 'B'),
        )
        .unwrap();
        assert_eq!(registry.servers.len(), 2);
        assert_eq!(registry.servers[0].id, home);
        assert_eq!(registry.selected, Some(home));
        assert_eq!(
            desktop::in_use(&registry),
            Some(registry_profile("https://home.example", 'B'))
        );
        desktop::selected(&mut registry, "https://vps.example").unwrap();
        assert_eq!(
            desktop::listed(&registry).active.as_deref(),
            Some("https://vps.example")
        );
        // Rejected: no server is saved there; nothing changes.
        let before = registry.clone();
        assert_eq!(
            desktop::selected(&mut registry, "https://gone.example"),
            Err("This server is no longer saved here.".into())
        );
        assert_eq!(registry, before);
        assert_eq!(
            desktop::removed(&mut registry, "https://gone.example"),
            Ok(false)
        );
        assert_eq!(registry, before);
        // Removing the selected one selects the first left.
        assert_eq!(
            desktop::removed(&mut registry, "https://vps.example"),
            Ok(true)
        );
        assert_eq!(registry.selected, Some(home));
        assert_eq!(
            desktop::removed(&mut registry, "https://home.example"),
            Ok(true)
        );
        assert_eq!(registry, ServerRegistry::default());
        assert_eq!(desktop::in_use(&registry), None);
    }

    #[test]
    fn the_desktop_registry_keeps_what_the_gpui_desktop_saved() {
        let dir = private_dir();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let written = format!(
            r#"{{"schema_version":1,"selected":"0d6f8e4b-3c1a-4e7f-8b2d-5a9c1e3f7b60","servers":[{{"id":"6f1c2a52-8c0e-4c55-9d1e-0b9f3c8d2a41","name":"This computer","origin":"http://127.0.0.1:7878","owner_token":"{a}"}},{{"id":"0d6f8e4b-3c1a-4e7f-8b2d-5a9c1e3f7b60","name":"Studio","origin":"https://studio.example.com","owner_token":"{b}"}}]}}"#,
            a = "A".repeat(43),
            b = "B".repeat(43)
        );
        std::fs::write(store.registry_path(), &written).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                store.registry_path(),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        assert_eq!(
            desktop::load(&store).unwrap(),
            Some(registry_profile("https://studio.example.com", 'B'))
        );
        assert_eq!(
            desktop::list(&store).unwrap(),
            Saved {
                origins: vec![
                    "http://127.0.0.1:7878".into(),
                    "https://studio.example.com".into()
                ],
                active: Some("https://studio.example.com".into()),
            }
        );
        desktop::activate(&store, "http://127.0.0.1:7878").unwrap();
        desktop::save(&store, &registry_profile("https://lab.example.com", 'C')).unwrap();
        // Ids and names survive; the new server gets the desktop's name.
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(store.registry_path()).unwrap()).unwrap();
        let names: Vec<_> = raw["servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|server| {
                (
                    server["id"].as_str().unwrap().len(),
                    server["name"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                (36, "This computer"),
                (36, "Studio"),
                (36, "lab.example.com")
            ]
        );
        assert_eq!(
            raw["servers"][0]["id"],
            "6f1c2a52-8c0e-4c55-9d1e-0b9f3c8d2a41"
        );
        assert_eq!(
            desktop::forget(&store, "https://lab.example.com").unwrap(),
            Some(registry_profile("http://127.0.0.1:7878", 'A'))
        );
        assert_eq!(
            desktop::saved(&store, "https://studio.example.com").unwrap(),
            Some(registry_profile("https://studio.example.com", 'B'))
        );
        assert_eq!(
            desktop::saved(&store, "https://lab.example.com").unwrap(),
            None
        );
    }

    #[test]
    fn an_unreadable_desktop_registry_is_refused_and_left_alone() {
        let dir = private_dir();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let written = r#"{"schema_version":2,"selected":null,"servers":[]}"#;
        std::fs::write(store.registry_path(), written).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                store.registry_path(),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        assert!(
            desktop::load(&store)
                .unwrap_err()
                .contains("unsupported schema 2")
        );
        assert!(
            desktop::save(&store, &registry_profile("https://lab.example.com", 'C'))
                .unwrap_err()
                .contains("unsupported schema 2")
        );
        assert_eq!(
            std::fs::read_to_string(store.registry_path()).unwrap(),
            written
        );
    }

    #[test]
    fn the_registry_is_chosen_once() {
        let mut chosen = None;
        choose(&mut chosen, std::path::Path::new("/a/desktop.json")).unwrap();
        choose(&mut chosen, std::path::Path::new("/a/desktop.json")).unwrap();
        assert_eq!(
            choose(&mut chosen, std::path::Path::new("/b/desktop.json")),
            Err("This app already keeps its servers in /a/desktop.json.".into())
        );
        assert_eq!(
            chosen.unwrap().path(),
            std::path::Path::new("/a/desktop.json")
        );
    }

    #[test]
    fn removing_the_server_in_use_moves_to_the_first_one_left() {
        let mut saved = Saved::default();
        saved.select("https://home.example");
        saved.select("https://vps.example");
        saved.select("https://home.example");
        assert_eq!(
            saved.origins,
            ["https://home.example", "https://vps.example"]
        );
        assert_eq!(saved.active.as_deref(), Some("https://home.example"));
        saved.remove("https://home.example");
        assert_eq!(saved.active.as_deref(), Some("https://vps.example"));
        saved.select("https://lab.example");
        saved.remove("https://vps.example");
        assert_eq!(saved.active.as_deref(), Some("https://lab.example"));
        saved.remove("https://lab.example");
        assert_eq!(saved, Saved::default());
    }

    #[test]
    fn bare_tailscale_and_loopback_addresses_use_http_and_others_https() {
        assert_eq!(
            Origin::parse("100.93.170.39:7878").unwrap().as_str(),
            "http://100.93.170.39:7878"
        );
        assert_eq!(
            Origin::parse("127.0.0.1:7878").unwrap().as_str(),
            "http://127.0.0.1:7878"
        );
        assert_eq!(
            Origin::parse("else.example.com/").unwrap().as_str(),
            "https://else.example.com"
        );
    }

    #[test]
    fn plain_http_to_a_public_host_is_refused() {
        assert!(Origin::parse("http://192.168.1.4:7878").is_err());
        assert!(Origin::parse("http://else.example.com").is_err());
    }

    #[test]
    fn paths_and_credentials_are_refused() {
        assert!(Origin::parse("https://else.example.com/api").is_err());
        assert!(Origin::parse("https://me:pw@else.example.com").is_err());
    }

    #[test]
    fn ws_url_follows_the_scheme() {
        assert_eq!(
            Origin::parse("https://else.example.com").unwrap().ws_url(),
            "wss://else.example.com/v1/ws"
        );
        assert_eq!(
            Origin::parse("100.93.170.39:7878").unwrap().ws_url(),
            "ws://100.93.170.39:7878/v1/ws"
        );
    }

    #[test]
    fn the_key_must_be_43_url_safe_characters() {
        assert!(OwnerToken::parse(&"a".repeat(43)).is_ok());
        assert!(OwnerToken::parse(&"a".repeat(42)).is_err());
        assert!(OwnerToken::parse(&format!("{}+", "a".repeat(42))).is_err());
        assert_eq!(
            format!("{:?}", OwnerToken::parse(&"a".repeat(43)).unwrap()),
            "OwnerToken(<redacted>)"
        );
    }
}
