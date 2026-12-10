//! The Settings sheet's panes that read and change what the connected
//! server keeps. Email, Socials, MCP, Skills and Vault manage what it shares
//! with every bot: each is a form ([`crate::forms`]) the page opens with it
//! and closes when it goes, so what it loaded, typed or revealed goes with
//! it. Providers, Usage, Computers and Backups open as a scope while they
//! show (`useScope`), read their report on a timer ([`poll`]) and send their
//! changes as requests whose unknown outcomes they show as such.

pub mod backups;
pub mod computers;
pub mod email;
pub mod mcp;
pub mod poll;
pub mod providers;
pub mod skills;
pub mod socials;
pub mod usage;
pub mod vault;

use std::cell::Cell;
use std::rc::Rc;

use else_client::request::Request;
use nsh_core::prelude::*;

use crate::api::ClientError;
use crate::session;

/// A list a pane loads from the server.
#[derive(Debug, Clone, PartialEq)]
pub enum Load<T> {
    Loading,
    Ready(Vec<T>),
    /// The last load failed; what an earlier one brought stays shown.
    Failed {
        kept: Option<Vec<T>>,
        error: String,
    },
}

impl<T> Load<T> {
    /// What the pane shows, once a load brought it.
    pub fn items(&self) -> Option<&[T]> {
        match self {
            Self::Ready(items)
            | Self::Failed {
                kept: Some(items), ..
            } => Some(items),
            Self::Loading | Self::Failed { kept: None, .. } => None,
        }
    }

    /// Why the last load failed.
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { error, .. } => Some(error),
            _ => None,
        }
    }

    /// The list after a load that ended with `result`.
    fn settled(self, result: Result<Vec<T>, String>) -> Self {
        match result {
            Ok(items) => Self::Ready(items),
            Err(error) => Self::Failed {
                kept: match self {
                    Self::Ready(items)
                    | Self::Failed {
                        kept: Some(items), ..
                    } => Some(items),
                    Self::Loading | Self::Failed { kept: None, .. } => None,
                },
                error,
            },
        }
    }
}

/// A pane's list and its loads: only the latest load counts.
pub struct Listing<T: 'static> {
    pub load: Signal<Load<T>>,
    latest: Rc<Cell<u64>>,
}

impl<T: 'static> Clone for Listing<T> {
    fn clone(&self) -> Self {
        Self {
            load: self.load,
            latest: self.latest.clone(),
        }
    }
}

impl<T: Clone + PartialEq + 'static> Listing<T> {
    /// A list still loading, owned by the caller's owner.
    pub fn new() -> Self {
        Self {
            load: signal(Load::Loading),
            latest: Rc::default(),
        }
    }

    /// Loads the list again with `fetch`, under `owner`: a load that ends
    /// after a newer one started, or after the pane went, changes nothing.
    pub fn reload(
        &self,
        owner: Owner,
        fetch: impl std::future::Future<Output = Result<Vec<T>, ClientError>> + 'static,
    ) {
        let latest = self.latest.clone();
        let attempt = latest.get() + 1;
        latest.set(attempt);
        let load = self.load;
        owner.run(|| {
            spawn(async move {
                let result = fetch.await;
                if latest.get() != attempt {
                    return;
                }
                let result = result.map_err(|err| session::redact_keys(err.to_string()));
                session::try_update(load, |now| {
                    *now = std::mem::replace(now, Load::Loading).settled(result);
                });
            });
        });
    }

    /// Changes the loaded list in place, as an action the server accepted
    /// changed it; nothing before a load brought it.
    pub fn edit(&self, change: impl FnOnce(&mut Vec<T>)) {
        session::try_update(self.load, |now| match now {
            Load::Ready(items)
            | Load::Failed {
                kept: Some(items), ..
            } => change(items),
            Load::Loading | Load::Failed { kept: None, .. } => {}
        });
    }
}

/// How a removal ended once the list was read again where its answer was
/// lost: a removal the server already made, or whose item the list no longer
/// has, is done. `still_listed` is `None` when the list could not be read.
pub fn reconcile_removal(
    removed: Result<(), ClientError>,
    still_listed: Option<bool>,
) -> Result<(), ClientError> {
    match removed {
        Ok(()) => Ok(()),
        // Gone already: an earlier try removed it.
        Err(ClientError::Api { status: 404, .. }) => Ok(()),
        Err(err) if err.outcome_unknown() && still_listed == Some(false) => Ok(()),
        Err(err) => Err(err),
    }
}

/// Removes an item with `remove`; when the answer is lost, reads the list
/// with `listed` (whether the item is still on it) to settle it.
pub async fn remove_reconciled<R, L>(remove: R, listed: L) -> Result<(), ClientError>
where
    R: std::future::Future<Output = Result<(), ClientError>>,
    L: std::future::Future<Output = Result<bool, ClientError>>,
{
    match remove.await {
        Err(err) if err.outcome_unknown() => {
            let still = listed.await.ok();
            reconcile_removal(Err(err), still)
        }
        other => reconcile_removal(other, None),
    }
}

/// What a removal's footnote says: why it failed, or that the server may
/// have removed it and removing again is safe (a second removal of a gone
/// item counts as done).
pub(crate) fn removal_problem<Op>(request: &Request<Op>) -> Option<String> {
    session::problem(request, session::RETRY_SAFE)
}

/// Whether `text` holds `query`, which the caller trimmed and lowercased.
pub(crate) fn contains(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}

/// A search query as the panes compare it.
pub(crate) fn normalize(query: &str) -> String {
    query.trim().to_lowercase()
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn api(status: u16) -> ClientError {
        ClientError::Api {
            status,
            code: "x".into(),
            message: String::new(),
            retryable: false,
        }
    }

    #[test]
    fn a_lost_removal_is_done_once_the_list_no_longer_has_it() {
        assert!(reconcile_removal(Ok(()), None).is_ok());
        assert!(
            reconcile_removal(Err(api(404)), None).is_ok(),
            "gone already"
        );
        assert!(reconcile_removal(Err(api(502)), Some(false)).is_ok());
        assert!(reconcile_removal(Err(api(502)), Some(true)).is_err());
        assert!(
            reconcile_removal(Err(api(502)), None).is_err(),
            "the list could not be read"
        );
        assert!(
            reconcile_removal(Err(api(409)), Some(false)).is_err(),
            "a refusal stays a refusal"
        );
    }

    #[test]
    fn a_failed_load_keeps_what_the_last_one_brought() {
        let ready = Load::Ready(vec![1]).settled(Err("offline".into()));
        assert_eq!(
            ready,
            Load::Failed {
                kept: Some(vec![1]),
                error: "offline".into()
            }
        );
        assert_eq!(ready.items(), Some(&[1][..]));
        let first = Load::<u8>::Loading.settled(Err("offline".into()));
        assert_eq!(first.items(), None);
        assert_eq!(first.error(), Some("offline"));
        assert_eq!(first.settled(Ok(vec![2])), Load::Ready(vec![2]));
    }
}
