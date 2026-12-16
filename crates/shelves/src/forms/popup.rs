//! WinForms `ToolStripDropDown` hosting a control (`ToolStripControlHost`), as `ThemedCombo` used for its list: a
//! top-most popup with a drop shadow, owned by a form, that closes when it loses activation (a click anywhere else,
//! Alt+Tab) or on `close()`. The owner form keeps its active caption meanwhile, as WinForms' dropdowns did.
//! Esc is the content's to handle (call `close`), as the C# list relied on the dropdown for it.

use super::control::{Control, ControlBase, CreateParams, Message, WindowClass};
use super::event::Event;
use super::screen::Screen;
use crate::gfx::Rect;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// A popup that hosts one control.
pub struct PopupHost {
    me: Weak<PopupHost>,
    base: ControlBase,
    content: RefCell<Option<Rc<dyn Control>>>,
    owner_form: Cell<HWND>,
    closing: Cell<bool>,
    /// C# `ToolStripDropDown.Closed`.
    pub closed: Event<()>,
}

impl PopupHost {
    pub fn new() -> Rc<PopupHost> {
        Rc::new_cyclic(|me: &Weak<PopupHost>| {
            let params = CreateParams::popup().with_class(WindowClass::DropShadow).with_ex_style(WS_EX_TOOLWINDOW | WS_EX_TOPMOST);
            PopupHost {
                me: me.clone(),
                base: ControlBase::new_form(me.clone(), params),
                content: RefCell::new(None),
                owner_form: Cell::new(HWND::default()),
                closing: Cell::new(false),
                closed: Event::new(),
            }
        })
    }
    /// C# `dropDown.Show(control, offset)`: shows `content` filling a popup at `screen_rect` (moved up above the
    /// owner control when it would leave the monitor's work area, and kept inside it), owned by `owner`'s form.
    pub fn show(&self, owner: HWND, content: &Rc<dyn Control>, screen_rect: Rect, flip_above: Option<i32>) {
        let form = unsafe { GetAncestor(owner, GA_ROOT) };
        self.owner_form.set(form);
        self.base.set_owner(form);
        let work = Screen::from_rectangle(screen_rect).working_area;
        let mut r = screen_rect;
        if r.bottom() > work.bottom()
            && let Some(top) = flip_above
        {
            r.y = top - r.height;
        }
        r.y = r.y.clamp(work.y, (work.bottom() - r.height).max(work.y));
        r.x = r.x.clamp(work.x, (work.right() - r.width).max(work.x));
        self.base.set_bounds(r);
        content.base().set_bounds(Rect::new(0, 0, r.width, r.height));
        *self.content.borrow_mut() = Some(content.clone());
        self.base.add_child(content);
        self.base.show();
        content.base().focus();
    }
    /// C# `Close()`: hides and destroys the popup, then raises `closed`.
    pub fn close(&self) {
        if self.closing.replace(true) {
            return;
        }
        let form = self.owner_form.get();
        self.base.dispose();
        if !form.is_invalid() {
            unsafe {
                let _ = SetForegroundWindow(form);
            }
        }
        self.closed.fire();
    }
}

impl Control for PopupHost {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn wnd_proc(&self, m: &mut Message) -> bool {
        if m.msg == WM_ACTIVATE {
            let active = (m.wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            let form = self.owner_form.get();
            if active {
                if !form.is_invalid() {
                    unsafe { SendMessageW(form, WM_NCACTIVATE, Some(WPARAM(1)), Some(LPARAM(-1))) };
                }
            } else {
                let me = self.me.clone();
                super::app::invoke(move || {
                    if let Some(p) = me.upgrade() {
                        p.close();
                    }
                });
            }
        }
        false
    }
}
