//! Forms a TSX page keeps in Rust while it shows, such as New Bot, a
//! category's editor or a bot's model: their fields and their request,
//! under the form's own owner ([`crate::scopes`]). A page opens one, gets
//! its id (the form's one lease), reads its state and calls its actions by
//! that id, and closes it when it goes. A request the form sent is held by the server
//! ([`crate::session::spawn_held`]), so closing the form does not cancel it.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use nsh_core::prelude::*;

use crate::scopes::{Lease, Registry, Scopes};

thread_local! {
    static FORMS: Scopes<u32, Rc<dyn Any>> = Scopes::new("This form is closed.");
    static NEXT: Cell<u32> = const { Cell::new(0) };
}

/// Opens a form `make` builds under an owner of its own; its id.
pub fn open<T: 'static>(make: impl FnOnce() -> T) -> Lease {
    let key = NEXT.with(|next| {
        next.set(next.get().wrapping_add(1));
        next.get()
    });
    // A new key is never open: `make` is called, and the lease is the
    // form's only one.
    FORMS
        .open(key, || Ok(Rc::new(make()) as Rc<dyn Any>))
        .expect("making a form cannot fail")
}

/// Form `id`, when it is open and a `T`.
pub fn get<T: 'static>(id: Lease) -> Result<Rc<T>, String> {
    let scope = FORMS.leased(id)?;
    let form: Rc<dyn Any> = (**scope).clone();
    form.downcast::<T>()
        .map_err(|_| "This form is closed.".to_owned())
}

/// The owner form `id` lives under, for what must go with it.
pub fn owner(id: Lease) -> Result<Owner, String> {
    Ok(FORMS.leased(id)?.owner())
}

/// What `read` makes of form `id`, live, under the form's owner.
pub fn state<T: 'static, S: Clone + PartialEq + 'static>(
    id: Lease,
    read: impl Fn(&T) -> S + 'static,
) -> Result<Memo<S>, String> {
    let form = get::<T>(id)?;
    Ok(owner(id)?.run(move || computed(move || read(&form))))
}

/// Closes form `id`; nothing when it is closed already.
pub fn close(id: Lease) {
    FORMS.release(id);
}

/// Closes every form, as a switch of servers does: a form's requests go to
/// the server it was opened on.
pub fn close_all() {
    FORMS.close_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::element::Runtime;

    #[test]
    fn a_form_reads_as_what_it_was_opened_with_until_it_closes() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let id = open(|| 7_u8);
        assert_eq!(get::<u8>(id).as_deref(), Ok(&7));
        assert!(get::<u16>(id).is_err(), "another kind of form");
        close(id);
        assert_eq!(get::<u8>(id), Err("This form is closed.".to_owned()));
    }
}
