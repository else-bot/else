mod card;
mod defaults;
mod models;

use super::*;
use crate::controls::{Control as _, Scale, Tier};
use crate::panel_kit::page_heading;
use else_wire::provider_access::Credential;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::h_flex;
use gpui_kit::component::{FocusableExt as _, Selectable as _};

async fn vault_credentials(client: Arc<Client>) -> Result<Arc<[Credential]>, ClientError> {
    let entries = client.vault().await?;
    Ok(entries
        .into_iter()
        .flat_map(|entry| {
            entry.env.into_iter().map(move |variable| Credential {
                entry: entry.name.clone(),
                variable,
            })
        })
        .collect())
}

enum State {
    Loading {
        _task: Task<()>,
    },
    Failed(String),
    Ready {
        cards: Vec<Entity<card::Card>>,
        selected: usize,
        vault_error: Option<String>,
        _observers: Vec<Subscription>,
    },
}

pub(super) struct View {
    client: Arc<Client>,
    /// Holds the server's defaults and the providers a picker offers.
    app: Entity<ElseApp>,
    state: State,
    defaults: defaults::Editor,
    _app: Subscription,
}

impl View {
    pub(super) fn new(
        client: Arc<Client>,
        app: Entity<ElseApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        app.update(cx, |app, cx| app.reload_caps(window, cx));
        Self {
            state: Self::load(client.clone(), window, cx),
            client,
            defaults: defaults::Editor::Closed,
            _app: cx.observe(&app, |_, _, cx| cx.notify()),
            app,
        }
    }

    /// A provider changed, so its models and the server's default may have.
    fn provider_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| app.reload_caps(window, cx));
        self.defaults.providers_changed();
        cx.notify();
    }

    fn load(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> State {
        let task = cx.spawn_in(window, async move |this, cx| {
            let (providers, vault) = tokio::join!(
                client.clone().provider_access(),
                vault_credentials(client.clone())
            );
            let _ = this.update_in(cx, |view, window, cx| {
                view.state = match providers {
                    Ok(providers) => {
                        let (credentials, vault_error) = match vault {
                            Ok(credentials) => (Some(credentials), None),
                            Err(error) => (
                                None,
                                Some(format!("Couldn't load Vault credentials. {error}")),
                            ),
                        };
                        let cards: Vec<_> = providers
                            .into_iter()
                            .map(|saved| {
                                cx.new(|cx| {
                                    card::Card::new(
                                        client.clone(),
                                        saved,
                                        credentials.clone(),
                                        window,
                                        cx,
                                    )
                                })
                            })
                            .collect();
                        let _observers = cards
                            .iter()
                            .flat_map(|card| {
                                [
                                    cx.observe(card, |_, _, cx| cx.notify()),
                                    cx.subscribe_in(
                                        card,
                                        window,
                                        |view, _, _: &card::Changed, window, cx| {
                                            view.provider_changed(window, cx)
                                        },
                                    ),
                                ]
                            })
                            .collect();
                        State::Ready {
                            cards,
                            selected: 0,
                            vault_error,
                            _observers,
                        }
                    }
                    Err(error) => State::Failed(error.to_string()),
                };
                cx.notify();
            });
        });
        State::Loading { _task: task }
    }

    pub(super) fn has_unsaved_work(&self, cx: &App) -> bool {
        if self
            .defaults
            .has_unsaved_work(self.app.read(cx).defaults(), cx)
        {
            return true;
        }
        match &self.state {
            State::Ready { cards, .. } => {
                cards.iter().any(|card| card.read(cx).has_unsaved_work(cx))
            }
            _ => false,
        }
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let stacked = window.viewport_size().width < STACK_BELOW;
        let page = v_flex().gap_5().child(page_heading(
            "Providers",
            "Choose which providers bots use and how each connects on this server.",
            vec![],
            cx,
        ));
        match &self.state {
            State::Loading { .. } => page.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Loading provider settings…"),
            ),
            State::Failed(error) => page.child(
                v_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.warning)
                            .child(error.clone()),
                    )
                    .child(
                        Button::new("provider-access-retry")
                            .control(Tier::Secondary, Scale::Standard, false, cx)
                            .label("Retry")
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.state = Self::load(view.client.clone(), window, cx);
                                cx.notify();
                            })),
                    ),
            ),
            State::Ready {
                cards,
                selected,
                vault_error,
                ..
            } => page
                .when_some(vault_error.clone(), |page, error| {
                    page.child(div().text_sm().text_color(theme.warning).child(error))
                })
                .when(cards.is_empty(), |page| {
                    page.child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("No providers are configured."),
                    )
                })
                .when(!cards.is_empty(), |page| {
                    page.child(self.default_section(cx))
                })
                .when_some(cards.get(*selected).cloned(), |page, detail| {
                    let frame = if stacked {
                        v_flex()
                    } else {
                        h_flex().items_stretch()
                    };
                    page.child(
                        frame
                            .w_full()
                            .rounded(theme.radius_lg)
                            .border_1()
                            .border_color(theme.border)
                            .overflow_hidden()
                            .child(self.provider_list(cards, *selected, stacked, cx))
                            .child(detail),
                    )
                }),
        }
    }
}

/// Below this window width the provider list sits above the detail pane,
/// so the pane keeps room for its side-by-side fields.
const STACK_BELOW: Pixels = px(1000.);

impl View {
    fn provider_list(
        &self,
        cards: &[Entity<card::Card>],
        selected: usize,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let default = self
            .app
            .read(cx)
            .defaults()
            .map(|choice| choice.provider_id.clone());
        let list = if stacked {
            h_flex().flex_wrap().border_b_1()
        } else {
            v_flex().w(px(220.)).flex_none().border_r_1()
        };
        list.p_1p5()
            .gap_0p5()
            .border_color(theme.border)
            .bg(theme.foreground.opacity(0.02))
            .children(cards.iter().enumerate().map(|(index, card)| {
                let summary = card.read(cx).summary(cx);
                let current = index == selected;
                let dot = summary.health.color(cx);
                let is_default = default.as_ref() == Some(&summary.provider);
                Button::new(("provider-row", index))
                    .focus_ring(false)
                    .ghost()
                    .selected(current)
                    .toggled(current)
                    .cursor_pointer()
                    .when(stacked, |row| row.w(px(200.)))
                    .when(!stacked, |row| row.w_full())
                    .h_auto()
                    .px_2p5()
                    .py_2()
                    .rounded(theme.radius)
                    .accessibility_label(format!(
                        "{}, {}, {}{}{}",
                        summary.label,
                        summary.route,
                        summary.health.label(),
                        if is_default { ", default" } else { "" },
                        if summary.dirty {
                            ", unsaved changes"
                        } else {
                            ""
                        }
                    ))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let State::Ready { selected, .. } = &mut view.state {
                            *selected = index;
                            cx.notify();
                        }
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2p5()
                            .items_center()
                            .child(card::monogram(&summary.label, cx))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .text_left()
                                    .child(
                                        h_flex()
                                            .gap_1p5()
                                            .items_center()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(summary.label.clone())
                                            .when(is_default, |name| {
                                                name.child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::NORMAL)
                                                        .text_color(theme.muted_foreground)
                                                        .child("Default"),
                                                )
                                            }),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_1p5()
                                            .items_center()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(
                                                div()
                                                    .size(px(6.))
                                                    .flex_none()
                                                    .rounded_full()
                                                    .bg(dot),
                                            )
                                            .child(div().min_w_0().truncate().child(
                                                if summary.health == card::Health::Off {
                                                    "Off".into()
                                                } else {
                                                    summary.route
                                                },
                                            )),
                                    ),
                            )
                            .when(summary.dirty, |row| {
                                row.child(
                                    div()
                                        .size(px(6.))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(theme.foreground),
                                )
                            }),
                    )
            }))
    }
}
