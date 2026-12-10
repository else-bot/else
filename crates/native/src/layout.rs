//! The window's layout for the server in use: the panes' widths, the
//! folded sections, the bot to reopen, the rules and models the owner has
//! seen, and a Create bot request whose outcome is unknown. On the desktop
//! it is the GPUI app's `desktop.<id>.layout.json`
//! ([`else_client::preferences`]), so an upgrade keeps it; without the
//! desktop's registry (the phone) it lives in memory for the session.
//!
//! Each change is a named transition here; a save that fails keeps the
//! change for the session, except a pending create, which must be on disk
//! before its request is sent.

use std::collections::HashSet;

use else_client::preferences::Preferences;
use else_wire::rules::RulesFile;
use else_wire::settings::ProviderInfo;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::CreateBotRequest;
use crate::ids::parse_id;
use crate::server::{Origin, ProfileStore};

/// The layout and the server whose it is.
#[derive(Clone, Default)]
struct Held {
    /// The origin it was read for; none before a server is used.
    origin: Option<String>,
    prefs: Preferences,
}

fn held() -> Signal<Held> {
    global::<Held>()
}

/// Reads the layout of the server at `origin`, now in use: its own file in
/// the desktop's registry (the legacy layout copied once to the server
/// saved before layouts were per server), else a fresh one in memory.
pub(crate) fn load(origin: &Origin) {
    let prefs = crate::server::registry()
        .and_then(|store| read(&store, origin))
        .unwrap_or_default();
    held().set(Held {
        origin: Some(origin.as_str().to_owned()),
        prefs,
    });
}

fn read(store: &ProfileStore, origin: &Origin) -> Option<Preferences> {
    let registry = store.load().ok()?;
    let server = registry
        .servers
        .iter()
        .find(|server| server.profile.origin == *origin)?;
    let legacy = registry.legacy_server == Some(server.id);
    Some(Preferences::load_for_server(store, server.id, legacy))
}

/// Applies `change`; when it says something changed, saves the layout.
/// A save that fails keeps the change for this session.
fn change(change: impl FnOnce(&mut Preferences) -> bool) {
    held().update(|held| {
        if change(&mut held.prefs) {
            let _ = held.prefs.save();
        }
    });
}

/// What the panes and the list read, tracked.
pub(crate) fn with<R>(f: impl FnOnce(&Preferences) -> R) -> R {
    held().with(|held| f(&held.prefs))
}

/// The sections folded away, tracked.
pub(crate) fn collapsed() -> HashSet<Option<Uuid>> {
    with(|prefs| prefs.collapsed.clone())
}

/// Folds a section away or opens it again.
pub(crate) fn toggle_collapsed(section: Option<Uuid>) {
    change(|prefs| {
        prefs.toggle_collapsed(section);
        true
    });
}

/// The rules of `bot` were read: the first read counts as seen.
pub(crate) fn rules_read(bot: Uuid, version: i64) {
    change(|prefs| prefs.first_rules_read(bot, version));
}

/// The owner opened `bot`'s rules at `version`.
pub(crate) fn mark_rules_seen(bot: Uuid, version: i64) {
    change(|prefs| prefs.mark_rules_seen(bot, version));
}

/// How many of `bot`'s rules changed since the owner last looked, tracked.
pub(crate) fn rules_fresh(bot: Uuid, file: &RulesFile) -> usize {
    with(|prefs| prefs.rules_fresh(bot, file))
}

/// Whether the rule `title` is marked changed on the Rules page, tracked.
pub(crate) fn rule_fresh(bot: Uuid, file: &RulesFile, title: &str) -> bool {
    with(|prefs| prefs.rule_fresh(bot, file, title))
}

/// The models listed since the owner last opened a model picker, marking
/// them all seen.
pub(crate) fn see_models(providers: &[ProviderInfo]) -> HashSet<(String, String)> {
    let mut new = HashSet::new();
    change(|prefs| {
        let before = prefs.models_seen.clone();
        new = prefs.see_listed(providers);
        prefs.models_seen != before
    });
    new
}

/// The create sent to the server in use whose outcome is unknown.
pub(crate) fn pending_create() -> Option<CreateBotRequest> {
    held().with_untracked(|held| {
        let origin = held.origin.as_deref()?;
        held.prefs.pending_create(origin).cloned()
    })
}

/// Records `request` before it is sent; an error when it could not be
/// saved, and then it must not be sent. Without the desktop's registry
/// (the phone) it is kept for the session.
pub(crate) fn remember_create(request: CreateBotRequest) -> Result<(), String> {
    let mut result = Ok(());
    held().update(|held| {
        let Some(origin) = held.origin.clone() else {
            result = Err("No server is in use.".to_owned());
            return;
        };
        if crate::server::registry().is_none() {
            held.prefs.pending_creates.insert(origin, request);
            return;
        }
        result = held.prefs.remember_create(&origin, request);
    });
    result.map_err(|err| format!("Couldn't save the request before sending it. {err}"))
}

/// The create with `request_id` applied or was refused: it is no longer
/// resent. A later create's record stays.
pub(crate) fn forget_create(request_id: Uuid) {
    change(|prefs| {
        let Some(origin) = prefs
            .pending_creates
            .iter()
            .find(|(_, pending)| pending.request_id == request_id)
            .map(|(origin, _)| origin.clone())
        else {
            return false;
        };
        prefs.forget_create(&origin, request_id)
    });
}

/// The panes' widths and the bot to reopen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct LayoutState {
    /// The sidebar's width, 180 to 420.
    pub sidebar_width: f64,
    /// The details panel's width, 280 to 560.
    pub details_width: f64,
    /// The bot the owner last opened on this server.
    pub last_bot: Option<String>,
}

/// The server in use's window layout, kept per server.
#[module]
pub struct Layout;

#[module]
impl Layout {
    /// The panes' widths and the bot to reopen, live.
    pub fn state(_cx: &mut ModuleCx) -> Memo<LayoutState> {
        computed(|| {
            with(|prefs| LayoutState {
                sidebar_width: f64::from(prefs.sidebar_width),
                details_width: f64::from(prefs.details_width),
                last_bot: prefs.last_bot.map(|id| id.to_string()),
            })
        })
    }

    /// Keeps the width a drag left the sidebar at, within its range.
    pub fn set_sidebar_width(width: f64, _cx: &mut ModuleCx) {
        let width = width as f32;
        change(|prefs| {
            let before = prefs.sidebar_width;
            prefs.set_widths(Some(width), None);
            prefs.sidebar_width != before
        });
    }

    /// Keeps the width a drag left the details panel at, within its range.
    pub fn set_details_width(width: f64, _cx: &mut ModuleCx) {
        let width = width as f32;
        change(|prefs| {
            let before = prefs.details_width;
            prefs.set_widths(None, Some(width));
            prefs.details_width != before
        });
    }

    /// Remembers `bot` as the one to reopen on this server.
    pub fn set_last_bot(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        change(|prefs| prefs.set_last_bot(Some(bot)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Profile;
    use nsh_core::element::Runtime;

    fn request(id: u128) -> CreateBotRequest {
        CreateBotRequest {
            request_id: Uuid::from_u128(id),
            name: "Research".into(),
            profile: None,
            category_id: None,
            avatar: None,
        }
    }

    #[test]
    fn a_server_without_the_registry_keeps_its_layout_in_memory() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let profile = Profile::parse("http://127.0.0.1:7878", &"A".repeat(43)).unwrap();
        load(&profile.origin);
        toggle_collapsed(Some(Uuid::from_u128(3)));
        assert_eq!(collapsed(), HashSet::from([Some(Uuid::from_u128(3))]));
        remember_create(request(7)).unwrap();
        assert_eq!(
            pending_create().map(|r| r.request_id),
            Some(Uuid::from_u128(7))
        );
        forget_create(Uuid::from_u128(8));
        assert!(pending_create().is_some(), "another create's outcome");
        forget_create(Uuid::from_u128(7));
        assert_eq!(pending_create(), None);
        // Another server starts with its own layout.
        let other = Profile::parse("http://127.0.0.1:7879", &"A".repeat(43)).unwrap();
        load(&other.origin);
        assert!(collapsed().is_empty());
    }

    #[test]
    fn a_registry_server_reads_and_writes_its_own_layout_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = ProfileStore::at(dir.path().join("desktop.json"));
        let profile = Profile::parse("https://home.example", &"A".repeat(43)).unwrap();
        crate::server::desktop::save(&store, &profile).unwrap();
        let id = store.load().unwrap().servers[0].id;
        let mut prefs = read(&store, &profile.origin).unwrap();
        prefs.set_widths(Some(300.), None);
        prefs.save().unwrap();
        assert!(
            dir.path()
                .join(format!("desktop.{id}.layout.json"))
                .exists()
        );
        assert_eq!(read(&store, &profile.origin).unwrap().sidebar_width, 300.);
        let elsewhere = Origin::parse("https://other.example").unwrap();
        assert!(read(&store, &elsewhere).is_none());
    }
}
