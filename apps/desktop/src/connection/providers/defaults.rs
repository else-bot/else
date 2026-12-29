//! The server's default provider and model, above the provider list.

use super::*;
use crate::profile_picker::ProfilePicker;
use else_wire::settings::ProfileChoice;

pub(super) enum Editor {
    Closed,
    Open {
        picker: Entity<ProfilePicker>,
        error: Option<String>,
        _picks: Subscription,
    },
    Saving {
        picker: Entity<ProfilePicker>,
        _picks: Subscription,
        _task: Task<()>,
    },
}

impl Editor {
    pub(super) fn has_unsaved_work(&self, saved: Option<&ProfileChoice>, cx: &App) -> bool {
        match self {
            Self::Closed => false,
            Self::Open { picker, .. } => picker.read(cx).choice().as_ref() != saved,
            Self::Saving { .. } => true,
        }
    }

    /// Closes an open picker, which still lists the providers from before.
    pub(super) fn providers_changed(&mut self) {
        if matches!(self, Self::Open { .. }) {
            *self = Self::Closed;
        }
    }
}

impl View {
    fn edit_defaults(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.app.update(cx, |app, cx| app.defaults_picker(cx)) else {
            return;
        };
        let picker = cx.new(|_| picker);
        self.defaults = Editor::Open {
            _picks: cx.observe(&picker, |_, _, cx| cx.notify()),
            picker,
            error: None,
        };
        cx.notify();
    }

    /// Saving the same choice again is safe, so a failed or unconfirmed
    /// save leaves the picker open to try again.
    fn save_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Editor::Open { picker, .. } = &self.defaults else {
            return;
        };
        let picker = picker.clone();
        let Some(choice) = picker.read(cx).choice() else {
            return;
        };
        picker.update(cx, |picker, cx| picker.set_disabled(true, cx));
        let client = self.client.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = client.set_defaults(choice).await;
            let _ = this.update_in(cx, |view, window, cx| {
                match result {
                    Ok(saved) => {
                        view.defaults = Editor::Closed;
                        view.app.update(cx, |app, cx| {
                            app.saved_defaults(saved, cx);
                            app.reload_caps(window, cx);
                        });
                    }
                    Err(error) => {
                        if let Editor::Saving { picker, .. } = &view.defaults {
                            let picker = picker.clone();
                            picker.update(cx, |picker, cx| picker.set_disabled(false, cx));
                            view.defaults = Editor::Open {
                                _picks: cx.observe(&picker, |_, _, cx| cx.notify()),
                                picker,
                                error: Some(error.to_string()),
                            };
                        }
                    }
                }
                cx.notify();
            });
        });
        self.defaults = Editor::Saving {
            _picks: cx.observe(&picker, |_, _, cx| cx.notify()),
            picker,
            _task: task,
        };
        cx.notify();
    }

    pub(super) fn default_section(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let app = self.app.read(cx);
        let saved = app.defaults().cloned();
        let label = app
            .defaults_label()
            .unwrap_or_else(|| "Not chosen".to_owned());
        let muted = |text: SharedString| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let row = h_flex()
            .gap_3()
            .items_center()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Default provider"),
                    )
                    .child(div().text_sm().child(label))
                    .child(muted(
                        "Used by bots without their own model, and preselected for new bots."
                            .into(),
                    )),
            )
            .when(matches!(self.defaults, Editor::Closed), |row| {
                row.child(
                    Button::new("change-default")
                        .control(Tier::Secondary, Scale::Standard, false, cx)
                        .label("Change")
                        .accessibility_label("Change the default provider")
                        .on_click(cx.listener(|view, _, _, cx| view.edit_defaults(cx))),
                )
            });
        let section = v_flex()
            .w_full()
            .p_4()
            .gap_4()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .child(row);
        let (picker, error, saving) = match &self.defaults {
            Editor::Closed => return section,
            Editor::Open { picker, error, .. } => (picker, error.clone(), false),
            Editor::Saving { picker, .. } => (picker, None, true),
        };
        let choice = picker.read(cx).choice();
        let ready = !saving && choice.is_some() && choice != saved;
        section
            .child(picker.clone())
            .when_some(error, |section, error| {
                section.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(format!("Couldn't save the default. {error}")),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-default")
                            .control(Tier::Ghost, Scale::Standard, saving, cx)
                            .label("Cancel")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.defaults = Editor::Closed;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("save-default")
                            .control(Tier::Primary, Scale::Standard, !ready, cx)
                            .label("Save default")
                            .loading(saving)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.save_defaults(window, cx)),
                            ),
                    ),
            )
    }
}
