//! What the side screens show and do, for TSX: searching a chat, reading
//! an email, the tray of what a bot waits on; and the bot's details and the
//! screens opened from it (its model, rules, routines and triggers), which
//! share the bot's open data ([`bot`]).

pub mod automation;
mod bot;
pub mod bot_model;
pub mod details;
pub mod mail;
pub mod model;
pub mod profile;
pub mod routine;
pub mod rules;
pub mod search;
pub mod waits;

use else_client::request::Request;

use crate::session;

/// Closes every details page, as a switch of servers does: what they hold
/// belongs to the old server.
pub(crate) fn close_all() {
    bot::close_all();
}

/// What a request's footnote says: why it failed, without the owner key.
pub(crate) fn problem<Op>(request: &Request<Op>) -> Option<String> {
    session::problem(request, session::RETRY_SAFE)
}
