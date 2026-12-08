//! A bot asking for a Telegram, Discord or WhatsApp connection. Telegram
//! and Discord take a bot token; WhatsApp links the owner's account as a
//! device through a code scanned in WhatsApp. A connection the server
//! already has can be used instead. Done, the setup records which
//! connection the bot may use.

use else_client::request::Request;
use else_native::asks::social::{
    self as shared, SCAN_HELP, Step, Token, eyebrow as social_eyebrow, qr, use_label,
};
use else_wire::socials::{Connection, Pairing, SocialSetup};
use nsh_base::input;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::super::parts::colors;
use super::super::session;
use super::{Fill, button, eyebrow, failure, frame};

pub(super) fn card(setup: SocialSetup) -> impl IntoElement {
    // Creating the connection is its own request: once it exists, a retry
    // only finishes the setup with it and never creates it twice.
    let create = signal(Request::<Token>::Idle);
    let request = signal(Request::<Step>::Idle);
    let idle = move || !request.with(Request::busy) && !create.with(Request::busy);
    let id = setup.id;
    let provider = setup.provider;
    let token = signal(String::new());
    let existing = resource(
        || Some(()),
        move |(), _| {
            let client = session::server().client.clone();
            async move {
                shared::existing(client, provider)
                    .await
                    .map_err(|err| err.to_string())
            }
        },
    );
    let send = move |step: Step| {
        let client = session::server().client.clone();
        session::submit(request, step, move |step| step.send(client, id), |()| {});
    };
    let connect = move |typed: Token| {
        // The token leaves the field with the request, and the request
        // drops it once the server answered.
        token.set(String::new());
        let client = session::server().client.clone();
        session::submit(
            create,
            typed,
            move |typed| async move {
                match shared::connect(client, id, provider, typed).await {
                    // The bot is already connected under another request:
                    // list it so the owner can use it.
                    Err(err) if shared::is_conflict(&err) => {
                        existing.refetch();
                        Err(err)
                    }
                    result => result,
                }
            },
            move |connection: Connection| {
                create.try_set(Request::Idle);
                existing.refetch();
                send(Step::Use(connection.id));
            },
        );
    };
    let reuse = dynamic(move || {
        let connections = existing.get().filter(|c| !c.is_empty())?;
        Some(
            view()
                .gap_2()
                .child(
                    text("Or use one already connected")
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors::secondary()),
                )
                .children(
                    connections
                        .into_iter()
                        .map(|connection| {
                            let label = use_label(&connection);
                            button(label, Fill::Plain, idle, move || {
                                send(Step::Use(connection.id))
                            })
                            .into_element()
                        })
                        .collect::<Vec<_>>(),
                ),
        )
    });
    let entry = if provider.pairs() {
        pairing(id, request).into_element()
    } else {
        view()
            .gap_2()
            .child(
                input()
                    .min_h(px(40.0))
                    .px_3()
                    .rounded(px(10.0))
                    .bg(colors::fill())
                    .value(token)
                    .on_change(move |t: &str| token.set(t.to_owned()))
                    .masked(true)
                    .auto_capitalize(AutoCapitalize::None)
                    .auto_correct(false)
                    .placeholder("Bot token")
                    .text_size(px(15.0))
                    .text_color(colors::label())
                    .caret_color(|| color(colors::tint()))
                    .label(format!("{} bot token", provider.label())),
            )
            .child(provider.portal().map(|(label, url)| {
                button(
                    label,
                    Fill::Plain,
                    || true,
                    move || {
                        spawn(async move {
                            let _ = open_url(url).await;
                        });
                    },
                )
            }))
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(button("Decline", Fill::PlainDestructive, idle, move || {
                        send(Step::Cancel)
                    }))
                    .child(button(
                        "Connect",
                        Fill::Prominent,
                        move || idle() && token.with(|t| !t.trim().is_empty()),
                        move || connect(Token(token.get_untracked().trim().to_owned())),
                    )),
            )
            .into_element()
    };
    frame()
        .child(eyebrow(social_eyebrow(provider)))
        .child(
            text(format!("Connect {}", provider.label()))
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors::label()),
        )
        .child(
            text(setup.reason.clone())
                .text_size(px(15.0))
                .line_height(px(20.0))
                .text_color(colors::label()),
        )
        .child(
            text(provider.token_help())
                .text_size(px(13.0))
                .line_height(px(18.0))
                .text_color(colors::secondary()),
        )
        .child(entry)
        .child(reuse)
        .child(failure(create))
        .child(failure(request))
}

/// WhatsApp: a code to scan in WhatsApp → Linked devices, renewed by the
/// server until scanned; then Finish records the linked account.
fn pairing(setup: Uuid, request: Signal<Request<Step>>) -> impl IntoElement {
    let idle = move || !request.with(Request::busy);
    let state = signal(None::<Pairing>);
    let error = signal(None::<String>);
    let round = signal(0_u32);
    // Follows the pairing while the card shows: the server answers once
    // it changed past the revision the card has.
    effect(move || {
        round.get();
        state.set(None);
        let client = session::server().client.clone();
        spawn(shared::follow_pairing(
            client,
            setup,
            move |pairing| state.try_set(Some(pairing)),
            move |message| error.try_set(message),
        ));
    });
    let body = dynamic(move || {
        let shown = state.get();
        untracked(|| match shown {
            None | Some(Pairing::Starting) => text("Getting a code…")
                .text_size(px(15.0))
                .text_color(colors::secondary())
                .into_element(),
            Some(Pairing::Code { code, .. }) => view()
                .gap_2()
                .items_center()
                .child(qr(&code).map(|markup| {
                    svg(ImageSrc::svg_markup(&markup))
                        .w(px(220.0))
                        .h(px(220.0))
                        .rounded(px(8.0))
                        .bg(rgb(0xffffff))
                        .label("WhatsApp pairing code")
                }))
                .child(
                    text(SCAN_HELP)
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .text_center()
                        .text_color(colors::secondary()),
                )
                .into_element(),
            Some(Pairing::Paired { connection }) => {
                let id = connection.id;
                view()
                    .gap_2()
                    .child(
                        text(format!("Linked {}", connection.display_name))
                            .text_size(px(15.0))
                            .text_color(colors::label()),
                    )
                    .child(button("Finish", Fill::Prominent, idle, move || {
                        finish(setup, request, id)
                    }))
                    .into_element()
            }
            Some(Pairing::Expired) => view()
                .gap_2()
                .child(
                    text("The code expired before it was scanned.")
                        .text_size(px(15.0))
                        .text_color(colors::secondary()),
                )
                .child(button(
                    "New code",
                    Fill::Prominent,
                    || true,
                    move || round.update(|r| *r += 1),
                ))
                .into_element(),
            Some(Pairing::Failed { message }) => view()
                .gap_2()
                .child(
                    text(message)
                        .text_size(px(15.0))
                        .text_color(colors::destructive()),
                )
                .child(button(
                    "Try again",
                    Fill::Prominent,
                    || true,
                    move || round.update(|r| *r += 1),
                ))
                .into_element(),
            Some(_) => text("This pairing state is not supported by this app.")
                .text_size(px(15.0))
                .text_color(colors::secondary())
                .into_element(),
        })
    });
    view()
        .gap_2()
        .child(body)
        .child(dynamic(move || {
            error.get().map(|message| {
                text(message)
                    .text_size(px(13.0))
                    .text_color(colors::destructive())
            })
        }))
        .child(button("Decline", Fill::PlainDestructive, idle, move || {
            let client = session::server().client.clone();
            session::submit(
                request,
                Step::Cancel,
                move |_| client.cancel_social_setup(setup),
                |()| {},
            );
        }))
}

fn finish(setup: Uuid, request: Signal<Request<Step>>, connection: Uuid) {
    let client = session::server().client.clone();
    session::submit(
        request,
        Step::Use(connection),
        move |_| client.complete_social_setup(setup, connection, None),
        |()| {},
    );
}
