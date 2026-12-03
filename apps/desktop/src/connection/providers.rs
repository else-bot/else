mod card;
mod models;

use super::*;
use crate::controls::{Control as _, Scale, Tier};
use crate::panel_kit::page_heading;
use else_wire::provider_access::Credential;
use gpui_kit::component::button::Button;
use gpui_kit::component::h_flex;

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
    state: State,
}

impl View {
    pub(super) fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            state: Self::load(client.clone(), window, cx),
            client,
        }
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
                            .map(|card| cx.observe(card, |_, _, cx| cx.notify()))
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
        match &self.state {
            State::Ready { cards, .. } => {
                cards.iter().any(|card| card.read(cx).has_unsaved_work(cx))
            }
            _ => false,
        }
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = v_flex().gap_5().child(page_heading(
            "Providers",
            "Choose how each provider connects on this server.",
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
                .when_some(cards.get(*selected).cloned(), |page, detail| {
                    page.child(
                        h_flex()
                            .w_full()
                            .items_stretch()
                            .rounded(theme.radius_lg)
                            .border_1()
                            .border_color(theme.border)
                            .overflow_hidden()
                            .child(self.provider_list(cards, *selected, cx))
                            .child(detail),
                    )
                }),
        }
    }
}

impl View {
    fn provider_list(
        &self,
        cards: &[Entity<card::Card>],
        selected: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        v_flex()
            .w(px(220.))
            .flex_none()
            .p_1p5()
            .gap_0p5()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.foreground.opacity(0.02))
            .children(cards.iter().enumerate().map(|(index, card)| {
                let summary = card.read(cx).summary(cx);
                let current = index == selected;
                let dot = if summary.available {
                    theme.success
                } else {
                    theme.danger
                };
                h_flex()
                    .id(("provider-row", index))
                    .w_full()
                    .gap_2p5()
                    .items_center()
                    .px_2p5()
                    .py_2()
                    .rounded(theme.radius)
                    .when(current, |row| row.bg(theme.foreground.opacity(0.08)))
                    .when(!current, |row| {
                        row.cursor_pointer()
                            .hover(|style| style.bg(theme.foreground.opacity(0.04)))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if let State::Ready { selected, .. } = &mut view.state {
                                    *selected = index;
                                    cx.notify();
                                }
                            }))
                    })
                    .child(card::monogram(&summary.label, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(summary.label.clone()),
                            )
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(div().size(px(6.)).flex_none().rounded_full().bg(dot))
                                    .child(div().min_w_0().truncate().child(summary.route)),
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
                    })
            }))
    }
}
