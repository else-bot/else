//! What the side screens show and do, for Rust and TSX screens: searching
//! a chat, reading an email, the tray of what a bot waits on, where a
//! swiped row comes to rest; and the bot's details and the screens opened
//! from it (its model, rules, routines and triggers), which TSX imports as
//! the `Details` and `BotModel` modules ([`page`]).

pub mod automation;
pub mod details;
pub mod mail;
pub mod model;
mod page;
pub mod routine;
pub mod rules;
pub mod search;
pub mod swipe;
pub mod waits;

pub use page::{BotModel, Details};

use else_client::request::Request;

use crate::api::ClientError;
use crate::session;

/// `text` without the owner key, for an error the server or a proxy may
/// have quoted the request in.
pub(crate) fn redact(text: String) -> String {
    session::redact_keys(text)
}

/// Closes every details page and model picker, as a switch of servers
/// does: what they hold belongs to the old server.
pub(crate) fn close_all() {
    page::close_all();
}

/// What a request's footnote says: why it failed, without the owner key.
pub fn problem<Op>(request: &Request<Op>) -> Option<String> {
    request.error().map(|error| redact(error.to_owned()))
}

/// [`session::submit`], resolving with what `done` returned once the
/// server accepted `op`; `None` when it did not (the request then says
/// why), or when another request was under way.
pub(crate) async fn submit_and_wait<Op, T, R, F>(
    request: nsh_core::prelude::Signal<Request<Op>>,
    op: Op,
    send: impl FnOnce(Op) -> F + 'static,
    done: impl FnOnce(T) -> R + 'static,
) -> Option<R>
where
    Op: Clone + PartialEq + 'static,
    T: 'static,
    R: 'static,
    F: std::future::Future<Output = Result<T, ClientError>> + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    session::submit(request, op, send, move |value| {
        let _ = tx.send(done(value));
    });
    rx.await.ok()
}
