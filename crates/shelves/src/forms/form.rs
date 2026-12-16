//! A plain WinForms `Form` (no subclass of its own): a top-level window that paints its `BackColor` and hosts child
//! controls, e.g. the rename boxes (`new Form { FormBorderStyle = None, ... }` + a TextBox).

use super::control::{Control, ControlBase, CreateParams};
use std::rc::{Rc, Weak};

/// C# `new Form { ... }` used as is.
pub struct Form {
    base: ControlBase,
}

impl Form {
    /// A top-level window with these create params (e.g. `CreateParams::popup().with_ex_style(WS_EX_TOOLWINDOW)`),
    /// made on `show`.
    pub fn new(params: CreateParams) -> Rc<Form> {
        Rc::new_cyclic(|me: &Weak<Form>| Form { base: ControlBase::new_form(me.clone(), params) })
    }
}

impl Control for Form {
    fn base(&self) -> &ControlBase {
        &self.base
    }
}
