//! WinForms `TextBox` (`BorderStyle.None`): a native EDIT control, subclassed, with themed colours, centring, RTL,
//! selection, a placeholder and WinForms' key events (`KeyDown` with `SuppressKeyPress`, so Enter/Esc can be eaten).

use super::control::{Control, ControlBase, FontSpec};
use crate::gfx::Color;
use std::cell::Cell;
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{COLORREF, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, HBRUSH, HDC, HGDIOBJ, SetBkColor, SetTextColor};
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::WindowsAndMessaging::*;

/// C# `HorizontalAlignment` for a TextBox.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HorizontalAlignment {
    #[default]
    Left,
    Center,
}

/// `EN_CHANGE`.
const EN_CHANGE: u32 = 0x0300;

/// C# `TextBox { BorderStyle = None }`.
pub struct TextBox {
    me: Weak<TextBox>,
    base: ControlBase,
    brush: Cell<HBRUSH>,
    brush_color: Cell<Option<Color>>,
}

impl TextBox {
    /// A borderless single-line (or multi-line) text box with an alignment. Add it to a parent to make it.
    pub fn new(multiline: bool, align: HorizontalAlignment) -> Rc<TextBox> {
        let mut style = WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        if multiline {
            style |= WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32);
        }
        style |= WINDOW_STYLE(match align {
            HorizontalAlignment::Left => ES_LEFT as u32,
            HorizontalAlignment::Center => ES_CENTER as u32,
        });
        Rc::new_cyclic(|me: &Weak<TextBox>| {
            let base = ControlBase::new_native(me.clone(), "EDIT", style, WINDOW_EX_STYLE(0));
            base.set_tab_stop(true);
            TextBox { me: me.clone(), base, brush: Cell::new(HBRUSH::default()), brush_color: Cell::new(None) }
        })
    }
    pub fn as_control(&self) -> Rc<dyn Control> {
        self.me.upgrade().expect("TextBox alive")
    }
    /// C# `Select(start, length)`.
    pub fn select(&self, start: i32, length: i32) {
        let h = self.base.handle();
        if !h.is_invalid() {
            unsafe { SendMessageW(h, EM_SETSEL, Some(WPARAM(start as usize)), Some(LPARAM((start + length) as isize))) };
        }
    }
    /// C# `SelectAll()`.
    pub fn select_all(&self) {
        let h = self.base.handle();
        if !h.is_invalid() {
            unsafe { SendMessageW(h, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))) };
        }
    }
    /// C# `PreferredHeight` for `BorderStyle.None`: the font's line height.
    pub fn preferred_height(&self) -> i32 {
        self.base.font().height()
    }
    /// C# `Font = new Font(...)`.
    pub fn set_font(&self, f: FontSpec) {
        self.base.set_font(Some(f));
    }
}

impl Drop for TextBox {
    fn drop(&mut self) {
        let b = self.brush.get();
        if !b.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(b.0));
            }
        }
    }
}

impl Control for TextBox {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_command(&self, code: u32) {
        if code == EN_CHANGE {
            self.base.text_changed.fire();
        }
    }
    fn on_ctl_color(&self, hdc: HDC) -> Option<HBRUSH> {
        let back = self.base.back_color().unwrap_or(Color::WHITE);
        let fore = self.base.fore_color();
        unsafe {
            SetTextColor(hdc, COLORREF(fore.to_colorref()));
            SetBkColor(hdc, COLORREF(back.to_colorref()));
        }
        if self.brush_color.get() != Some(back) || self.brush.get().is_invalid() {
            let old = self.brush.replace(unsafe { CreateSolidBrush(COLORREF(back.to_colorref())) });
            if !old.is_invalid() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(old.0));
                }
            }
            self.brush_color.set(Some(back));
        }
        Some(self.brush.get())
    }
}
