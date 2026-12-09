//! The Settings sheet's panes that read the connected server, for TSX:
//! Providers, Usage, Computers and Backups. Each pane opens as a scope
//! while it shows (`useScope`), reads its report on a timer ([`poll`]) and
//! sends its changes as requests whose unknown outcomes it shows as such.

pub mod backups;
pub mod computers;
pub mod poll;
pub mod providers;
pub mod usage;

use else_client::request::Request;
use nsh_core::prelude::*;

/// Closes every pane, as a switch of servers does: what they hold belongs
/// to the old server.
pub(crate) fn close_all() {
    backups::close_all();
    computers::close_all();
    providers::close_all();
    usage::close_all();
}

/// Where a pane's request is.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Status {
    /// It is under way.
    pub busy: bool,
    /// Why it failed, or why its outcome is unknown, without the owner key.
    pub problem: Option<String>,
    /// It may or may not have gone through; trying again repeats it.
    pub unconfirmed: bool,
}

pub fn request_status<Op>(request: &Request<Op>) -> Status {
    Status {
        busy: request.busy(),
        problem: crate::session::problem(request, crate::session::RETRY_SAFE),
        unconfirmed: request.unconfirmed(),
    }
}
