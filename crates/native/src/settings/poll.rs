//! A settings pane's report from the server, read again on a timer while
//! the pane shows: the first read, the last good one, and why the newest
//! read failed. A read that started before a newer one landed is dropped,
//! so a slow answer never replaces a fresher report.

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

use nsh_core::prelude::*;

use crate::session;

/// What a pane has of its report.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Loaded<T> {
    #[default]
    Loading,
    /// The first read failed; why.
    Failed(String),
    Ready(T),
    /// The last good report, and why the newest read failed.
    Stale(T, String),
}

impl<T> Loaded<T> {
    /// The newest report it has.
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Ready(value) | Self::Stale(value, _) => Some(value),
            _ => None,
        }
    }

    /// Why the newest read failed.
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(error) | Self::Stale(_, error) => Some(error),
            _ => None,
        }
    }

    /// Takes a read's result: a report replaces what it had; a failure
    /// keeps the last report, marked stale.
    pub fn settle(&mut self, result: Result<T, String>) {
        let previous = std::mem::take(self);
        *self = match (result, previous) {
            (Ok(value), _) => Self::Ready(value),
            (Err(error), Self::Ready(value) | Self::Stale(value, _)) => Self::Stale(value, error),
            (Err(error), _) => Self::Failed(error),
        };
    }

    /// Replaces the report with one an action returned.
    pub fn replace(&mut self, value: T) {
        *self = Self::Ready(value);
    }
}

/// Orders a pane's reads: each gets a ticket, and only a ticket newer than
/// the last one applied lands.
#[derive(Debug, Default)]
pub struct Tickets {
    issued: Cell<u64>,
    landed: Cell<u64>,
}

impl Tickets {
    pub fn issue(&self) -> u64 {
        let ticket = self.issued.get() + 1;
        self.issued.set(ticket);
        ticket
    }

    /// Whether `ticket`'s answer may land; it then becomes the newest.
    pub fn land(&self, ticket: u64) -> bool {
        if ticket <= self.landed.get() {
            return false;
        }
        self.landed.set(ticket);
        true
    }

    /// Drops every read under way: an action's answer is newer than them.
    pub fn supersede(&self) {
        self.landed.set(self.issued.get());
    }
}

/// A report read on a timer, under the owner it was started in.
pub struct Poll<T: Clone + PartialEq + 'static> {
    pub loaded: Signal<Loaded<T>>,
    tickets: Tickets,
}

impl<T: Clone + PartialEq + 'static> Poll<T> {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            loaded: signal(Loaded::Loading),
            tickets: Tickets::default(),
        })
    }

    /// Reads once with `fetch`.
    pub async fn read<F>(self: &Rc<Self>, fetch: &impl Fn() -> F)
    where
        F: Future<Output = Result<T, String>>,
    {
        let ticket = self.tickets.issue();
        let result = fetch().await.map_err(session::redact_keys);
        if self.tickets.land(ticket) {
            let _ = session::try_update(self.loaded, |loaded| loaded.settle(result));
        }
    }

    /// Reads now and then again after each `delay` (which may depend on
    /// what the pane has), while the current owner lives.
    pub fn start<F>(
        self: &Rc<Self>,
        fetch: impl Fn() -> F + 'static,
        delay: impl Fn(&Loaded<T>) -> Duration + 'static,
    ) where
        F: Future<Output = Result<T, String>> + 'static,
    {
        let this = self.clone();
        spawn(async move {
            loop {
                this.read(&fetch).await;
                let Some(wait) = this.loaded.try_get().map(|loaded| delay(&loaded)) else {
                    return;
                };
                timer(wait).await;
            }
        });
    }

    /// Lands what an action returned, ahead of any read under way.
    pub fn replace(&self, value: T) {
        self.tickets.supersede();
        let _ = session::try_update(self.loaded, |loaded| loaded.replace(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_keeps_the_last_report_and_a_first_failure_has_none() {
        let mut loaded = Loaded::Loading;
        loaded.settle(Err("Offline.".into()));
        assert_eq!(loaded, Loaded::Failed("Offline.".into()));
        loaded.settle(Ok(1));
        assert_eq!(loaded, Loaded::Ready(1));
        loaded.settle(Err("Offline.".into()));
        assert_eq!(loaded, Loaded::Stale(1, "Offline.".into()));
        assert_eq!(
            (loaded.value(), loaded.error()),
            (Some(&1), Some("Offline."))
        );
        loaded.settle(Ok(2));
        assert_eq!(loaded, Loaded::Ready(2));
    }

    #[test]
    fn an_older_read_never_lands_after_a_newer_one_or_an_action() {
        let tickets = Tickets::default();
        let (first, second) = (tickets.issue(), tickets.issue());
        assert!(tickets.land(second));
        assert!(!tickets.land(first), "the slower, older read is dropped");
        let third = tickets.issue();
        tickets.supersede();
        assert!(!tickets.land(third), "an action's answer is newer");
        assert!(tickets.land(tickets.issue()));
    }
}
