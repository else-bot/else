//! What the side screens show and do, for TSX: searching a chat, reading
//! an email, the tray of what a bot waits on; and the bot's details and the
//! screens opened from it (its model, rules, routines and triggers), which
//! share the bot's open data ([`bot`]).

pub mod automation;
mod bot;
pub mod bot_forms;
pub mod bot_model;
pub mod categories;
pub mod details;
pub mod mail;
pub mod model;
mod new_bot;
pub mod profile;
pub mod routine;
pub mod rules;
pub mod search;
pub mod waits;
pub mod welcome;

use else_client::request::Request;
use nsh_core::prelude::*;

use crate::session;

/// Closes every details page, model picker and search, as a switch of servers does: what
/// they hold belongs to the old server.
pub(crate) fn close_all() {
    bot::close_all();
    bot_model::close_all();
    search::close_all();
    crate::computer::close_all();
    crate::settings::close_all();
}

/// Where a request is, as a screen shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RequestStatus {
    /// It is under way.
    pub busy: bool,
    /// Why it failed, without the owner key.
    pub problem: Option<String>,
}

impl RequestStatus {
    pub fn of<Op>(request: &Request<Op>) -> Self {
        Self {
            busy: request.busy(),
            problem: problem(request),
        }
    }
}

/// What a request's footnote says: why it failed, without the owner key.
pub(crate) fn problem<Op>(request: &Request<Op>) -> Option<String> {
    session::problem(request, session::RETRY_SAFE)
}
