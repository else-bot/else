//! Forms a TSX page keeps in Rust while it shows, such as New Bot or a
//! category's editor: their fields and their request, under the form's own
//! owner. A page opens one, gets its id, reads its state and calls its
//! actions by that id, and closes it when it goes. A request the form sent
//! is held by the server ([`crate::session::spawn_held`]), so closing the
//! form does not cancel it.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use nsh_core::prelude::*;

struct Slot {
    owner: Owner,
    form: Rc<dyn Any>,
}

thread_local! {
    static FORMS: RefCell<HashMap<u32, Slot>> = RefCell::default();
    static NEXT: Cell<u32> = const { Cell::new(0) };
}

/// Opens a form `make` builds under an owner of its own; its id.
pub fn open<T: 'static>(make: impl FnOnce() -> T + 'static) -> u32 {
    // No parent: the page that asked may go before the form does.
    let (owner, form) = Owner::detached().run(|| nsh_core::element::create_root(make));
    let id = NEXT.with(|next| {
        next.set(next.get() + 1);
        next.get()
    });
    FORMS.with(|forms| {
        forms.borrow_mut().insert(
            id,
            Slot {
                owner,
                form: Rc::new(form),
            },
        )
    });
    id
}

/// Form `id`, when it is open and a `T`.
pub fn get<T: 'static>(id: u32) -> Result<Rc<T>, String> {
    FORMS
        .with(|forms| forms.borrow().get(&id).map(|slot| slot.form.clone()))
        .and_then(|form| form.downcast::<T>().ok())
        .ok_or_else(|| "This form is closed.".to_owned())
}

/// What `read` makes of form `id`, live, under the form's owner.
pub fn state<T: 'static, S: Clone + PartialEq + 'static>(
    id: u32,
    read: impl Fn(&T) -> S + 'static,
) -> Result<Memo<S>, String> {
    let form = get::<T>(id)?;
    let owner = FORMS.with(|forms| forms.borrow().get(&id).map(|slot| slot.owner));
    let owner = owner.ok_or_else(|| "This form is closed.".to_owned())?;
    Ok(owner.run(move || computed(move || read(&form))))
}

/// Closes form `id`; nothing when it is closed already.
pub fn close(id: u32) {
    if let Some(slot) = FORMS.with(|forms| forms.borrow_mut().remove(&id)) {
        slot.owner.dispose();
    }
}

/// Closes every form, as a switch of servers does: a form's requests go to
/// the server it was opened on.
pub fn close_all() {
    let slots: Vec<Slot> =
        FORMS.with(|forms| forms.borrow_mut().drain().map(|(_, slot)| slot).collect());
    for slot in slots {
        slot.owner.dispose();
    }
}
