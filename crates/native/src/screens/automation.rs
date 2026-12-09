//! The owner's controls for what wakes or watches a bot: watchers can be
//! stopped; mail, social and webhook triggers turned off or on and
//! deleted. Each request sets a value or removes the item, so a repeat is
//! harmless; the bot's live update shows the result.

use std::future::Future;

use uuid::Uuid;

use crate::api::ClientError;
use crate::session;

/// What deleting a mail or social trigger's confirmation says.
pub const DELETE_TRIGGER: &str =
    "It leaves the list and won't wake the bot again. Work already in progress finishes.";

/// What deleting a webhook's confirmation says.
pub const DELETE_WEBHOOK: &str = "Its URL stops working: calls are refused and won't wake the bot again. Work already in progress finishes.";

/// How a change that removes an item treats an item already gone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gone {
    /// Stopping or deleting: an item already gone is done.
    Done,
    /// Turning it off or on: an item gone is a failure to report.
    Failure,
}

/// Runs a change, then reads the bot's lists again so the row shows what
/// the server kept even without live updates; why it failed, if it did.
pub async fn run(
    bot: Uuid,
    gone: Gone,
    change: impl Future<Output = Result<(), ClientError>>,
) -> Result<(), String> {
    let result = match change.await {
        Ok(()) => Ok(()),
        Err(err)
            if gone == Gone::Done && matches!(err.code(), Some("not_found" | "not_active")) =>
        {
            Ok(())
        }
        Err(err) => Err(session::redact_keys(err.to_string())),
    };
    session::reload_chat(bot);
    result
}
