//! The desktop's layout for one saved server (`desktop.<id>.layout.json`
//! beside the profile, see [`crate::registry::ProfileStore`]): the panes'
//! widths, the folded sections, the rules and models the owner has seen,
//! the bot to reopen, and a Create bot request whose outcome is unknown.
//! Both desktop apps read and write the same file, so an upgrade keeps it;
//! `desktop.layout.json` is the layout from before it was per server,
//! copied once to the server that was saved then.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use else_wire::rules::RulesFile;
use else_wire::settings::{Capabilities, ProviderInfo};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

/// The sidebar's narrowest and widest.
pub const SIDEBAR_WIDTHS: (f32, f32) = (180., 420.);
/// The details panel's narrowest and widest.
pub const DETAILS_WIDTHS: (f32, f32) = (280., 560.);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    #[serde(skip)]
    path: Option<PathBuf>,
    pub sidebar_width: f32,
    pub details_width: f32,
    /// The category order from before the server kept it; sent to the
    /// server once, then cleared.
    pub category_order: Vec<Uuid>,
    pub collapsed: HashSet<Option<Uuid>>,
    /// The rules version the owner last opened, per bot.
    pub rules_seen: HashMap<Uuid, i64>,
    /// The models the owner has seen in a model picker, per provider.
    pub models_seen: HashMap<String, HashSet<String>>,
    /// The bot the owner last opened on this server, reopened at launch.
    pub last_bot: Option<Uuid>,
    /// The Create bot request sent and not yet known to have applied or
    /// failed, per origin, so a saved server pointed elsewhere neither
    /// replays nor replaces it. It outlives the dialog, a changed owner key
    /// and a restart, so the next Create resends it under the same request
    /// ID. Unreadable reads as none, keeping the layout.
    #[serde(deserialize_with = "lenient")]
    pub pending_creates: HashMap<String, crate::api::CreateBotRequest>,
}

fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            path: None,
            sidebar_width: 240.,
            details_width: 336.,
            category_order: Vec::new(),
            collapsed: HashSet::new(),
            rules_seen: HashMap::new(),
            models_seen: HashMap::new(),
            last_bot: None,
            pending_creates: HashMap::new(),
        }
    }
}

impl Preferences {
    pub fn load(path: PathBuf) -> Self {
        let mut saved: Self = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        saved.path = Some(path);
        saved.sidebar_width = saved
            .sidebar_width
            .clamp(SIDEBAR_WIDTHS.0, SIDEBAR_WIDTHS.1);
        saved.details_width = saved
            .details_width
            .clamp(DETAILS_WIDTHS.0, DETAILS_WIDTHS.1);
        saved
    }

    pub fn load_for_server(store: &crate::registry::ProfileStore, id: Uuid, legacy: bool) -> Self {
        let path = store.server_preferences_path(id);
        let missing = matches!(
            std::fs::symlink_metadata(&path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound
        );
        if legacy && missing {
            let mut saved = Self::load(store.preferences_path());
            saved.path = Some(path);
            let _ = saved.save();
            saved
        } else {
            Self::load(path)
        }
    }

    /// The (provider, model) pairs listed since the owner last opened a
    /// model picker, marking every listed model seen. A provider seen for
    /// the first time has none, so a new install shows no badges.
    pub fn see_models(&mut self, caps: &Capabilities) -> HashSet<(String, String)> {
        self.see_listed(&caps.providers)
    }

    /// [`Self::see_models`] for the providers a picker lists.
    pub fn see_listed(&mut self, providers: &[ProviderInfo]) -> HashSet<(String, String)> {
        let mut new = HashSet::new();
        for provider in providers {
            let listed = provider.catalog.models.iter().map(|model| model.id.clone());
            match self.models_seen.get_mut(&provider.state.id) {
                Some(seen) => {
                    for model in listed {
                        if seen.insert(model.clone()) {
                            new.insert((provider.state.id.clone(), model));
                        }
                    }
                }
                None => {
                    self.models_seen
                        .insert(provider.state.id.clone(), listed.collect());
                }
            }
        }
        new
    }

    /// Sets the panes' widths a drag left them at, within their ranges.
    pub fn set_widths(&mut self, sidebar: Option<f32>, details: Option<f32>) {
        if let Some(width) = sidebar.filter(|w| w.is_finite()) {
            self.sidebar_width = width.clamp(SIDEBAR_WIDTHS.0, SIDEBAR_WIDTHS.1);
        }
        if let Some(width) = details.filter(|w| w.is_finite()) {
            self.details_width = width.clamp(DETAILS_WIDTHS.0, DETAILS_WIDTHS.1);
        }
    }

    /// Folds a section away (`None` is the bots in no category), or opens
    /// it again.
    pub fn toggle_collapsed(&mut self, section: Option<Uuid>) {
        if !self.collapsed.remove(&section) {
            self.collapsed.insert(section);
        }
    }

    /// The bot rules changed in since the owner last looked: how many of
    /// its rules are new or changed. A bot whose rules were never looked
    /// at has none.
    pub fn rules_fresh(&self, bot: Uuid, file: &RulesFile) -> usize {
        let seen = self.rules_seen.get(&bot).copied().unwrap_or(file.version);
        let changed = file.changed_since(seen);
        file.sections
            .iter()
            .filter(|section| changed.contains(&section.title.to_lowercase()))
            .count()
    }

    /// Whether `title`'s rule changed since the owner last looked, as the
    /// Rules page marks it: the newest change always, older ones while
    /// unseen.
    pub fn rule_fresh(&self, bot: Uuid, file: &RulesFile, title: &str) -> bool {
        let seen = self.rules_seen.get(&bot).copied().unwrap_or(0);
        let latest = file.history.first().map_or(0, |v| v.version);
        let title = title.to_lowercase();
        file.history
            .iter()
            .filter(|v| v.version == latest || v.version > seen)
            .any(|v| v.section.to_lowercase() == title)
    }

    /// The first read of a bot's rules: what it holds now counts as seen.
    /// Whether that changed anything to save.
    pub fn first_rules_read(&mut self, bot: Uuid, version: i64) -> bool {
        match self.rules_seen.entry(bot) {
            std::collections::hash_map::Entry::Vacant(seen) => {
                seen.insert(version);
                true
            }
            std::collections::hash_map::Entry::Occupied(_) => false,
        }
    }

    /// The owner opened the rules at `version`. Whether that changed
    /// anything to save.
    pub fn mark_rules_seen(&mut self, bot: Uuid, version: i64) -> bool {
        self.rules_seen.insert(bot, version) != Some(version)
    }

    /// The bot to reopen at launch. Whether that changed anything to save.
    pub fn set_last_bot(&mut self, bot: Option<Uuid>) -> bool {
        if bot.is_none() || self.last_bot == bot {
            return false;
        }
        self.last_bot = bot;
        true
    }

    /// The create sent to `origin` whose outcome is not yet known.
    pub fn pending_create(&self, origin: &str) -> Option<&crate::api::CreateBotRequest> {
        self.pending_creates.get(origin)
    }

    /// Records `request` as sent to `origin`, saved before it is sent: a
    /// restart or a new owner key reads it back and resends it under the
    /// same request ID. When saving fails nothing is kept, and the request
    /// must not be sent.
    pub fn remember_create(
        &mut self,
        origin: &str,
        request: crate::api::CreateBotRequest,
    ) -> Result<(), String> {
        let previous = self.pending_creates.insert(origin.to_owned(), request);
        self.save().inspect_err(|_| match previous {
            Some(previous) => {
                self.pending_creates.insert(origin.to_owned(), previous);
            }
            None => {
                self.pending_creates.remove(origin);
            }
        })
    }

    /// Drops the create with `request_id` once its outcome is known; a
    /// later create's record is left alone. Whether one was dropped.
    pub fn forget_create(&mut self, origin: &str, request_id: Uuid) -> bool {
        if self
            .pending_creates
            .get(origin)
            .is_some_and(|pending| pending.request_id == request_id)
        {
            self.pending_creates.remove(origin);
            return true;
        }
        false
    }

    pub fn save(&self) -> Result<(), String> {
        let path = self
            .path
            .as_ref()
            .ok_or("The layout has no profile storage path.")?;
        let bytes =
            serde_json::to_vec(self).map_err(|err| format!("Could not serialize layout: {err}"))?;
        crate::registry::replace_private(path, &bytes)
            .map_err(|err| format!("Could not save layout: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_stay_beside_their_resolved_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let first =
            crate::registry::ProfileStore::at(dir.path().join("first.json")).preferences_path();
        let second =
            crate::registry::ProfileStore::at(dir.path().join("second.json")).preferences_path();
        let mut a = Preferences::load(first.clone());
        a.sidebar_width = 310.;
        a.save().unwrap();
        let mut b = Preferences::load(second.clone());
        assert_eq!(b.sidebar_width, 240.);
        b.sidebar_width = 390.;
        b.save().unwrap();
        assert_eq!(Preferences::load(first).sidebar_width, 310.);
        assert_eq!(Preferences::load(second).sidebar_width, 390.);
    }

    #[test]
    fn a_pending_create_survives_a_reload_under_its_request_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::registry::ProfileStore::at(dir.path().join("desktop.json"));
        let server = Uuid::new_v4();
        let request_id = Uuid::from_u128(706);
        let mut prefs = Preferences::load_for_server(&store, server, false);
        prefs.pending_creates.insert(
            "http://127.0.0.1:7879".into(),
            crate::api::CreateBotRequest {
                request_id,
                name: "Research".into(),
                profile: None,
                category_id: None,
                avatar: None,
            },
        );
        prefs.save().unwrap();
        let reloaded = Preferences::load_for_server(&store, server, false);
        let pending = &reloaded.pending_creates["http://127.0.0.1:7879"];
        assert_eq!(pending.request_id, request_id);
        assert_eq!(pending.name, "Research");
    }

    #[test]
    fn an_unreadable_create_keeps_the_layout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        std::fs::write(
            &path,
            r#"{"sidebar_width":310,"pending_creates":{"http://a":{"name":7}}}"#,
        )
        .unwrap();
        let prefs = Preferences::load(path);
        assert_eq!(prefs.sidebar_width, 310.);
        assert!(prefs.pending_creates.is_empty());
    }

    #[test]
    fn legacy_layout_is_copied_only_to_its_original_server() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::registry::ProfileStore::at(dir.path().join("desktop.json"));
        let mut legacy = Preferences::load(store.preferences_path());
        let category = Uuid::new_v4();
        legacy.sidebar_width = 310.;
        legacy.category_order = vec![category];
        legacy.collapsed.insert(Some(category));
        legacy.save().unwrap();
        let original = std::fs::read(store.preferences_path()).unwrap();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let migrated = Preferences::load_for_server(&store, first, true);
        assert_eq!(migrated.sidebar_width, 310.);
        assert_eq!(migrated.category_order, [category]);
        assert!(migrated.collapsed.contains(&Some(category)));
        assert_eq!(std::fs::read(store.preferences_path()).unwrap(), original);
        legacy.category_order.clear();
        legacy.save().unwrap();
        assert_eq!(
            Preferences::load_for_server(&store, first, true).category_order,
            [category]
        );
        let mut unrelated = Preferences::load_for_server(&store, second, false);
        assert!(unrelated.category_order.is_empty());
        assert!(unrelated.collapsed.is_empty());
        unrelated.category_order = vec![Uuid::new_v4()];
        unrelated.save().unwrap();
        assert_eq!(
            Preferences::load_for_server(&store, first, true).category_order,
            [category]
        );
        assert_eq!(
            Preferences::load_for_server(&store, second, false).category_order,
            unrelated.category_order
        );
    }

    #[test]
    fn models_listed_since_the_last_picker_are_new_once() {
        let caps = |models: &[&str]| -> Capabilities {
            serde_json::from_value(serde_json::json!({
                "providers": [{ "id": "claude", "label": "Claude",
                    "catalog": { "models": models, "efforts": ["low"] } }],
                "limits": { "max_text_bytes": 1, "max_bot_name_chars": 1 },
            }))
            .unwrap()
        };
        let mut prefs = Preferences::default();
        assert!(
            prefs.see_models(&caps(&["claude-fable-5-1"])).is_empty(),
            "a first look marks nothing new"
        );
        let new = prefs.see_models(&caps(&["claude-fable-5-2", "claude-fable-5-1"]));
        assert_eq!(
            new,
            HashSet::from([("claude".to_owned(), "claude-fable-5-2".to_owned())])
        );
        assert!(prefs.see_models(&caps(&["claude-fable-5-2"])).is_empty());
    }

    #[test]
    fn preferences_round_trip() {
        let ids: Vec<_> = (1..=3).map(Uuid::from_u128).collect();
        let mut prefs = Preferences {
            category_order: ids.clone(),
            ..Default::default()
        };
        prefs.collapsed.extend([None, Some(ids[1])]);
        prefs.sidebar_width = 315.;
        prefs.details_width = 410.;
        let loaded: Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(loaded.category_order, prefs.category_order);
        assert_eq!(loaded.collapsed, prefs.collapsed);
        assert_eq!((loaded.sidebar_width, loaded.details_width), (315., 410.));
    }

    fn create(id: u128, name: &str) -> crate::api::CreateBotRequest {
        crate::api::CreateBotRequest {
            request_id: Uuid::from_u128(id),
            name: name.into(),
            profile: None,
            category_id: None,
            avatar: None,
        }
    }

    #[test]
    fn a_pending_create_is_forgotten_only_under_its_own_request_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop.1.layout.json");
        let mut prefs = Preferences::load(path.clone());
        prefs
            .remember_create("http://a", create(1, "Research"))
            .unwrap();
        // A later create's outcome does not drop this one.
        assert!(!prefs.forget_create("http://a", Uuid::from_u128(2)));
        assert!(!prefs.forget_create("http://b", Uuid::from_u128(1)));
        assert_eq!(
            Preferences::load(path.clone())
                .pending_create("http://a")
                .map(|r| r.request_id),
            Some(Uuid::from_u128(1))
        );
        assert!(prefs.forget_create("http://a", Uuid::from_u128(1)));
        assert_eq!(prefs.pending_create("http://a"), None);
    }

    #[test]
    fn a_create_that_cannot_be_saved_keeps_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = Preferences::load(dir.path().join("gone").join("layout.json"));
        prefs
            .pending_creates
            .insert("http://a".into(), create(1, "Old"));
        assert!(prefs.remember_create("http://a", create(2, "New")).is_err());
        assert_eq!(
            prefs.pending_creates["http://a"].request_id,
            Uuid::from_u128(1)
        );
        assert!(prefs.remember_create("http://b", create(3, "B")).is_err());
        assert_eq!(prefs.pending_create("http://b"), None);
    }

    #[test]
    fn dragged_widths_stay_in_their_ranges() {
        let mut prefs = Preferences::default();
        prefs.set_widths(Some(100.), Some(900.));
        assert_eq!((prefs.sidebar_width, prefs.details_width), (180., 560.));
        prefs.set_widths(Some(300.), None);
        assert_eq!((prefs.sidebar_width, prefs.details_width), (300., 560.));
        prefs.set_widths(Some(f32::NAN), Some(320.));
        assert_eq!((prefs.sidebar_width, prefs.details_width), (300., 320.));
    }

    #[test]
    fn the_last_bot_changes_only_to_another_bot() {
        let mut prefs = Preferences::default();
        assert!(prefs.set_last_bot(Some(Uuid::from_u128(1))));
        assert!(!prefs.set_last_bot(Some(Uuid::from_u128(1))));
        assert!(!prefs.set_last_bot(None), "a closed bot keeps the last one");
        assert_eq!(prefs.last_bot, Some(Uuid::from_u128(1)));
    }

    #[test]
    fn sections_fold_and_open_again() {
        let mut prefs = Preferences::default();
        prefs.toggle_collapsed(None);
        prefs.toggle_collapsed(Some(Uuid::from_u128(4)));
        assert_eq!(
            prefs.collapsed,
            HashSet::from([None, Some(Uuid::from_u128(4))])
        );
        prefs.toggle_collapsed(None);
        assert_eq!(prefs.collapsed, HashSet::from([Some(Uuid::from_u128(4))]));
    }

    fn rules() -> RulesFile {
        let version = |version: i64, section: &str, change: &str| {
            serde_json::json!({
                "version": version, "section": section, "change": change,
                "owner_words": "", "author": "bot", "restored_from": null,
                "diff": [], "created_at": "2026-12-01T09:00:00Z",
            })
        };
        serde_json::from_value(serde_json::json!({
            "version": 3,
            "markdown": "## Mail\n\n## Build\n",
            "sections": [
                { "title": "Mail", "body": "Sort it." },
                { "title": "Build", "body": "Watch it." },
            ],
            "history": [
                version(3, "Build", "changed"),
                version(2, "Mail", "added"),
                version(1, "Build", "added"),
            ],
        }))
        .unwrap()
    }

    #[test]
    fn rules_changed_since_the_owner_looked_are_fresh_until_seen() {
        let bot = Uuid::from_u128(9);
        let mut prefs = Preferences::default();
        let file = rules();
        assert_eq!(prefs.rules_fresh(bot, &file), 0, "never looked: none");
        assert!(prefs.first_rules_read(bot, 1));
        assert!(!prefs.first_rules_read(bot, 3), "the first read only");
        assert_eq!(prefs.rules_fresh(bot, &file), 2);
        assert!(prefs.rule_fresh(bot, &file, "mail"));
        assert!(prefs.mark_rules_seen(bot, 3));
        assert!(!prefs.mark_rules_seen(bot, 3));
        assert_eq!(prefs.rules_fresh(bot, &file), 0);
        assert!(!prefs.rule_fresh(bot, &file, "Mail"));
        assert!(
            prefs.rule_fresh(bot, &file, "Build"),
            "the newest change stays marked"
        );
    }
}
