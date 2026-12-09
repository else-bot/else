//! What a TSX page keeps open in Rust while it shows: a bot's details, a
//! chat's search, a form. Each lives under an owner of its own, with no
//! parent, since the page that opened it may go first; pages of the same
//! key share it.
//!
//! Each open hands its page a [`Lease`] of its own, which the page closes
//! once: the scope goes when its last lease closes. A lease has an owner
//! of its own too, for what one page reads of the scope (a memo), which
//! goes when that page closes rather than with the scope. A lease closed again,
//! or one from before a switch of servers ([`Registry::close_all`]), closes
//! nothing, so a late close never takes a scope opened since by another
//! page of the same key.
//!
//! A registry is a thread-local `Scopes`, used through [`Registry`]:
//!
//! ```ignore
//! thread_local! {
//!     static PAGES: Scopes<Uuid, Page> = Scopes::new("These details are closed.");
//! }
//! let lease = PAGES.open(bot, || Ok(Page::new()))?;
//! let page = PAGES.get(&bot)?;
//! PAGES.release(lease);
//! ```

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Deref;
use std::rc::Rc;
use std::thread::LocalKey;

use nsh_core::prelude::*;

/// One page's hold on a scope, as its open returned it. Unique within its
/// registry; closing it a second time does nothing.
pub type Lease = u32;

/// One open scope: what it holds, the owner it was made under, and how
/// many leases hold it.
pub struct Scope<T> {
    leases: Cell<u32>,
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

/// A scope as one lease holds it: the scope, and the page's own owner.
pub struct Lent<T> {
    scope: Rc<Scope<T>>,
    page: Owner,
}

impl<T> Lent<T> {
    /// The scope it holds.
    pub fn scope(&self) -> &Rc<Scope<T>> {
        &self.scope
    }

    /// The owner of what this page reads of the scope: it goes when the
    /// lease closes, or with the scope.
    pub fn page(&self) -> Owner {
        self.page
    }
}

impl<T> Deref for Lent<T> {
    type Target = Scope<T>;

    fn deref(&self) -> &Scope<T> {
        &self.scope
    }
}

/// An open lease: the key it holds and its page's owner.
struct Held<K> {
    key: K,
    page: Owner,
}

/// The open scopes of one kind, by key, and the leases that hold them.
pub struct Scopes<K, T> {
    /// What `get` says of a key or lease that is not open.
    closed: &'static str,
    open: RefCell<HashMap<K, Rc<Scope<T>>>>,
    leases: RefCell<HashMap<Lease, Held<K>>>,
    /// The last lease handed out.
    last: Cell<Lease>,
}

impl<K, T> Scopes<K, T> {
    pub fn new(closed: &'static str) -> Self {
        Self {
            closed,
            open: RefCell::default(),
            leases: RefCell::default(),
            last: Cell::new(0),
        }
    }
}

/// Opening, reading and closing the scopes of a thread-local [`Scopes`].
pub trait Registry<K, T> {
    /// Opens `key`'s scope with what `make` returns, made under the scope's
    /// new owner, or shares it when it is open already, without calling
    /// `make`; a new lease on it either way. When `make` fails, nothing
    /// stays open.
    fn open(
        &'static self,
        key: K,
        make: impl FnOnce() -> Result<T, String>,
    ) -> Result<Lease, String>;

    /// `key`'s scope, while it is open.
    fn get(&'static self, key: &K) -> Result<Rc<Scope<T>>, String>;

    /// The scope `lease` holds, with its page's owner, while that lease is
    /// open.
    fn leased(&'static self, lease: Lease) -> Result<Lent<T>, String>;

    /// Closes `lease` and disposes its page's owner; the last lease on a
    /// scope disposes it. Nothing when
    /// the lease is closed already or from before [`Self::close_all`].
    fn release(&'static self, lease: Lease);

    /// Disposes every scope, however many leases hold it, as a switch of
    /// servers does; those leases then close nothing.
    fn close_all(&'static self);
}

impl<K: Hash + Eq + Clone + 'static, T: 'static> Registry<K, T> for LocalKey<Scopes<K, T>> {
    fn open(
        &'static self,
        key: K,
        make: impl FnOnce() -> Result<T, String>,
    ) -> Result<Lease, String> {
        let shared = self.with(|s| s.open.borrow().get(&key).cloned());
        let scope = match shared {
            Some(scope) => scope,
            None => {
                let (owner, made) = Owner::detached().run(|| nsh_core::element::create_root(make));
                let value = made.inspect_err(|_| owner.dispose())?;
                let scope = Rc::new(Scope {
                    leases: Cell::new(0),
                    owner,
                    value,
                });
                self.with(|s| s.open.borrow_mut().insert(key.clone(), scope.clone()));
                scope
            }
        };
        scope.leases.set(scope.leases.get() + 1);
        let (page, ()) = Owner::detached().run(|| nsh_core::element::create_root(|| ()));
        Ok(self.with(|s| {
            let lease = s.last.get().wrapping_add(1);
            s.last.set(lease);
            s.leases.borrow_mut().insert(lease, Held { key, page });
            lease
        }))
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

    fn leased(&'static self, lease: Lease) -> Result<Lent<T>, String> {
        let held = self.with(|s| {
            s.leases
                .borrow()
                .get(&lease)
                .map(|held| (held.key.clone(), held.page))
        });
        match held {
            Some((key, page)) => Ok(Lent {
                scope: self.get(&key)?,
                page,
            }),
            None => Err(self.with(|s| s.closed.to_owned())),
        }
    }

    fn release(&'static self, lease: Lease) {
        let Some(Held { key, page }) = self.with(|s| s.leases.borrow_mut().remove(&lease)) else {
            return;
        };
        page.dispose();
        let Ok(scope) = self.get(&key) else { return };
        let left = scope.leases.get().saturating_sub(1);
        scope.leases.set(left);
        if left == 0 {
            self.with(|s| s.open.borrow_mut().remove(&key));
            scope.owner.dispose();
        }
    }

    fn close_all(&'static self) {
        let (leases, open): (Vec<_>, Vec<_>) = self.with(|s| {
            (
                s.leases.borrow_mut().drain().collect(),
                s.open.borrow_mut().drain().collect(),
            )
        });
        for (_, held) in leases {
            held.page.dispose();
        }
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
    fn the_last_lease_to_close_disposes_its_scope() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let made = Rc::new(Cell::new(0));
        let make = |made: Rc<Cell<u32>>| {
            move || {
                made.set(made.get() + 1);
                Ok(signal(7))
            }
        };
        let first = OPEN.open(1, make(made.clone())).unwrap();
        let second = OPEN.open(1, make(made.clone())).unwrap();
        assert_ne!(first, second);
        assert_eq!(made.get(), 1, "the second page shares the first's scope");
        let scope = OPEN.get(&1).unwrap();
        assert_eq!(OPEN.leased(second).unwrap().get_untracked(), 7);
        OPEN.release(first);
        assert!(scope.owner().is_live(), "one page still holds it");
        assert_eq!(OPEN.leased(first).err().as_deref(), Some("It is closed."));
        OPEN.release(second);
        assert!(!scope.owner().is_live());
        assert_eq!(OPEN.get(&1).err().as_deref(), Some("It is closed."));
    }

    #[test]
    fn a_lease_closes_once() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let first = OPEN.open(4, || Ok(signal(0))).unwrap();
        let second = OPEN.open(4, || Ok(signal(0))).unwrap();
        let scope = OPEN.get(&4).unwrap();
        OPEN.release(first);
        OPEN.release(first);
        assert!(scope.owner().is_live(), "the second page's lease holds it");
        assert!(OPEN.leased(second).is_ok());
        OPEN.release(second);
        assert!(!scope.owner().is_live());
    }

    #[test]
    fn what_a_page_reads_goes_when_its_lease_closes() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let first = OPEN.open(5, || Ok(signal(2))).unwrap();
        let second = OPEN.open(5, || Ok(signal(2))).unwrap();
        let lent = OPEN.leased(first).unwrap();
        let value = **lent;
        let read = lent.page().run(|| computed(move || value.get() * 10));
        assert_eq!(read.get_untracked(), 20);
        OPEN.release(first);
        assert!(!lent.page().is_live(), "the page's read went with it");
        assert!(
            lent.owner().is_live(),
            "the other page still holds the scope"
        );
        let other = OPEN.leased(second).unwrap();
        OPEN.close_all();
        assert!(!other.page().is_live());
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
    fn a_lease_from_before_closing_all_leaves_a_reopened_scope_open() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let stale = OPEN.open(3, || Ok(signal(0))).unwrap();
        let old = OPEN.get(&3).unwrap();
        OPEN.close_all();
        assert!(!old.owner().is_live());
        assert!(OPEN.get(&3).is_err());
        let fresh = OPEN.open(3, || Ok(signal(1))).unwrap();
        OPEN.release(stale);
        let reopened = OPEN.get(&3).unwrap();
        assert!(reopened.owner().is_live(), "the late close took nothing");
        assert_eq!(OPEN.leased(fresh).unwrap().get_untracked(), 1);
        OPEN.release(fresh);
        assert!(!reopened.owner().is_live());
    }
}
