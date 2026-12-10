//! The model picker New Bot and a bot's Model page share: the provider,
//! its model, the reasoning effort and the speed, as pick-one lists, and
//! what a pick makes of the choice. A pick names an option the lists offer:
//! an unknown one is refused, and so is any pick on a provider the server
//! cannot run, which stays shown but dimmed.

use else_wire::settings::{FAST_TIER, ModelInfo, ProfileChoice, ProviderInfo, effort_label};
use nsh_core::prelude::*;

use super::model;

/// An option of a pick-one list.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct OptionItem {
    /// What `pick` takes with its list.
    pub id: String,
    pub label: String,
    /// Under the label: why a provider cannot be picked.
    pub detail: Option<String>,
    pub picked: bool,
    /// It can be picked; else it is dimmed.
    pub enabled: bool,
    /// A model listed since the owner last opened a model picker: it
    /// shows a "New" badge.
    pub fresh: bool,
    /// A model the provider features: the desktop shows it as a card, and
    /// the others under "More models".
    pub featured: bool,
}

/// The picker's lists. A list left empty is not shown.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ProfileLists {
    pub providers: Vec<OptionItem>,
    /// The picked provider's models.
    pub models: Vec<OptionItem>,
    /// The picked model's reasoning efforts.
    pub efforts: Vec<OptionItem>,
    /// Standard and Fast, when the model offers Fast.
    pub speeds: Vec<OptionItem>,
}

/// A list of the picker, as `pick` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum PickList {
    Provider,
    Model,
    Effort,
    Speed,
}

/// The speeds a model with Fast offers: the tier and its label.
const SPEEDS: [(&str, &str); 2] = [("default", "Standard"), (FAST_TIER, "Fast")];

/// The picked provider and model, when the lists offer them.
fn picked<'a>(
    providers: &'a [ProviderInfo],
    choice: &ProfileChoice,
) -> Option<(&'a ProviderInfo, &'a ModelInfo)> {
    let provider = providers
        .iter()
        .find(|p| p.state.id == choice.provider_id)?;
    Some((provider, provider.catalog.model(&choice.model)?))
}

fn offers_fast(model: &ModelInfo) -> bool {
    model.tiers.iter().any(|tier| tier == FAST_TIER)
}

/// Asks the server to check provider `id`'s CLI again, such as after the
/// owner logged in there; the provider as the server now sees it.
pub(crate) async fn recheck(id: String) -> Result<ProviderInfo, String> {
    let client = crate::session::current()?.client.clone();
    client
        .recheck_provider(id)
        .await
        .map_err(|err| crate::session::redact_keys(err.to_string()))
}

/// `providers` with `info` in place of the provider it describes.
pub fn rechecked(providers: &mut [ProviderInfo], info: ProviderInfo) {
    if let Some(slot) = providers.iter_mut().find(|p| p.state.id == info.state.id) {
        *slot = info;
    }
}

/// The models listed since the owner last opened a picker, by provider
/// and model id.
pub type NewModels = std::collections::HashSet<(String, String)>;

/// The lists for `choice` among `providers`; the models in `new` are
/// marked fresh.
pub fn lists(
    providers: &[ProviderInfo],
    choice: Option<&ProfileChoice>,
    new: &NewModels,
) -> ProfileLists {
    let mut lists = ProfileLists {
        providers: providers
            .iter()
            .map(|p| {
                let detail = model::unusable(p);
                OptionItem {
                    id: p.state.id.clone(),
                    label: p.state.label.clone(),
                    enabled: detail.is_none(),
                    detail,
                    picked: choice.is_some_and(|c| c.provider_id == p.state.id),
                    fresh: false,
                    featured: false,
                }
            })
            .collect(),
        ..ProfileLists::default()
    };
    let Some((choice, (provider, model))) = choice.and_then(|c| Some((c, picked(providers, c)?)))
    else {
        return lists;
    };
    // A provider the server cannot run stays shown, but its options cannot
    // change until the owner picks a runnable one.
    let usable = provider.state.cli_available;
    let option = |id: &str, label: &str, picked: bool| OptionItem {
        id: id.to_owned(),
        label: label.to_owned(),
        detail: None,
        picked,
        enabled: usable,
        fresh: false,
        featured: false,
    };
    lists.models = provider
        .catalog
        .models
        .iter()
        .map(|m| OptionItem {
            fresh: new.contains(&(provider.state.id.clone(), m.id.clone())),
            featured: m.featured,
            ..option(&m.id, &m.label, m.id == choice.model)
        })
        .collect();
    lists.efforts = model
        .efforts
        .iter()
        .map(|e| option(e, effort_label(e), *e == choice.reasoning_effort))
        .collect();
    if offers_fast(model) {
        lists.speeds = SPEEDS
            .iter()
            .map(|(tier, label)| option(tier, label, choice.service_tier == *tier))
            .collect();
    }
    lists
}

/// The choice after picking `id` from `list`; why it cannot be picked.
/// A provider or model pick keeps the rest of the profile when the provider
/// still offers it.
pub fn pick(
    providers: &[ProviderInfo],
    choice: Option<&ProfileChoice>,
    list: PickList,
    id: &str,
) -> Result<ProfileChoice, String> {
    let runnable = |provider: &ProviderInfo| match model::unusable(provider) {
        Some(why) => Err(format!("{} can't be picked. {why}", provider.state.label)),
        None => Ok(()),
    };
    if list == PickList::Provider {
        let provider = providers
            .iter()
            .find(|p| p.state.id == id)
            .ok_or_else(|| format!("{id} is not a provider."))?;
        runnable(provider)?;
        return provider
            .choice(choice)
            .ok_or_else(|| format!("{} lists no models.", provider.state.label));
    }
    let current = choice.ok_or_else(|| "Pick a provider first.".to_owned())?;
    let (provider, model) =
        picked(providers, current).ok_or_else(|| "Pick a provider first.".to_owned())?;
    runnable(provider)?;
    let mut next = current.clone();
    match list {
        PickList::Provider => unreachable!("picked above"),
        PickList::Model => {
            if provider.catalog.model(id).is_none() {
                return Err(format!("{id} is not a model of {}.", provider.state.label));
            }
            next.model = id.to_owned();
            return provider
                .choice(Some(&next))
                .ok_or_else(|| format!("{id} offers no reasoning effort."));
        }
        PickList::Effort => {
            if !model.efforts.iter().any(|e| e == id) {
                return Err(format!(
                    "{id} is not a reasoning effort of {}.",
                    model.label
                ));
            }
            next.reasoning_effort = id.to_owned();
        }
        PickList::Speed => {
            if !offers_fast(model) || !SPEEDS.iter().any(|(tier, _)| *tier == id) {
                return Err(format!("{id} is not a speed of {}.", model.label));
            }
            next.service_tier = id.to_owned();
        }
    }
    Ok(next)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use else_wire::settings::{Catalog, ProviderState};

    pub(crate) type Models<'a> = &'a [(&'a str, &'a [&'a str], &'a [&'a str])];

    pub(crate) fn provider(id: &str, usable: bool, models: Models) -> ProviderInfo {
        ProviderInfo {
            state: ProviderState {
                id: id.to_owned(),
                label: id.to_uppercase(),
                available: true,
                unavailable_reason: None,
                cli_available: usable,
                cli_unavailable_reason: None,
                requires_profile: false,
                profile_configured: None,
            },
            catalog: Catalog {
                models: models
                    .iter()
                    .map(|(id, efforts, tiers)| ModelInfo {
                        id: (*id).to_owned(),
                        label: format!("Model {id}"),
                        efforts: efforts.iter().map(|e| (*e).to_owned()).collect(),
                        tiers: tiers.iter().map(|t| (*t).to_owned()).collect(),
                        featured: false,
                        upgrade: None,
                    })
                    .collect(),
                ..Catalog::default()
            },
        }
    }

    pub(crate) fn choice(provider: &str, model: &str, effort: &str, tier: &str) -> ProfileChoice {
        ProfileChoice {
            provider_id: provider.to_owned(),
            model: model.to_owned(),
            reasoning_effort: effort.to_owned(),
            service_tier: tier.to_owned(),
        }
    }

    fn providers() -> [ProviderInfo; 2] {
        [
            provider(
                "a",
                true,
                &[
                    ("m1", &["low", "high"], &["default", FAST_TIER]),
                    ("m3", &["high"], &["default"]),
                ],
            ),
            provider("b", false, &[("m2", &["medium"], &["default"])]),
        ]
    }

    #[test]
    fn a_rechecked_provider_replaces_only_its_own_entry() {
        let mut providers = providers();
        rechecked(
            &mut providers,
            provider("b", true, &[("m4", &["low"], &["default"])]),
        );
        let ids: Vec<_> = providers
            .iter()
            .map(|p| {
                (
                    p.state.id.as_str(),
                    p.state.cli_available,
                    p.catalog.models[0].id.as_str(),
                )
            })
            .collect();
        assert_eq!(ids, [("a", true, "m1"), ("b", true, "m4")]);
        rechecked(&mut providers, provider("z", true, &[]));
        assert_eq!(providers.len(), 2);
    }

    #[test]
    fn models_listed_since_the_last_picker_are_badged_new() {
        let providers = providers();
        let new = NewModels::from([("a".to_owned(), "m3".to_owned())]);
        let shown = lists(
            &providers,
            Some(&choice("a", "m1", "high", "default")),
            &new,
        );
        let fresh: Vec<_> = shown
            .models
            .iter()
            .map(|m| (m.id.as_str(), m.fresh))
            .collect();
        assert_eq!(fresh, [("m1", false), ("m3", true)]);
    }

    #[test]
    fn the_models_the_provider_features_are_marked() {
        let mut providers = providers();
        providers[0].catalog.models[0].featured = true;
        let shown = lists(
            &providers,
            Some(&choice("a", "m1", "high", "default")),
            &NewModels::new(),
        );
        let featured: Vec<_> = shown
            .models
            .iter()
            .map(|m| (m.id.as_str(), m.featured))
            .collect();
        assert_eq!(featured, [("m1", true), ("m3", false)]);
    }

    #[test]
    fn the_lists_offer_the_picked_providers_options() {
        let providers = providers();
        let shown = lists(
            &providers,
            Some(&choice("a", "m1", "high", "default")),
            &NewModels::new(),
        );
        let labels = |rows: &[OptionItem]| {
            rows.iter()
                .map(|r| (r.label.clone(), r.picked, r.enabled))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(&shown.providers),
            [("A".into(), true, true), ("B".into(), false, false)]
        );
        assert_eq!(
            shown.providers[1].detail.as_deref(),
            Some("Not set up on the server.")
        );
        assert_eq!(
            labels(&shown.models),
            [
                ("Model m1".into(), true, true),
                ("Model m3".into(), false, true)
            ]
        );
        assert_eq!(
            labels(&shown.efforts),
            [("Low".into(), false, true), ("High".into(), true, true)]
        );
        assert_eq!(
            labels(&shown.speeds),
            [
                ("Standard".into(), true, true),
                ("Fast".into(), false, true)
            ]
        );
        let stuck = lists(
            &providers,
            Some(&choice("b", "m2", "medium", "default")),
            &NewModels::new(),
        );
        assert!(stuck.speeds.is_empty(), "no Fast, no Speed list");
        assert!(stuck.models.iter().all(|m| !m.enabled), "not runnable");
    }

    #[test]
    fn a_pick_keeps_what_the_provider_still_offers() {
        let providers = providers();
        let start = choice("a", "m1", "high", FAST_TIER);
        let pick = |list, id| pick(&providers, Some(&start), list, id);
        assert_eq!(
            pick(PickList::Speed, "default"),
            Ok(choice("a", "m1", "high", "default"))
        );
        assert_eq!(
            pick(PickList::Effort, "low"),
            Ok(choice("a", "m1", "low", FAST_TIER))
        );
        assert_eq!(
            pick(PickList::Model, "m3"),
            Ok(choice("a", "m3", "high", "default"))
        );
    }

    #[test]
    fn a_pick_of_an_option_not_offered_is_refused() {
        let providers = providers();
        let start = choice("a", "m3", "high", "default");
        let pick = |list, id| pick(&providers, Some(&start), list, id);
        assert_eq!(
            pick(PickList::Provider, "z"),
            Err("z is not a provider.".into())
        );
        assert_eq!(
            pick(PickList::Model, "m9"),
            Err("m9 is not a model of A.".into())
        );
        assert_eq!(
            pick(PickList::Effort, "max"),
            Err("max is not a reasoning effort of Model m3.".into())
        );
        assert_eq!(
            pick(PickList::Speed, FAST_TIER),
            Err("priority is not a speed of Model m3.".into())
        );
        assert_eq!(
            super::pick(&providers, None, PickList::Effort, "high"),
            Err("Pick a provider first.".into())
        );
    }

    #[test]
    fn a_provider_that_cannot_run_cannot_be_picked_nor_changed() {
        let providers = providers();
        let refused = Err("B can't be picked. Not set up on the server.".to_owned());
        let from_a = choice("a", "m1", "high", "default");
        assert_eq!(
            pick(&providers, Some(&from_a), PickList::Provider, "b"),
            refused
        );
        // A saved choice on it stays, but its options cannot change.
        let on_b = choice("b", "m2", "medium", "default");
        assert_eq!(
            pick(&providers, Some(&on_b), PickList::Effort, "medium"),
            refused
        );
        assert_eq!(
            pick(&providers, Some(&on_b), PickList::Model, "m2"),
            refused
        );
    }
}
