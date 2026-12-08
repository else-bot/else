//! A bot asking to connect an account: an MCP server's sign-in or an inbox.
//! The phone signs in as the desktop does (else_client::connect): the
//! provider's page opens in an iOS sign-in sheet, a loopback listener in
//! the app catches its redirect, and the API redeems it. The listener then
//! sends the sheet to the app's scheme, which closes it.

use else_client::connect::Consent;
use else_native::asks::connection::{self as shared, Action, Phase};
use else_wire::questions::Question;

use nsh_base::input;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::super::parts::colors;
use super::super::session;
use super::{Fill, button, eyebrow, frame};

/// Whether `question` asks to connect an account this card handles.
pub(super) fn handles(question: &Question) -> bool {
    Consent::of(question).is_some()
}

pub(super) fn card(bot: Uuid, question: Question) -> impl IntoElement {
    let consent = Consent::of(&question).expect("a connection question");
    let flow = shared::flow(
        session::server().client.clone(),
        bot,
        question.id,
        consent.clone(),
    );
    let phase = signal(Phase::Checking);
    let password = signal(String::new());
    let copy = shared::copy(&flow);
    // The note's own, as its closure keeps one.
    let note_copy = shared::copy(&flow);
    let takes_password = flow.takes_password();
    let flow = stored(flow);

    // The account may be connected already, from another card or bot.
    let check = move || {
        phase.set(Phase::Checking);
        let flow = flow.get();
        session::spawn_held(async move {
            let result = flow.recover().await;
            phase.try_set(Phase::of(result, None));
        });
    };
    check();

    let sign_in = move || {
        phase.set(Phase::SigningIn);
        let flow = flow.get();
        session::spawn_held(async move {
            let exchanging = move || {
                phase.try_set(Phase::Exchanging);
            };
            let hint = match shared::signed_in(&flow, exchanging).await {
                Ok(()) => {
                    phase.try_set(Phase::Confirming);
                    phase.try_set(shared::confirm(&flow).await);
                    return;
                }
                Err(error) => error,
            };
            let result = flow.recover().await;
            phase.try_set(Phase::of(result, Some(hint)));
        });
    };
    let save_password = move || {
        let typed = password.get_untracked().trim().to_owned();
        if typed.is_empty() {
            phase.set(Phase::Ready(Some(
                "Paste the app-specific password first.".into(),
            )));
            return;
        }
        // The password leaves the field with the request.
        password.set(String::new());
        phase.set(Phase::Exchanging);
        let flow = flow.get();
        session::spawn_held(async move {
            let confirming = move || {
                phase.try_set(Phase::Confirming);
            };
            phase.try_set(shared::save_password(&flow, typed, confirming).await);
        });
    };
    let confirm = move || {
        phase.set(Phase::Confirming);
        let flow = flow.get();
        session::spawn_held(async move {
            phase.try_set(shared::confirm(&flow).await);
        });
    };
    let decline = move || {
        phase.set(Phase::Cancelling);
        let flow = flow.get();
        session::spawn_held(async move {
            let result = flow.cancel().await;
            phase.try_set(Phase::of(result, None));
        });
    };

    // An MCP card's context already names the provider and its scopes;
    // an inbox card names the address.
    let account = shared::account(&consent);
    let actions =
        dynamic(move || {
            let current = phase.get();
            let Some((label, action)) = current.action(&copy, takes_password) else {
                return text(current.working().unwrap_or_default())
                    .text_size(px(15.0))
                    .text_color(colors::secondary())
                    .into_element();
            };
            let press: Box<dyn Fn()> = match action {
                Action::Confirm => Box::new(confirm),
                Action::Check => Box::new(check),
                Action::SignIn => Box::new(sign_in),
                Action::SavePassword => Box::new(save_password),
            };
            let can_decline = current.can_decline();
            untracked(|| {
                view()
                    .gap_2()
                    .child(
                        (takes_password && matches!(current, Phase::Ready(_))).then(|| {
                            input()
                                .min_h(px(40.0))
                                .px_3()
                                .rounded(px(10.0))
                                .bg(colors::fill())
                                .value(password)
                                .on_change(move |t: &str| password.set(t.to_owned()))
                                .masked(true)
                                .auto_capitalize(AutoCapitalize::None)
                                .auto_correct(false)
                                .placeholder("App-specific password")
                                .text_size(px(15.0))
                                .text_color(colors::label())
                                .caret_color(|| color(colors::tint()))
                                .label("App-specific password")
                        }),
                    )
                    .child(
                        view()
                            .flex_row()
                            .gap_2()
                            .child(can_decline.then(|| {
                                button("Decline", Fill::PlainDestructive, || true, decline)
                            }))
                            .child(button(label, Fill::Prominent, || true, press)),
                    )
                    .into_element()
            })
        });
    let note = dynamic(move || {
        let (message, failed) = phase.get().note(&note_copy)?;
        Some(
            text(message)
                .text_size(px(13.0))
                .line_height(px(18.0))
                .text_color(if failed {
                    colors::destructive()
                } else {
                    colors::secondary()
                }),
        )
    });
    frame()
        .child(eyebrow("CONNECT AN ACCOUNT"))
        .child(
            text(question.title.clone())
                .text_size(px(17.0))
                .line_height(px(22.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors::label()),
        )
        .child(
            question
                .context
                .clone()
                .filter(|c| !c.trim().is_empty())
                .map(|context| {
                    text(context)
                        .text_size(px(15.0))
                        .line_height(px(20.0))
                        .text_color(colors::secondary())
                }),
        )
        .child(account.map(|account| {
            text(account)
                .selectable(true)
                .text_size(px(15.0))
                .text_color(colors::label())
        }))
        .child(actions)
        .child(note)
}
