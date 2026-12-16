//! WinForms `Keys`, `MouseButtons`, the mouse and key event arguments, cursors and the global input state
//! (`Control.ModifierKeys`, `Control.MouseButtons`, `Cursor.Position`, `SystemInformation`).

use crate::gfx::{Point, Size};
use std::cell::Cell;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, HCURSOR, IDC_ARROW, IDC_HAND, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, LoadCursorW,
    SM_CXDRAG, SM_CYDRAG, SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetCursor, SystemParametersInfoW,
};

/// C# `Keys`: a virtual-key code in the low 16 bits plus modifier bits (`SHIFT`, `CONTROL`, `ALT`), same values as .NET.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Keys(pub u32);

#[allow(non_upper_case_globals)]
impl Keys {
    pub const None: Keys = Keys(0);
    pub const Shift: Keys = Keys(0x10000);
    pub const Control: Keys = Keys(0x20000);
    pub const Alt: Keys = Keys(0x40000);
    pub const Enter: Keys = Keys(0x0D);
    pub const Escape: Keys = Keys(0x1B);
    pub const Space: Keys = Keys(0x20);
    pub const Left: Keys = Keys(0x25);
    pub const Up: Keys = Keys(0x26);
    pub const Right: Keys = Keys(0x27);
    pub const Down: Keys = Keys(0x28);
    pub const Delete: Keys = Keys(0x2E);
    pub const A: Keys = Keys(0x41);
    pub const C: Keys = Keys(0x43);
    pub const V: Keys = Keys(0x56);
    pub const X: Keys = Keys(0x58);
    pub const Apps: Keys = Keys(0x5D);
    pub const F2: Keys = Keys(0x71);
    pub const F4: Keys = Keys(0x73);
    pub const F5: Keys = Keys(0x74);

    /// A letter key (`'A'..='Z'`).
    #[cfg(test)]
    pub const fn letter(c: char) -> Keys {
        Keys(c.to_ascii_uppercase() as u32)
    }
    #[cfg(test)]
    pub const fn modifiers(self) -> Keys {
        Keys(self.0 & 0xFFFF_0000)
    }
    pub const fn key_code(self) -> Keys {
        Keys(self.0 & 0xFFFF)
    }
    pub const fn has(self, k: Keys) -> bool {
        self.0 & k.0 == k.0 && k.0 != 0
    }
}

impl std::ops::BitOr for Keys {
    type Output = Keys;
    fn bitor(self, o: Keys) -> Keys {
        Keys(self.0 | o.0)
    }
}

impl std::ops::BitAnd for Keys {
    type Output = Keys;
    fn bitand(self, o: Keys) -> Keys {
        Keys(self.0 & o.0)
    }
}

impl std::ops::Not for Keys {
    type Output = Keys;
    fn not(self) -> Keys {
        Keys(!self.0)
    }
}

/// C# `MouseButtons` (same values as .NET).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct MouseButtons(pub u32);

impl MouseButtons {
    pub const NONE: MouseButtons = MouseButtons(0);
    pub const LEFT: MouseButtons = MouseButtons(0x100000);
    pub const RIGHT: MouseButtons = MouseButtons(0x200000);
    pub const MIDDLE: MouseButtons = MouseButtons(0x400000);
    pub const XBUTTON1: MouseButtons = MouseButtons(0x800000);
    pub const XBUTTON2: MouseButtons = MouseButtons(0x1000000);
    #[cfg(test)]
    pub const fn has(self, b: MouseButtons) -> bool {
        self.0 & b.0 == b.0 && b.0 != 0
    }
}

impl std::ops::BitOr for MouseButtons {
    type Output = MouseButtons;
    fn bitor(self, o: MouseButtons) -> MouseButtons {
        MouseButtons(self.0 | o.0)
    }
}

/// C# `MouseEventArgs` (+ `HandledMouseEventArgs.Handled` for the wheel). Coordinates are client pixels.
#[derive(Debug, Default)]
pub struct MouseEventArgs {
    pub button: MouseButtons,
    pub x: i32,
    pub y: i32,
    /// Wheel delta (multiples of 120), 0 for other events.
    pub delta: i32,
    /// Set to stop a wheel message from going on to the parent window (C# `HandledMouseEventArgs.Handled`).
    pub handled: Cell<bool>,
}

impl MouseEventArgs {
    pub fn new(button: MouseButtons, x: i32, y: i32, delta: i32) -> MouseEventArgs {
        MouseEventArgs { button, x, y, delta, handled: Cell::new(false) }
    }
    /// C# `e.Location`.
    pub fn location(&self) -> Point {
        Point::new(self.x, self.y)
    }
}

/// C# `KeyEventArgs`. Handlers set `handled` / `suppress_key_press` through the cells.
#[derive(Debug, Default)]
pub struct KeyEventArgs {
    /// C# `KeyData`: key code plus modifiers.
    pub key_data: Keys,
    pub handled: Cell<bool>,
    pub suppress_key_press: Cell<bool>,
}

impl KeyEventArgs {
    pub fn new(key_data: Keys) -> KeyEventArgs {
        KeyEventArgs { key_data, handled: Cell::new(false), suppress_key_press: Cell::new(false) }
    }
    /// C# `KeyCode`.
    pub fn key_code(&self) -> Keys {
        self.key_data.key_code()
    }
    pub fn shift(&self) -> bool {
        self.key_data.has(Keys::Shift)
    }
    pub fn control(&self) -> bool {
        self.key_data.has(Keys::Control)
    }
    pub fn alt(&self) -> bool {
        self.key_data.has(Keys::Alt)
    }
    /// C# `e.Handled = true`.
    pub fn set_handled(&self) {
        self.handled.set(true);
    }
    /// C# `e.SuppressKeyPress = true` (also sets `Handled`, as .NET does).
    pub fn suppress(&self) {
        self.suppress_key_press.set(true);
        self.handled.set(true);
    }
}

/// C# `KeyPressEventArgs`.
#[derive(Debug, Default)]
pub struct KeyPressEventArgs {
    pub key_char: char,
    pub handled: Cell<bool>,
}

impl KeyPressEventArgs {
    pub fn new(c: char) -> KeyPressEventArgs {
        KeyPressEventArgs { key_char: c, handled: Cell::new(false) }
    }
}

/// C# `Control.ModifierKeys`.
pub fn modifier_keys() -> Keys {
    let down = |vk: u16| unsafe { GetKeyState(vk as i32) } < 0;
    let mut k = Keys::None;
    if down(VK_SHIFT.0) {
        k = k | Keys::Shift;
    }
    if down(VK_CONTROL.0) {
        k = k | Keys::Control;
    }
    if down(VK_MENU.0) {
        k = k | Keys::Alt;
    }
    k
}

/// C# `Cursor.Position` (physical pixels; the process is per-monitor DPI aware).
pub fn cursor_position() -> Point {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    Point::from_win(p)
}

/// C# `Cursors.*` (the ones the app uses).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Cursor {
    #[default]
    Default,
    Hand,
    SizeWE,
    SizeNS,
    SizeNWSE,
    SizeNESW,
}

impl Cursor {
    /// The shared system cursor handle.
    pub fn handle(self) -> HCURSOR {
        let id = match self {
            Cursor::Default => IDC_ARROW,
            Cursor::Hand => IDC_HAND,
            Cursor::SizeWE => IDC_SIZEWE,
            Cursor::SizeNS => IDC_SIZENS,
            Cursor::SizeNWSE => IDC_SIZENWSE,
            Cursor::SizeNESW => IDC_SIZENESW,
        };
        unsafe { LoadCursorW(None, id).unwrap_or_default() }
    }
    /// Shows this cursor now (C# `Cursor.Current = ...`).
    pub fn set_current(self) {
        unsafe {
            SetCursor(Some(self.handle()));
        }
    }
}

/// C# `SystemInformation` members the app reads.
pub struct SystemInformation;

impl SystemInformation {
    /// `SystemInformation.DragSize` (SM_CXDRAG x SM_CYDRAG).
    pub fn drag_size() -> Size {
        unsafe { Size::new(GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) }
    }
    /// `SystemInformation.MouseWheelScrollLines` (3 if Windows will not say).
    pub fn mouse_wheel_scroll_lines() -> i32 {
        let mut lines = 3u32;
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                Some(&mut lines as *mut u32 as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        lines as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_split_code_and_modifiers() {
        let k = Keys::A | Keys::Control | Keys::Shift;
        assert_eq!(k.key_code(), Keys::A);
        assert_eq!(k.modifiers(), Keys::Control | Keys::Shift);
        assert!(k.has(Keys::Control));
        assert!(!k.has(Keys::Alt));
        assert_eq!(Keys::letter('c'), Keys::C);
        let e = KeyEventArgs::new(k);
        assert!(e.control() && e.shift() && !e.alt());
        e.suppress();
        assert!(e.handled.get() && e.suppress_key_press.get());
    }

    #[test]
    fn mouse_buttons_values_match_winforms() {
        assert_eq!(MouseButtons::LEFT.0, 1048576);
        assert_eq!(MouseButtons::RIGHT.0, 2097152);
        assert!((MouseButtons::LEFT | MouseButtons::RIGHT).has(MouseButtons::RIGHT));
    }
}
