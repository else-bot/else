mod card;
mod models;

use super::*;
use crate::controls::{Control as _, Scale, Tier};
use crate::panel_kit::page_heading;
use else_wire::provider_access::Credential;
use gpui_kit::component::button::Button;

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
        vault_error: Option<String>,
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
                        let cards = providers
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
                        State::Ready { cards, vault_error }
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
            State::Ready { cards, vault_error } => page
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
                .children(cards.iter().cloned()),
        }
    }
}
