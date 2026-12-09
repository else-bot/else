//! New Bot's provider and model: the server's providers as the form
//! loads them, the profile it shows and the one it creates the bot with,
//! and the Model row's wording.

use else_wire::settings::{ProfileChoice, ProviderInfo};

/// What the Model row says and whether it opens the picker, from the
/// server's providers (none while they load, `Err` when they failed) and
/// the profile picked.
pub fn model_detail(
    providers: Option<Result<&[ProviderInfo], ()>>,
    picked: Option<&ProfileChoice>,
) -> (String, bool) {
    match (providers, picked) {
        (None, _) => ("Loading…".to_owned(), false),
        (Some(Err(())), _) => ("The server's default".to_owned(), false),
        (Some(Ok(providers)), Some(choice)) => (super::model::summary(providers, choice), true),
        (Some(Ok([])), None) => ("No provider lists models".to_owned(), false),
        (Some(Ok(_)), None) => ("Choose".to_owned(), true),
    }
}

/// The server's providers, as New Bot loads them.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Providers {
    Loading,
    /// Without them, the bot is created with the defaults; the chat's Model
    /// screen changes them later.
    Failed,
    Loaded(Box<Offered>),
}

/// The providers the server offers, and its defaults.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Offered {
    pub(super) offered: Vec<ProviderInfo>,
    /// The server's defaults, as it reports them.
    defaults: Option<ProfileChoice>,
    /// The defaults as the catalog applies them now: what the Model row
    /// shows before the owner picks one.
    shown: Option<ProfileChoice>,
    /// The models listed since the owner last opened a model picker.
    pub(super) new: super::profile::NewModels,
}

impl Providers {
    pub(super) fn loaded(offered: Vec<ProviderInfo>, defaults: Option<ProfileChoice>) -> Self {
        let shown = defaults.as_ref().and_then(|wanted| {
            offered
                .iter()
                .find(|p| p.state.id == wanted.provider_id)
                .and_then(|p| p.choice(Some(wanted)))
        });
        Self::Loaded(Box::new(Offered {
            offered,
            defaults,
            shown,
            new: Default::default(),
        }))
    }

    /// The profile the form shows: the owner's pick, else the defaults.
    pub(super) fn choice(&self, pick: Option<&ProfileChoice>) -> Option<ProfileChoice> {
        match self {
            Self::Loaded(loaded) => pick.or(loaded.shown.as_ref()).cloned(),
            _ => pick.cloned(),
        }
    }

    /// The owner picked a profile other than the one shown at first.
    pub(super) fn changed(&self, pick: Option<&ProfileChoice>) -> bool {
        match self {
            Self::Loaded(loaded) => pick.is_some_and(|p| Some(p) != loaded.shown.as_ref()),
            _ => pick.is_some(),
        }
    }

    /// The profile a new bot is created with: only a pick that differs from
    /// the server's defaults, so a bot without one keeps following them,
    /// however the catalog applies them meanwhile, and a resend of a create
    /// whose answer was lost stays the same request.
    pub(super) fn created_with(&self, pick: Option<ProfileChoice>) -> Option<ProfileChoice> {
        let defaults = match self {
            Self::Loaded(loaded) => loaded.defaults.as_ref(),
            _ => None,
        };
        pick.filter(|p| Some(p) != defaults)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::profile::tests::{choice, provider};
    use else_wire::settings::FAST_TIER;

    #[test]
    fn a_new_bot_follows_the_defaults_until_the_owner_picks_another() {
        let offered = vec![provider(
            "a",
            true,
            &[("m1", &["medium", "high"], &["default", FAST_TIER])],
        )];
        // The catalog applies a default it does not offer as it can.
        let defaults = choice("a", "m1", "max", "default");
        let shown = choice("a", "m1", "medium", "default");
        let loaded = Providers::loaded(offered, Some(defaults.clone()));
        assert_eq!(loaded.choice(None), Some(shown.clone()));
        assert!(!loaded.changed(None));
        assert_eq!(loaded.created_with(None), None, "follows the defaults");
        // Picking what shows already, or the raw defaults, changes nothing.
        assert!(!loaded.changed(Some(&shown)));
        assert_eq!(loaded.created_with(Some(defaults)), None);
        let high = choice("a", "m1", "high", "default");
        assert_eq!(loaded.choice(Some(&high)), Some(high.clone()));
        assert!(loaded.changed(Some(&high)));
        assert_eq!(loaded.created_with(Some(high.clone())), Some(high));
        // Without the providers, nothing shows and nothing is picked.
        assert_eq!(Providers::Failed.choice(None), None);
        assert_eq!(Providers::Failed.created_with(None), None);
    }

    #[test]
    fn the_model_row_says_where_the_providers_are() {
        let providers = [provider(
            "a",
            true,
            &[("m1", &["high"], &["default", FAST_TIER])],
        )];
        assert_eq!(model_detail(None, None), ("Loading…".into(), false));
        assert_eq!(
            model_detail(Some(Err(())), None),
            ("The server's default".into(), false)
        );
        assert_eq!(
            model_detail(Some(Ok(&[])), None),
            ("No provider lists models".into(), false)
        );
        assert_eq!(
            model_detail(Some(Ok(&providers)), None),
            ("Choose".into(), true)
        );
        assert_eq!(
            model_detail(
                Some(Ok(&providers)),
                Some(&choice("a", "m1", "high", FAST_TIER))
            ),
            ("Model m1, High, Fast".into(), true)
        );
    }
}
