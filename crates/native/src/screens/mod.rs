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

use crate::session;

/// Closes every details page and model picker, as a switch of servers
/// does: what they hold belongs to the old server.
pub(crate) fn close_all() {
    page::close_all();
}

/// What a request's footnote says: why it failed, without the owner key.
pub(crate) fn problem<Op>(request: &Request<Op>) -> Option<String> {
    session::problem(request, session::RETRY_SAFE)
}
