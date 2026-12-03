use super::*;
use crate::controls::{field_style, segment, segment_track, text_field};
use crate::panel_kit::{group_card, group_title};
use else_wire::provider_access::Outcome;
use gpui_kit::component::input::Input;
use gpui_kit::component::select::Select;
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

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let availability = if self.saved.available {
            note("Available", theme.success)
        } else {
            note(
                self.saved
                    .unavailable_reason
                    .as_deref()
                    .unwrap_or("Unavailable")
                    .to_owned(),
                theme.warning,
            )
        };
        let mut card = group_card(cx)
            .id(SharedString::from(format!(
                "provider-access-{}",
                self.saved.provider
            )))
            .child(
                v_flex()
                    .gap_1()
                    .child(group_title(self.saved.label.clone()))
                    .child(note(
                        format!("Saved · {}", mode_label(self.saved.mode)),
                        theme.muted_foreground,
                    ))
                    .child(availability),
            );
        let Some(form) = &self.form else { return card };
        let locked = self.locked();
        card = card.child(
            segment_track(cx)
                .w_full()
                .children([Mode::Direct, Mode::Proxy].map(|mode| {
                    segment(
                        mode_label(mode),
                        mode_label(mode),
                        form.mode == mode,
                        locked,
                        cx,
                    )
                    .on_click(cx.listener(move |card, _, _, cx| card.choose_mode(mode, cx)))
                })),
        );
        if form.mode == Mode::Proxy {
            card = card.child(self.proxy_fields(form, &theme, cx));
        }

        let feedback = match &self.status {
            Status::SaveFailed(error) => Some(note(error.clone(), theme.warning)),
            Status::SaveUnconfirmed(error) => Some(note(
                format!("Couldn't confirm the save. {error}"),
                theme.warning,
            )),
            Status::Saved => Some(note("Provider settings saved.", theme.success)),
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
        let actions = if matches!(self.status, Status::ReloadFailed(_)) {
            h_flex().justify_end().child(
                Button::new("reload-settings")
                    .control(Tier::Secondary, Scale::Standard, false, cx)
                    .label("Reload settings")
                    .on_click(cx.listener(|card, _, window, cx| card.reload(window, cx))),
            )
        } else {
            h_flex().justify_end().child(
                Button::new("save-settings")
                    .control(Tier::Primary, Scale::Standard, !self.can_save(form, cx), cx)
                    .label("Save changes")
                    .loading(matches!(self.status, Status::Saving { .. }))
                    .on_click(cx.listener(|card, _, window, cx| card.save(window, cx))),
            )
        };
        card.children(feedback).child(actions)
    }
}

impl Card {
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
                v_flex().gap_1()
                    .child(label("Base URL"))
                    .child(text_field(Input::new(&form.url), cx).aria_label("Proxy base URL").disabled(locked))
                    .child(note(self.saved.url_hint.clone(), theme.muted_foreground)),
            )
            .child(
                v_flex().gap_1()
                    .child(label("Vault credential"))
                    .child(picker(&form.credential, "Vault credential", "Choose a Vault variable", locked || no_credentials || self.credentials.is_none(), cx))
                    .when_some(missing, |field, message| field.child(note(message, theme.warning)))
                    .when(no_credentials, |field| {
                        field.child(note("Add a credential in Vault to connect this provider.", theme.muted_foreground))
                    }),
            )
            .child(note("The configured proxy receives this provider's model requests, including any tool results they carry.", theme.muted_foreground))
            .child(
                h_flex().child(
                    Button::new("test-connection")
                        .control(Tier::Secondary, Scale::Standard, locked || form.test_request(cx).is_none(), cx)
                        .label("Test connection")
                        .loading(matches!(self.status, Status::Testing { .. }))
                        .on_click(cx.listener(|card, _, window, cx| card.test_connection(window, cx))),
                ),
            )
            .children(test_result)
            .child(self.model_editor(form, theme, cx))
    }

    fn model_editor(&self, form: &Form, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let locked = self.locked();
        let mut models = form.models.shown(&self.saved).peekable();
        let empty = models.peek().is_none();
        let no_choices = form.models.hidden(&self.saved).next().is_none();
        let mut rows = v_flex();
        for model in models {
            let model = model.to_owned();
            rows = rows.child(
                h_flex()
                    .id(SharedString::from(format!("model-{model}")))
                    .gap_2()
                    .justify_between()
                    .child(div().min_w_0().flex_1().text_sm().child(model.clone()))
                    .child(
                        Button::new("remove-model")
                            .control(Tier::Ghost, Scale::Compact, locked, cx)
                            .label("Remove")
                            .accessibility_label(format!("Remove {model}"))
                            .on_click(cx.listener(move |card, _, window, cx| {
                                card.edit_model(&model, false, window, cx)
                            })),
                    ),
            );
        }
        v_flex()
            .gap_2()
            .child(label("Models"))
            .child(note(self.saved.family_hint.clone(), theme.muted_foreground))
            .when(empty, |editor| {
                editor.child(note("No models are shown.", theme.muted_foreground))
            })
            .child(rows)
            .child(picker(&form.add_model, "Add model", "Add a listed model", locked || no_choices, cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().child(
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
            .child(note("Cross-family models depend on the proxy's protocol translation and may reject this provider's reasoning levels or service tiers.", theme.muted_foreground))
    }
}
