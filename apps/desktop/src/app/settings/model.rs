mod editor;

pub(in crate::app) use editor::ModelDialog;

use else_wire::settings::BotProfile;

use else_wire::settings::Capabilities;

use super::{BotPanel, PanelEvent};
use crate::app::ElseApp;
use crate::app::panel::{alert, item_name, meta, muted, note, section};
use crate::controls::{Control as _, Scale, Tier};
use crate::profile_picker::ProfilePicker;
use else_client::request::Request;
use else_wire::settings::FAST_TIER;
use else_wire::settings::ModelInfo;
use else_wire::settings::ProfileChoice;
use else_wire::settings::effort_label;
use else_wire::settings::model_label;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, FocusableExt as _, Icon, IconName, Sizable as _, Size,
    h_flex, v_flex,
};
use gpui_kit::*;
use std::rc::Rc;
use std::sync::Arc;
use uuid::Uuid;

/// How far a clickable row's hover fill reaches past the text column.
const ROW_BLEED: Pixels = px(8.);

pub(super) enum ModelState {
    Loading(Uuid),
    Failed(String),
    Ready(Option<BotProfile>),
    /// Every routine, trigger and turn change moves the bot's revision and
    /// reloads its profile, so a reload keeps the shown profile on screen
    /// and the panel's sections don't jump.
    Refreshing {
        attempt: Uuid,
        shown: Option<BotProfile>,
    },
}

impl ModelState {
    pub(super) fn shown(&self) -> Option<&Option<BotProfile>> {
        match self {
            Self::Ready(shown) | Self::Refreshing { shown, .. } => Some(shown),
            Self::Loading(_) | Self::Failed(_) => None,
        }
    }

    pub(super) fn pending(&self) -> bool {
        matches!(self, Self::Loading(_) | Self::Refreshing { .. })
    }

    fn reload(&mut self, attempt: Uuid) {
        *self = match std::mem::replace(self, Self::Loading(attempt)) {
            Self::Ready(shown) | Self::Refreshing { shown, .. } => {
                Self::Refreshing { attempt, shown }
            }
            Self::Loading(_) | Self::Failed(_) => Self::Loading(attempt),
        };
    }

    /// Applies the answer to `attempt`, unless a later load superseded it.
    /// A failed refresh keeps the shown profile; the next revision retries.
    fn answer(&mut self, attempt: Uuid, result: Result<Option<BotProfile>, String>) -> bool {
        let next = match (&*self, result) {
            (Self::Loading(a) | Self::Refreshing { attempt: a, .. }, Ok(profile))
                if *a == attempt =>
            {
                Self::Ready(profile)
            }
            (Self::Loading(a), Err(err)) if *a == attempt => Self::Failed(err),
            (Self::Refreshing { attempt: a, shown }, Err(_)) if *a == attempt => {
                Self::Ready(shown.clone())
            }
            _ => return false,
        };
        *self = next;
        true
    }

    /// A saved profile is current, but a pending load stays pending so a
    /// change made elsewhere after the save still lands.
    fn saved(&mut self, profile: BotProfile) {
        match self {
            Self::Ready(_) | Self::Failed(_) => *self = Self::Ready(Some(profile)),
            Self::Refreshing { shown, .. } => *shown = Some(profile),
            Self::Loading(_) => {}
        }
    }
}

impl BotPanel {
    pub(super) fn load_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let bot = self.bot;
        let attempt = Uuid::new_v4();
        self.model.reload(attempt);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = client.bot_profile(bot).await;
            let _ = this.update(cx, |panel, cx| {
                if panel
                    .model
                    .answer(attempt, result.map_err(|err| err.to_string()))
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The profile shown, once one loaded.
    pub(in crate::app) fn shown_profile(&self) -> Option<&Option<BotProfile>> {
        self.model.shown()
    }

    /// A profile read again elsewhere replaces the one shown.
    pub(in crate::app) fn set_profile(
        &mut self,
        profile: Option<BotProfile>,
        cx: &mut Context<Self>,
    ) {
        self.model = ModelState::Ready(profile);
        cx.notify();
    }

    /// A profile the model dialog saved.
    pub(in crate::app) fn saved_profile(&mut self, profile: BotProfile, cx: &mut Context<Self>) {
        self.model.saved(profile);
        cx.notify();
    }

    pub(super) fn render_model(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.model;
        let body = section("Model", cx);
        let Some(saved) = state.shown() else {
            let ModelState::Failed(err) = state else {
                return body.child(muted("Loading…", cx)).into_any_element();
            };
            return body
                .child(note(format!("Couldn't load the model. {err}"), true, cx))
                .child(
                    h_flex().child(
                        Button::new("retry-model")
                            .control(Tier::Secondary, Scale::Standard, false, cx)
                            .label("Retry")
                            .on_click(
                                cx.listener(|panel, _, window, cx| panel.load_profile(window, cx)),
                            ),
                    ),
                )
                .into_any_element();
        };
        body.child(self.render_current_model(saved.as_ref(), cx))
            .into_any_element()
    }

    fn render_current_model(
        &self,
        saved: Option<&BotProfile>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let caps = self.caps();
        let content = match saved {
            None => v_flex().child(muted("No model yet. Choose a bot model.", cx)),
            Some(saved) => {
                let choice = &saved.choice;
                let speed = if choice.service_tier == "priority" {
                    "Fast"
                } else {
                    "Standard speed"
                };
                v_flex()
                    .gap_0p5()
                    .child(item_name(model_name(caps, choice)))
                    .child(meta(
                        format!(
                            "{} · {} reasoning · {speed}",
                            provider_label(caps, &choice.provider_id),
                            effort_label(&choice.reasoning_effort),
                        ),
                        cx,
                    ))
            }
        };
        let upgrade = saved.and_then(|saved| self.render_model_upgrade(&saved.choice, cx));
        // The warning sits under the button: a button keeps its label on one
        // line, which would clip the sentence.
        let unavailable = saved
            .is_some_and(|saved| !model_available(caps, &saved.choice))
            .then(|| {
                alert(
                    "Saved model is unavailable. Choose another model.",
                    cx.theme().danger,
                    cx,
                )
            });
        // Button centers and nowraps its content; the card reads as a left-aligned block.
        let button = Button::new("change-model")
            .focus_ring(false)
            .cursor_pointer()
            .ghost()
            .with_size(Size::Size(px(16.)))
            .mx(-ROW_BLEED)
            .my(-ROW_BLEED)
            .px(ROW_BLEED)
            .py(ROW_BLEED)
            .accessibility_label("Change model")
            .disabled(caps.is_none() || !self.connected())
            .child(
                content
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .text_left()
                    .whitespace_normal(),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .flex_none()
                    .text_color(cx.theme().muted_foreground),
            )
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PanelEvent::ChangeModel)));
        v_flex()
            .w_full()
            .child(button)
            .children(unavailable)
            .children(upgrade)
            .into_any_element()
    }

    /// "Claude Fable 5.2 available" with a Switch button, when the saved
    /// model's family has a newer model. Never switches on its own.
    fn render_model_upgrade(&self, choice: &ProfileChoice, cx: &mut Context<Self>) -> Option<Div> {
        let caps = self.caps();
        let newer = model_info(caps, choice)?.upgrade.clone()?;
        let target = ProfileChoice {
            model: newer,
            ..choice.clone()
        };
        let label = model_info(caps, &target)?.label.clone();
        let upgrade = &self.model_upgrade;
        let saving = upgrade.busy();
        let error = upgrade.error().map(str::to_owned);
        let connected = self.connected();
        Some(
            v_flex()
                .w_full()
                .gap_1()
                .pt_2()
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            Icon::new(IconName::ArrowUp)
                                .size_3p5()
                                .flex_none()
                                .text_color(cx.theme().primary),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .child(format!("{label} available")),
                        )
                        .child(
                            Button::new("upgrade-model")
                                .control(Tier::Secondary, Scale::Compact, !connected || saving, cx)
                                .label("Switch")
                                .loading(saving)
                                .accessibility_label(format!("Switch to {label}"))
                                .on_click(cx.listener(move |panel, _, window, cx| {
                                    panel.upgrade_model(target.clone(), window, cx)
                                })),
                        ),
                )
                .children(error.map(|error| {
                    alert(format!("Couldn't switch. {error}"), cx.theme().danger, cx)
                })),
        )
    }

    /// Save `target`, the newer model with the bot's effort and speed where
    /// it takes them.
    fn upgrade_model(
        &mut self,
        target: ProfileChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(provider) = self.caps().and_then(|caps| {
            caps.providers
                .iter()
                .find(|p| p.state.id == target.provider_id)
        }) else {
            return;
        };
        let Some(choice) = provider.choice(Some(&target)) else {
            return;
        };
        let Some(attempt) = self.model_upgrade.begin(()) else {
            return;
        };
        cx.notify();
        let client = self.client.clone();
        let bot = self.bot;
        let app = self.app.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = client.set_bot_profile(bot, choice).await;
            if let Err(err) = &result {
                crate::app::report_unauthorized(&app, err, cx);
            }
            let _ = this.update(cx, |panel, cx| {
                if panel.model_upgrade.settle(attempt, &result).settled()
                    && let Ok(saved) = result
                {
                    panel.model.saved(saved);
                    panel.model_upgrade = Request::Idle;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The catalog entry of a saved choice, when its provider lists it.
fn model_info<'a>(caps: Option<&'a Capabilities>, choice: &ProfileChoice) -> Option<&'a ModelInfo> {
    caps?
        .providers
        .iter()
        .find(|provider| provider.state.id == choice.provider_id)?
        .catalog
        .model(&choice.model)
}

/// The provider's name for a model, else one read from its ID.
pub(super) fn model_name(caps: Option<&Capabilities>, choice: &ProfileChoice) -> String {
    model_info(caps, choice).map_or_else(|| model_label(&choice.model), |model| model.label.clone())
}

pub(in crate::app) fn provider_label(caps: Option<&Capabilities>, id: &str) -> String {
    caps.and_then(|caps| caps.providers.iter().find(|p| p.state.id == id))
        .map(|p| p.state.label.clone())
        .unwrap_or_else(|| id.to_owned())
}

pub(super) fn model_available(caps: Option<&Capabilities>, choice: &ProfileChoice) -> bool {
    caps.is_none_or(|caps| {
        caps.providers.iter().any(|provider| {
            provider.state.id == choice.provider_id
                && provider.state.cli_available
                && provider.catalog.applies(choice)
        })
    })
}

impl ElseApp {
    /// A model picker that badges models listed since the owner last
    /// opened one.
    pub(in crate::app) fn profile_picker(
        &mut self,
        caps: &Capabilities,
        initial: Option<&ProfileChoice>,
        cx: &mut Context<Self>,
    ) -> ProfilePicker {
        let new = self.preferences.see_models(caps);
        self.save_preferences(cx);
        let app = cx.entity().downgrade();
        let recheck: crate::profile_picker::Recheck = Rc::new(move |id, picker, window, cx| {
            let _ = app.update(cx, |app, cx| app.recheck_provider(id, picker, window, cx));
        });
        ProfilePicker::new(caps, initial)
            .with_new(new)
            .with_recheck(recheck)
    }

    /// The provider and model of bots without their own, if there is one.
    pub(crate) fn defaults(&self) -> Option<&ProfileChoice> {
        self.caps.as_ref()?.defaults.as_ref()
    }

    /// [`Self::defaults`] as people read it.
    pub(crate) fn defaults_label(&self) -> Option<String> {
        let caps = self.caps.as_deref();
        let choice = self.defaults()?;
        let fast = if choice.service_tier == FAST_TIER {
            " · Fast"
        } else {
            ""
        };
        Some(format!(
            "{} · {} · {}{fast}",
            provider_label(caps, &choice.provider_id),
            model_name(caps, choice),
            effort_label(&choice.reasoning_effort)
        ))
    }

    /// A picker that opens on the server's defaults, once the providers
    /// are loaded.
    pub(crate) fn defaults_picker(&mut self, cx: &mut Context<Self>) -> Option<ProfilePicker> {
        let caps = self.caps.clone()?;
        Some(self.profile_picker(&caps, caps.defaults.as_ref(), cx))
    }

    /// Shows defaults the server just saved until the providers are read
    /// again.
    pub(crate) fn saved_defaults(
        &mut self,
        defaults: Option<ProfileChoice>,
        cx: &mut Context<Self>,
    ) {
        if let Some(caps) = &mut self.caps {
            Arc::make_mut(caps).defaults = defaults;
            cx.notify();
        }
    }

    /// Check provider `id`'s CLI again on the server, such as after the
    /// owner logged in there, and show the answer in `picker` and in every
    /// later picker.
    fn recheck_provider(
        &mut self,
        id: String,
        picker: WeakEntity<ProfilePicker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let answer = client.recheck_provider(id.clone()).await;
            let _ = this.update_in(cx, |app, window, cx| {
                if answer.as_ref().is_err_and(|err| app.unauthorized(err, cx)) {
                    let _ = picker.update(cx, |picker, cx| picker.recheck_dropped(&id, cx));
                    return;
                }
                if let (Ok(info), Some(caps)) = (&answer, app.caps.as_mut())
                    && let Some(slot) = Arc::make_mut(caps)
                        .providers
                        .iter_mut()
                        .find(|p| p.state.id == id)
                {
                    *slot = info.clone();
                    cx.notify();
                }
                let answer = answer.map_err(|err| err.to_string());
                let _ = picker.update(cx, |picker, cx| picker.rechecked(&id, answer, cx));
                window.refresh();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::ModelState;
    use else_wire::settings::BotProfile;
    use else_wire::settings::ProfileChoice;
    use uuid::Uuid;

    fn profile(model: &str) -> Option<BotProfile> {
        Some(BotProfile {
            choice: ProfileChoice {
                provider_id: "codex".into(),
                model: model.into(),
                reasoning_effort: "medium".into(),
                service_tier: "priority".into(),
            },
            own: true,
            revision: Some(1),
        })
    }

    #[test]
    fn a_refresh_shows_the_profile_until_its_answer_lands() {
        let mut state = ModelState::Ready(profile("gpt-6.1-sol"));
        let attempt = Uuid::new_v4();
        state.reload(attempt);
        assert_eq!(state.shown(), Some(&profile("gpt-6.1-sol")));
        assert!(state.answer(attempt, Ok(profile("gpt-6.2-sol"))));
        assert_eq!(state.shown(), Some(&profile("gpt-6.2-sol")));
    }

    #[test]
    fn a_superseded_answer_is_dropped() {
        let mut state = ModelState::Ready(profile("gpt-6.1-sol"));
        let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
        state.reload(first);
        state.reload(second);
        assert!(state.answer(second, Ok(profile("gpt-6.2-sol"))));
        assert!(!state.answer(first, Ok(profile("gpt-6.1-sol"))));
        assert_eq!(state.shown(), Some(&profile("gpt-6.2-sol")));
    }

    #[test]
    fn a_failed_refresh_keeps_the_profile_and_a_failed_first_load_shows_the_error() {
        let mut state = ModelState::Ready(profile("gpt-6.1-sol"));
        let attempt = Uuid::new_v4();
        state.reload(attempt);
        assert!(state.answer(attempt, Err("offline".into())));
        assert_eq!(state.shown(), Some(&profile("gpt-6.1-sol")));

        let mut state = ModelState::Loading(Uuid::nil());
        let attempt = Uuid::new_v4();
        state.reload(attempt);
        assert_eq!(state.shown(), None);
        assert!(state.answer(attempt, Err("offline".into())));
        assert!(matches!(&state, ModelState::Failed(err) if err == "offline"));
    }

    #[test]
    fn a_save_during_a_refresh_shows_at_once_and_the_refresh_still_lands() {
        let mut state = ModelState::Ready(profile("gpt-6.1-sol"));
        let attempt = Uuid::new_v4();
        state.reload(attempt);
        state.saved(profile("gpt-6.2-sol").unwrap());
        assert_eq!(state.shown(), Some(&profile("gpt-6.2-sol")));
        assert!(state.answer(attempt, Ok(profile("gpt-6.3-sol"))));
        assert_eq!(state.shown(), Some(&profile("gpt-6.3-sol")));
    }
}
