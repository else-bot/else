//! What a TSX page keeps open in Rust while it shows: a bot's details, a
//! chat's search, a form. Each lives under an owner of its own, with no
//! parent, since the page that opened it may go first; pages of the same
//! key share it, counted, and the last one to close disposes it.
//!
//! A registry is a thread-local `Scopes`, used through [`Registry`]:
//!
//! ```ignore
//! thread_local! {
//!     static PAGES: Scopes<Uuid, Page> = Scopes::new("These details are closed.");
//! }
//! PAGES.open(bot, || Ok(Page::new()))?;
//! let page = PAGES.get(&bot)?;
//! PAGES.release(&bot);
//! ```

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Deref;
use std::rc::Rc;
use std::thread::LocalKey;

use nsh_core::prelude::*;

/// One open scope: what it holds, the owner it was made under, and how
/// many pages hold it.
pub struct Scope<T> {
    open: Cell<u32>,
    owner: Owner,
    value: T,
}

impl<T> Scope<T> {
    /// The owner what it holds was made under; what is made under it goes
    /// with the scope.
    pub fn owner(&self) -> Owner {
        self.owner
    }
}

impl<T> Deref for Scope<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

/// The open scopes of one kind, by key.
pub struct Scopes<K, T> {
    /// What `get` says of a key that is not open.
    closed: &'static str,
    open: RefCell<HashMap<K, Rc<Scope<T>>>>,
}

impl<K, T> Scopes<K, T> {
    pub fn new(closed: &'static str) -> Self {
        Self {
            closed,
            open: RefCell::default(),
        }
    }
}

/// Opening, reading and closing the scopes of a thread-local [`Scopes`].
pub trait Registry<K, T> {
    /// Opens `key`'s scope with what `make` returns, made under the scope's
    /// new owner; or counts one more page when it is open already, without
    /// calling `make`. When `make` fails, nothing stays open.
    fn open(&'static self, key: K, make: impl FnOnce() -> Result<T, String>) -> Result<(), String>;

    /// `key`'s scope, while it is open.
    fn get(&'static self, key: &K) -> Result<Rc<Scope<T>>, String>;

    /// Counts one page of `key` fewer; the last disposes its scope. Nothing
    /// when it is not open.
    fn release(&'static self, key: &K);

    /// Disposes every scope, however many pages hold it, as a switch of
    /// servers does; a late `release` then finds nothing.
    fn close_all(&'static self);
}

impl<K: Hash + Eq + 'static, T: 'static> Registry<K, T> for LocalKey<Scopes<K, T>> {
    fn open(&'static self, key: K, make: impl FnOnce() -> Result<T, String>) -> Result<(), String> {
        if let Some(scope) = self.with(|s| s.open.borrow().get(&key).cloned()) {
            scope.open.set(scope.open.get() + 1);
            return Ok(());
        }
        let (owner, made) = Owner::detached().run(|| nsh_core::element::create_root(make));
        match made {
            Ok(value) => {
                let scope = Rc::new(Scope {
                    open: Cell::new(1),
                    owner,
                    value,
                });
                self.with(|s| s.open.borrow_mut().insert(key, scope));
                Ok(())
            }
            Err(err) => {
                owner.dispose();
                Err(err)
            }
        }
    }

    fn get(&'static self, key: &K) -> Result<Rc<Scope<T>>, String> {
        self.with(|s| {
            s.open
                .borrow()
                .get(key)
                .cloned()
                .ok_or_else(|| s.closed.to_owned())
        })
    }

    fn release(&'static self, key: &K) {
        let Some(scope) = self.with(|s| s.open.borrow().get(key).cloned()) else {
            return;
        };
        let left = scope.open.get().saturating_sub(1);
        scope.open.set(left);
        if left == 0 {
            self.with(|s| s.open.borrow_mut().remove(key));
            scope.owner.dispose();
        }
    }

    fn close_all(&'static self) {
        let open: Vec<_> = self.with(|s| s.open.borrow_mut().drain().collect());
        for (_, scope) in open {
            scope.owner.dispose();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::element::Runtime;

    thread_local! {
        static OPEN: Scopes<u32, Signal<u32>> = Scopes::new("It is closed.");
    }

    #[test]
    fn the_last_page_to_close_disposes_its_scope() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let made = Rc::new(Cell::new(0));
        let make = |made: Rc<Cell<u32>>| {
            move || {
                made.set(made.get() + 1);
                Ok(signal(7))
            }
        };
        OPEN.open(1, make(made.clone())).unwrap();
        OPEN.open(1, make(made.clone())).unwrap();
        assert_eq!(made.get(), 1, "the second page shares the first's scope");
        let scope = OPEN.get(&1).unwrap();
        assert_eq!(scope.get_untracked(), 7);
        OPEN.release(&1);
        assert!(scope.owner().is_live(), "one page still holds it");
        OPEN.release(&1);
        assert!(!scope.owner().is_live());
        assert_eq!(OPEN.get(&1).err().as_deref(), Some("It is closed."));
        OPEN.release(&1);
    }

    #[test]
    fn a_failed_open_leaves_nothing_open() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let failed = OPEN.open(2, || {
            let _ = signal(0);
            Err("No server.".to_owned())
        });
        assert_eq!(failed, Err("No server.".to_owned()));
        assert!(OPEN.get(&2).is_err());
    }

    #[test]
    fn closing_all_disposes_scopes_still_held() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        OPEN.open(3, || Ok(signal(0))).unwrap();
        OPEN.open(3, || Ok(signal(0))).unwrap();
        let scope = OPEN.get(&3).unwrap();
        OPEN.close_all();
        assert!(!scope.owner().is_live());
        assert!(OPEN.get(&3).is_err());
    }
}
