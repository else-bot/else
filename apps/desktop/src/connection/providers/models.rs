use std::collections::BTreeSet;

use else_wire::provider_access::ProviderAccess;

#[derive(Default, PartialEq, Eq)]
pub(super) struct Overrides {
    pub added: BTreeSet<String>,
    pub removed: BTreeSet<String>,
}

impl Overrides {
    pub fn new(provider: &ProviderAccess) -> Self {
        let Some(proxy) = &provider.proxy else {
            return Self::default();
        };
        Self {
            added: proxy.added_models.iter().cloned().collect(),
            removed: proxy.removed_models.iter().cloned().collect(),
        }
    }

    fn shows(&self, model: &str, saved: &ProviderAccess) -> bool {
        if self.added.contains(model) {
            return true;
        }
        // The server already applied its family rule. Recover the default from
        // its preview and the saved overrides so the desktop uses that rule too.
        let own_family = saved
            .proxy
            .as_ref()
            .is_some_and(|proxy| proxy.removed_models.iter().any(|id| id == model))
            || (saved.shown_models.iter().any(|id| id == model)
                && saved
                    .proxy
                    .as_ref()
                    .is_none_or(|proxy| !proxy.added_models.iter().any(|id| id == model)));
        own_family && !self.removed.contains(model)
    }

    pub fn shown<'a>(&'a self, saved: &'a ProviderAccess) -> impl Iterator<Item = &'a str> {
        let known =
            |id: &&String| saved.listed_models.contains(id) || saved.shown_models.contains(id);
        saved
            .listed_models
            .iter()
            .chain(
                saved
                    .shown_models
                    .iter()
                    .filter(|id| !saved.listed_models.contains(id)),
            )
            .chain(self.added.iter().filter(move |id| !known(id)))
            .map(String::as_str)
            .filter(|model| self.shows(model, saved))
    }

    pub fn hidden<'a>(&'a self, saved: &'a ProviderAccess) -> impl Iterator<Item = &'a str> {
        saved
            .listed_models
            .iter()
            .map(String::as_str)
            .filter(|model| !self.shows(model, saved))
    }

    /// Show `model`, listed or typed: a gateway may serve models the CLI
    /// does not list, such as another family's behind Claude Code.
    pub fn add(&mut self, model: &str, saved: &ProviderAccess) {
        let model = model.trim();
        if model.is_empty()
            || model.contains(char::is_whitespace)
            || self.shown(saved).any(|id| id == model)
        {
            return;
        }
        if !self.removed.remove(model) {
            self.added.insert(model.to_owned());
        }
    }

    pub fn remove(&mut self, model: &str, saved: &ProviderAccess) {
        if self.shown(saved).any(|id| id == model) && !self.added.remove(model) {
            self.removed.insert(model.to_owned());
        }
    }

    /// A model this draft adds, which a connection test should try: it may
    /// be the only one the gateway serves.
    pub fn newly_added<'a>(&'a self, saved: &ProviderAccess) -> Option<&'a str> {
        let before = Self::new(saved);
        self.added
            .iter()
            .find(|id| !before.added.contains(*id))
            .map(String::as_str)
    }

    pub fn dirty(&self, saved: &ProviderAccess) -> bool {
        self != &Self::new(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::provider_access::{Credential, Mode, Proxy, Switch};

    fn provider() -> ProviderAccess {
        ProviderAccess {
            provider: "codex".into(),
            label: "Codex".into(),
            proxy_supported: true,
            mode: Mode::Direct,
            switch: Some(Switch::On),
            proxy: Some(Proxy {
                base_url: "http://127.0.0.1:8317".into(),
                credential: Credential {
                    entry: "gateway".into(),
                    variable: "API_KEY".into(),
                },
                added_models: vec!["claude-sonnet".into()],
                removed_models: vec!["gpt-4".into()],
            }),
            revision: 1,
            available: true,
            unavailable_reason: None,
            listed_models: ["gpt-5", "gpt-4", "claude-sonnet", "grok-4"]
                .map(String::from)
                .into(),
            shown_models: ["gpt-5", "claude-sonnet"].map(String::from).into(),
            url_hint: String::new(),
            family_hint: String::new(),
        }
    }

    #[test]
    fn hides_and_restores_models_from_the_providers_family() {
        let saved = provider();
        let mut edits = Overrides::new(&saved);

        assert_eq!(
            edits.shown(&saved).collect::<Vec<_>>(),
            ["gpt-5", "claude-sonnet"]
        );
        assert_eq!(
            edits.hidden(&saved).collect::<Vec<_>>(),
            ["gpt-4", "grok-4"]
        );
        edits.remove("gpt-5", &saved);
        assert_eq!(edits.shown(&saved).collect::<Vec<_>>(), ["claude-sonnet"]);
        assert_eq!(
            edits.removed.iter().map(String::as_str).collect::<Vec<_>>(),
            ["gpt-4", "gpt-5"]
        );
        edits.add("gpt-4", &saved);
        assert_eq!(
            edits.shown(&saved).collect::<Vec<_>>(),
            ["gpt-4", "claude-sonnet"]
        );
        assert_eq!(
            edits.removed.iter().map(String::as_str).collect::<Vec<_>>(),
            ["gpt-5"]
        );
        assert_eq!(
            edits.added.iter().map(String::as_str).collect::<Vec<_>>(),
            ["claude-sonnet"]
        );
    }

    #[test]
    fn adds_and_drops_cross_family_models_without_excluding_them() {
        let saved = provider();
        let mut edits = Overrides::new(&saved);

        edits.add("grok-4", &saved);
        assert_eq!(
            edits.shown(&saved).collect::<Vec<_>>(),
            ["gpt-5", "claude-sonnet", "grok-4"]
        );
        assert_eq!(
            edits.added.iter().map(String::as_str).collect::<Vec<_>>(),
            ["claude-sonnet", "grok-4"]
        );
        edits.remove("claude-sonnet", &saved);
        assert_eq!(edits.shown(&saved).collect::<Vec<_>>(), ["gpt-5", "grok-4"]);
        assert_eq!(
            edits.added.iter().map(String::as_str).collect::<Vec<_>>(),
            ["grok-4"]
        );
        assert_eq!(
            edits.removed.iter().map(String::as_str).collect::<Vec<_>>(),
            ["gpt-4"]
        );
    }

    #[test]
    fn a_typed_model_is_added_and_undo_clears_the_draft() {
        let saved = provider();
        let mut edits = Overrides::new(&saved);

        edits.add("gpt-5", &saved);
        edits.add(" ", &saved);
        edits.add("two words", &saved);
        edits.remove("grok-4", &saved);
        assert!(!edits.dirty(&saved));
        assert_eq!(edits.newly_added(&saved), None, "claude-sonnet was saved");
        edits.add(" claude-opus-5-5 ", &saved);
        assert_eq!(edits.newly_added(&saved), Some("claude-opus-5-5"));
        assert_eq!(
            edits.shown(&saved).collect::<Vec<_>>(),
            ["gpt-5", "claude-sonnet", "claude-opus-5-5"]
        );
        assert!(edits.dirty(&saved));
        edits.remove("claude-opus-5-5", &saved);
        assert!(!edits.dirty(&saved));
        edits.remove("claude-sonnet", &saved);
        assert!(edits.dirty(&saved));
        edits.add("claude-sonnet", &saved);
        assert!(!edits.dirty(&saved));
    }

    #[test]
    fn a_saved_model_can_be_removed_after_it_leaves_the_catalog() {
        let mut saved = provider();
        saved.listed_models.retain(|model| model != "claude-sonnet");
        let mut edits = Overrides::new(&saved);

        assert_eq!(
            edits.shown(&saved).collect::<Vec<_>>(),
            ["gpt-5", "claude-sonnet"]
        );
        edits.remove("claude-sonnet", &saved);
        assert_eq!(edits.shown(&saved).collect::<Vec<_>>(), ["gpt-5"]);
        assert!(edits.added.is_empty());
        assert_eq!(
            edits.hidden(&saved).collect::<Vec<_>>(),
            ["gpt-4", "grok-4"]
        );
    }
}
