use super::*;
use crate::controls::{field_style, text_field, toggle};
use crate::panel_kit::group_title;
use else_wire::provider_access::Outcome;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::select::Select;
use gpui_kit::component::{Disableable as _, FocusableExt as _, Selectable as _, Sizable as _};
use gpui_kit::component::{Theme, h_flex};

fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Direct => "Direct CLI login",
        Mode::Proxy => "CLIProxyAPI",
    }
}

fn note(text: impl Into<SharedString>, color: Hsla) -> Div {
    div().text_xs().text_color(color).child(text.into())
}

fn label(text: &'static str) -> Div {
    div().text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

fn field_label(text: &'static str) -> Div {
    div().text_xs().font_weight(FontWeight::MEDIUM).child(text)
}

fn picker<T: Clone + PartialEq + 'static>(
    state: &Entity<SelectState<Picker<T>>>,
    name: &'static str,
    placeholder: &'static str,
    disabled: bool,
    cx: &App,
) -> Select<Picker<T>> {
    let select = field_style(Select::new(state).appearance(false), cx)
        .rounded(cx.theme().radius)
        .accessibility_label(name)
        .placeholder(placeholder)
        .disabled(disabled);
    if disabled {
        select.opacity(0.5)
    } else {
        select.cursor_pointer()
    }
}

pub(in crate::connection::providers) fn monogram(label: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_8()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme.radius)
        .bg(theme.foreground.opacity(0.08))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .child(label.chars().next().unwrap_or('?').to_string())
}

fn section(title: &'static str) -> Div {
    v_flex().gap_3().child(
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    )
}

fn status_badge(health: Health, cx: &App) -> Div {
    let color = health.color(cx);
    h_flex()
        .flex_none()
        .gap_1p5()
        .items_center()
        .px_2()
        .py_0p5()
        .rounded_full()
        .border_1()
        .border_color(color.opacity(0.3))
        .bg(color.opacity(0.08))
        .text_xs()
        .text_color(color)
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(health.label())
}

/// What stops while a provider is off.
fn off_note(saved: &ProviderAccess) -> String {
    let label = &saved.label;
    let bots = format!(
        "Bots and routines with their own {label} model can't run until you turn {label} on or \
         choose another model for them."
    );
    if saved.provider == "codex" {
        format!("{bots} Codex also summarizes bot memory, which waits while it is off.")
    } else {
        bots
    }
}

fn mode_description(mode: Mode) -> &'static str {
    match mode {
        Mode::Direct => "Uses the account the CLI is signed in to on this server.",
        Mode::Proxy => "Sends model requests through a proxy with a Vault credential.",
    }
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let health = Health::of(&self.saved);
        let header = h_flex()
            .gap_3()
            .items_center()
            .child(monogram(&self.saved.label, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(group_title(self.saved.label.clone()))
                    .child(note(
                        format!("Saved · {}", mode_label(self.saved.mode)),
                        theme.muted_foreground,
                    )),
            )
            .child(status_badge(health, cx))
            .children(self.saved.switch.map(|saved| {
                let shown = match &self.status {
                    Status::Switching { to, .. } => *to,
                    _ => saved,
                };
                toggle("provider-switch", shown == Switch::On, self.locked(), cx)
                    .accessibility_label(format!("Use {}", self.saved.label))
                    .on_click(cx.listener(|card, on: &bool, window, cx| {
                        let to = if *on { Switch::On } else { Switch::Off };
                        card.set_switch(to, window, cx);
                    }))
            }));
        let mut pane = v_flex()
            .id(SharedString::from(format!(
                "provider-access-{}",
                self.saved.provider
            )))
            .flex_1()
            .min_w_0()
            .p_5()
            .gap_5()
            .overflow_hidden()
            .child(header)
            .when_some(
                self.saved
                    .unavailable_reason
                    .clone()
                    .filter(|_| health == Health::Unavailable),
                |pane, reason| pane.child(note(reason, theme.warning)),
            )
            .when(health == Health::Off, |pane| {
                pane.child(note(off_note(&self.saved), theme.muted_foreground))
            });
        if let Status::SwitchFailed(error) = &self.status {
            pane = pane.child(note(
                format!("Couldn't change {}. {error}", self.saved.label),
                theme.warning,
            ));
        }
        let Some(form) = &self.form else {
            return pane.child(
                section("Connection")
                    .child(note(
                        "This provider uses its CLI login. It can't connect through a proxy.",
                        theme.muted_foreground,
                    ))
                    .child(self.listed_models(&theme)),
            );
        };
        let locked = self.locked();
        pane = pane.child(
            section("Connection").child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_stretch()
                    .child(self.mode_choice(
                        Mode::Direct,
                        form.mode == Mode::Direct,
                        locked,
                        &theme,
                        cx,
                    ))
                    .child(self.mode_choice(
                        Mode::Proxy,
                        form.mode == Mode::Proxy,
                        locked,
                        &theme,
                        cx,
                    )),
            ),
        );
        pane = if form.mode == Mode::Proxy {
            pane.child(section("Proxy").child(self.proxy_fields(form, &theme, cx)))
                .child(section("Models in the picker").child(self.model_editor(form, &theme, cx)))
        } else {
            pane.child(
                section("Models in the picker")
                    .child(self.listed_models(&theme))
                    .child(note(
                        "Switch to CLIProxyAPI to add models from other families.",
                        theme.muted_foreground,
                    )),
            )
        };

        let feedback = match &self.status {
            Status::SaveFailed(error) => Some(note(error.clone(), theme.warning)),
            Status::SaveUnconfirmed(error) => Some(note(
                format!("Couldn't confirm the save. {error}"),
                theme.warning,
            )),
            Status::Saved => Some(note("Saved.", theme.success)),
            Status::Reloading { .. } => Some(note(
                "Settings changed elsewhere. Reloading…",
                theme.warning,
            )),
            Status::Reloaded => Some(note(
                "Settings changed elsewhere. Loaded the latest settings.",
                theme.warning,
            )),
            Status::ReloadFailed(error) => Some(note(
                format!("Settings changed elsewhere. Couldn't reload them. {error}"),
                theme.warning,
            )),
            _ => None,
        };
        let dirty = form.dirty(&self.saved, cx);
        let actions = if matches!(self.status, Status::ReloadFailed(_)) {
            h_flex().child(
                Button::new("reload-settings")
                    .control(Tier::Secondary, Scale::Standard, false, cx)
                    .label("Reload settings")
                    .on_click(cx.listener(|card, _, window, cx| card.reload(window, cx))),
            )
        } else {
            h_flex()
                .gap_2()
                .child(
                    Button::new("revert-settings")
                        .control(Tier::Ghost, Scale::Standard, locked || !dirty, cx)
                        .label("Revert")
                        .on_click(cx.listener(|card, _, window, cx| card.revert(window, cx))),
                )
                .child(
                    Button::new("save-settings")
                        .control(Tier::Primary, Scale::Standard, !self.can_save(form, cx), cx)
                        .label(format!("Save {}", self.saved.label))
                        .loading(matches!(self.status, Status::Saving { .. }))
                        .on_click(cx.listener(|card, _, window, cx| card.save(window, cx))),
                )
        };
        pane.child(
            h_flex()
                .flex_wrap()
                .gap_3()
                .items_center()
                .pt_4()
                .border_t_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w(px(160.)).children(feedback))
                .child(actions.ml_auto()),
        )
    }
}

impl Card {
    fn mode_choice(
        &self,
        mode: Mode,
        selected: bool,
        locked: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mark = div()
            .mt(px(2.))
            .size(px(14.))
            .flex_none()
            .rounded_full()
            .border_1()
            .border_color(if selected {
                theme.foreground
            } else {
                theme.muted_foreground
            })
            .when(selected, |mark| {
                mark.flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(6.)).rounded_full().bg(theme.foreground))
            });
        Button::new(SharedString::from(format!("mode-{}", mode_label(mode))))
            .focus_ring(false)
            .ghost()
            .selected(selected)
            .toggled(selected)
            .disabled(locked)
            .when(!locked, |choice| choice.cursor_pointer())
            .flex_1()
            .min_w(px(200.))
            .h_auto()
            .px_3p5()
            .py_3()
            .rounded(theme.radius_lg)
            .when(selected, |choice| {
                choice
                    .border_1()
                    .border_color(theme.foreground.opacity(0.45))
            })
            .bg(theme.foreground.opacity(if selected { 0.06 } else { 0.03 }))
            .accessibility_label(format!("{}. {}", mode_label(mode), mode_description(mode)))
            .on_click(cx.listener(move |card, _, window, cx| card.choose_mode(mode, window, cx)))
            .child(
                h_flex().w_full().items_start().gap_2p5().child(mark).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .text_left()
                        .whitespace_normal()
                        .child(label(mode_label(mode)))
                        .child(note(mode_description(mode), theme.muted_foreground)),
                ),
            )
    }

    fn listed_models(&self, theme: &Theme) -> Div {
        let shown = self.saved.listed_models.join(", ");
        note(
            if shown.is_empty() {
                "The CLI lists no models.".to_owned()
            } else {
                format!("Listed by the CLI: {shown}")
            },
            theme.muted_foreground,
        )
    }

    fn proxy_fields(&self, form: &Form, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let locked = self.locked();
        let missing = self.saved.proxy.as_ref().and_then(|proxy| {
            self.credentials
                .as_ref()
                .filter(|choices| !choices.contains(&proxy.credential))
                .map(|_| {
                    format!(
                        "The saved credential {} is missing from the Vault.",
                        credential_label(&proxy.credential)
                    )
                })
        });
        let no_credentials = self
            .credentials
            .as_ref()
            .is_some_and(|choices| choices.is_empty());
        let test_result = match &self.status {
            Status::Tested(tested) => {
                let (title, color) = match tested.outcome {
                    Outcome::Connected => ("Connected", theme.success),
                    Outcome::Unreachable => ("Unreachable", theme.warning),
                    Outcome::Rejected => ("Credentials rejected", theme.danger),
                    Outcome::Unsupported => ("Unsupported protocol or model", theme.warning),
                };
                Some(
                    v_flex()
                        .gap_1()
                        .child(note(title, color).font_weight(FontWeight::MEDIUM))
                        .child(note(tested.message.clone(), theme.muted_foreground)),
                )
            }
            Status::TestFailed(error) => Some(v_flex().child(note(
                format!("Couldn't test the connection. {error}"),
                theme.warning,
            ))),
            _ => None,
        };
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_start()
                    .child(
                        v_flex().flex_1().min_w(px(200.)).gap_1()
                            .child(field_label("Base URL"))
                            .child(text_field(Input::new(&form.url), cx).aria_label("Proxy base URL").disabled(locked))
                            .child(note(self.saved.url_hint.clone(), theme.muted_foreground)),
                    )
                    .child(
                        v_flex().flex_1().min_w(px(200.)).gap_1()
                            .child(field_label("Vault credential"))
                            .child(picker(&form.credential, "Vault credential", "Choose a Vault variable", locked || no_credentials || self.credentials.is_none(), cx))
                            .when_some(missing, |field, message| field.child(note(message, theme.warning)))
                            .when(no_credentials, |field| {
                                field.child(note("Add a credential in Vault to connect this provider.", theme.muted_foreground))
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        Button::new("test-connection")
                            .control(Tier::Secondary, Scale::Compact, locked || form.test_request(cx).is_none(), cx)
                            .label("Test connection")
                            .loading(matches!(self.status, Status::Testing { .. }))
                            .on_click(cx.listener(|card, _, window, cx| card.test_connection(window, cx))),
                    )
                    .children(test_result.map(|result| result.flex_1().min_w_0())),
            )
            .child(note("The proxy receives this provider's model requests, including any tool results they carry.", theme.muted_foreground))
    }

    fn model_editor(&self, form: &Form, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let locked = self.locked();
        let mut models = form.models.shown(&self.saved).peekable();
        let empty = models.peek().is_none();
        let no_choices = form.models.hidden(&self.saved).next().is_none();
        let chips = h_flex().flex_wrap().gap_1p5().children(models.map(|model| {
            let model = model.to_owned();
            h_flex()
                .id(SharedString::from(format!("model-{model}")))
                .items_center()
                .gap_0p5()
                .pl_2()
                .pr_0p5()
                .py_0p5()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.foreground.opacity(0.04))
                .child(
                    div()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .child(model.clone()),
                )
                .child(
                    Button::new("remove-model")
                        .focus_ring(false)
                        .ghost()
                        .xsmall()
                        .disabled(locked)
                        .when(!locked, |button| button.cursor_pointer())
                        .icon(IconName::Close)
                        .accessibility_label(format!("Remove {model}"))
                        .on_click(cx.listener(move |card, _, window, cx| {
                            card.edit_model(&model, false, window, cx)
                        })),
                )
        }));
        v_flex()
            .gap_3()
            .when(empty, |editor| {
                editor.child(note("No models are shown.", theme.muted_foreground))
            })
            .child(chips)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(div().flex_1().min_w(px(180.)).child(picker(&form.add_model, "Add model", "Add a listed model", locked || no_choices, cx)))
                    .child(
                        div().flex_1().min_w(px(140.)).child(
                            text_field(Input::new(&form.model_id), cx)
                                .aria_label("Model ID to add")
                                .disabled(locked),
                        ),
                    )
                    .child(
                        Button::new("add-typed-model")
                            .control(Tier::Secondary, Scale::Standard, locked, cx)
                            .label("Add")
                            .accessibility_label("Add the typed model ID")
                            .on_click(cx.listener(|card, _, window, cx| {
                                card.add_typed_model(window, cx)
                            })),
                    ),
            )
            .child(note(format!("{} Cross-family models depend on the proxy's protocol translation and may reject this provider's reasoning levels or service tiers.", self.saved.family_hint), theme.muted_foreground))
    }
}
