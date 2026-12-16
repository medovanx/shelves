//! C# `event` / delegate fields.
//!
//! `Event<A>` is a multicast list of `Fn(&A)` handlers (C# `event Action<A>`; use `Event<()>` for `event Action`).
//! `raise` copies the handler list first, so a handler may add or remove handlers, raise other events, or even drop the
//! object that owns the event, without a `RefCell` double borrow. Arguments that handlers change (C# `e.Handled = true`)
//! carry `Cell`s, so handlers only ever get `&A`.
//!
//! `Callback<A, R>` is a single replaceable function (C# `Func<A, R>` properties such as `DesktopInput.IsDesktop`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Identifies a handler added to an [`Event`], for [`Event::remove`] (C# `-=`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct EventToken(u64);

/// One subscribed handler.
type Handler<A> = Rc<dyn Fn(&A)>;

/// C# `event Action<A>`.
pub struct Event<A: ?Sized> {
    handlers: RefCell<Vec<(u64, Handler<A>)>>,
    next: Cell<u64>,
}

impl<A: ?Sized> Default for Event<A> {
    fn default() -> Self {
        Event { handlers: RefCell::new(Vec::new()), next: Cell::new(1) }
    }
}

impl<A: ?Sized> Event<A> {
    pub fn new() -> Self {
        Self::default()
    }
    /// C# `+=`.
    pub fn add(&self, f: impl Fn(&A) + 'static) -> EventToken {
        let id = self.next.get();
        self.next.set(id + 1);
        self.handlers.borrow_mut().push((id, Rc::new(f)));
        EventToken(id)
    }
    /// C# `-=` (by the token `add` returned).
    #[cfg(test)]
    pub fn remove(&self, t: EventToken) {
        self.handlers.borrow_mut().retain(|(id, _)| *id != t.0);
    }
    /// C# `X?.Invoke(args)`: calls every handler in the order added.
    pub fn raise(&self, args: &A) {
        let list: Vec<Handler<A>> = self.handlers.borrow().iter().map(|(_, f)| f.clone()).collect();
        for f in list {
            f(args);
        }
    }
}

impl Event<()> {
    /// `raise(&())` for events without arguments.
    pub fn fire(&self) {
        self.raise(&());
    }
}

/// A replaceable single function (C# `Func<A, R>` property with a default).
pub struct Callback<A, R> {
    f: RefCell<Rc<dyn Fn(A) -> R>>,
}

impl<A: 'static, R: 'static> Callback<A, R> {
    pub fn new(f: impl Fn(A) -> R + 'static) -> Self {
        Callback { f: RefCell::new(Rc::new(f)) }
    }
    /// C# `X = ...`.
    pub fn set(&self, f: impl Fn(A) -> R + 'static) {
        *self.f.borrow_mut() = Rc::new(f);
    }
    /// C# `X(args)`. The function is cloned out first, so it may replace itself.
    pub fn call(&self, a: A) -> R {
        let f = self.f.borrow().clone();
        f(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handlers_run_in_order_and_can_be_removed() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let ev: Event<i32> = Event::new();
        let l1 = log.clone();
        let t1 = ev.add(move |v| l1.borrow_mut().push(("a", *v)));
        let l2 = log.clone();
        ev.add(move |v| l2.borrow_mut().push(("b", *v)));
        ev.raise(&1);
        ev.remove(t1);
        ev.raise(&2);
        assert_eq!(*log.borrow(), vec![("a", 1), ("b", 1), ("b", 2)]);
    }

    #[test]
    fn a_handler_may_add_handlers_while_raised() {
        let ev: Rc<Event<()>> = Rc::new(Event::new());
        let count = Rc::new(Cell::new(0));
        let (e2, c2) = (Rc::downgrade(&ev), count.clone());
        ev.add(move |_| {
            c2.set(c2.get() + 1);
            if let Some(e) = e2.upgrade() {
                let c3 = c2.clone();
                e.add(move |_| c3.set(c3.get() + 10));
            }
        });
        ev.fire();
        assert_eq!(count.get(), 1);
        ev.fire();
        assert_eq!(count.get(), 12);
    }

    #[test]
    fn callback_replaces_and_calls() {
        let cb: Callback<i32, bool> = Callback::new(|_| false);
        assert!(!cb.call(3));
        cb.set(|v| v > 2);
        assert!(cb.call(3));
    }
}
