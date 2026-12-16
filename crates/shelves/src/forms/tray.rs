//! WinForms `NotifyIcon`: the tray icon with its tooltip, balloon tips and mouse events.
//!
//! Uses the legacy callback form (no NOTIFYICON_VERSION_4), as WinForms did: mouse messages arrive in the callback's
//! lParam. Icons are added again when Explorer restarts (TaskbarCreated), which WinForms also did by itself.

use super::event::Event;
use super::keys::MouseButtons;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFY_ICON_INFOTIP_FLAGS,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{HICON, WM_LBUTTONUP, WM_MBUTTONUP, WM_RBUTTONUP, WM_USER};

/// `NIN_BALLOONUSERCLICK`.
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

/// C# `ToolTipIcon`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolTipIcon {
    Info,
    Warning,
}

struct Inner {
    id: u32,
    icon: Cell<HICON>,
    text: RefCell<String>,
    visible: Cell<bool>,
    added: Cell<bool>,
    mouse_up: Event<MouseButtons>,
    balloon_tip_clicked: Event<()>,
}

/// C# `NotifyIcon`. Clones share one icon.
#[derive(Clone)]
pub struct NotifyIcon(Rc<Inner>);

thread_local! {
    static ICONS: RefCell<Vec<Weak<Inner>>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: Cell<u32> = const { Cell::new(1) };
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for (i, c) in s.encode_utf16().take(dst.len() - 1).enumerate() {
        dst[i] = c;
        n = i + 1;
    }
    dst[n] = 0;
}

impl NotifyIcon {
    pub fn new() -> NotifyIcon {
        let id = NEXT_ID.with(|n| {
            let v = n.get();
            n.set(v + 1);
            v
        });
        let inner = Rc::new(Inner {
            id,
            icon: Cell::new(HICON::default()),
            text: RefCell::new(String::new()),
            visible: Cell::new(false),
            added: Cell::new(false),
            mouse_up: Event::new(),
            balloon_tip_clicked: Event::new(),
        });
        ICONS.with(|v| v.borrow_mut().push(Rc::downgrade(&inner)));
        NotifyIcon(inner)
    }
    /// C# `MouseUp` (left, right or middle button released on the icon).
    pub fn mouse_up(&self) -> &Event<MouseButtons> {
        &self.0.mouse_up
    }
    /// C# `BalloonTipClicked`.
    pub fn balloon_tip_clicked(&self) -> &Event<()> {
        &self.0.balloon_tip_clicked
    }
    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: super::app::message_hwnd(),
            uID: self.0.id,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: super::app::WM_TRAY,
            hIcon: self.0.icon.get(),
            ..Default::default()
        };
        copy_wide(&mut d.szTip, &self.0.text.borrow());
        d
    }
    fn update(&self) {
        if !self.0.visible.get() {
            return;
        }
        let d = self.data();
        unsafe {
            if self.0.added.get() {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
            } else if Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
                self.0.added.set(true);
            }
        }
    }
    /// C# `Icon = ...` (the caller keeps the icon alive while it is shown).
    pub fn set_icon(&self, icon: HICON) {
        self.0.icon.set(icon);
        self.update();
    }
    /// C# `Text = ...` (the tooltip; Windows keeps 127 characters, C# threw above that).
    pub fn set_text(&self, s: &str) {
        *self.0.text.borrow_mut() = s.chars().take(127).collect();
        self.update();
    }
    pub fn set_visible(&self, v: bool) {
        if v == self.0.visible.get() {
            return;
        }
        self.0.visible.set(v);
        if v {
            self.update();
        } else if self.0.added.replace(false) {
            let d = self.data();
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            }
        }
    }
    /// C# `ShowBalloonTip(timeout, title, text, icon)`: a new balloon replaces any shown one; Windows 10+ ignores the
    /// timeout (kept for the record).
    pub fn show_balloon_tip(&self, _timeout_ms: u32, title: &str, text: &str, icon: ToolTipIcon) {
        if !self.0.added.get() {
            return;
        }
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        copy_wide(&mut d.szInfoTitle, title);
        copy_wide(&mut d.szInfo, text);
        d.dwInfoFlags = match icon {
            ToolTipIcon::Info => NIIF_INFO,
            ToolTipIcon::Warning => NIIF_WARNING,
        } | NOTIFY_ICON_INFOTIP_FLAGS(0);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }
    /// C# `Dispose()`: removes the icon.
    pub fn dispose(&self) {
        self.set_visible(false);
    }
}

impl Default for NotifyIcon {
    fn default() -> Self {
        NotifyIcon::new()
    }
}

fn find(id: u32) -> Option<NotifyIcon> {
    ICONS.with(|v| v.borrow().iter().filter_map(|w| w.upgrade()).find(|i| i.id == id).map(NotifyIcon))
}

/// The tray callback message (wParam = icon id, lParam = mouse message or notification).
pub(crate) fn dispatch(wp: WPARAM, lp: LPARAM) {
    let Some(icon) = find(wp.0 as u32) else { return };
    match lp.0 as u32 {
        WM_LBUTTONUP => icon.0.mouse_up.raise(&MouseButtons::LEFT),
        WM_RBUTTONUP => icon.0.mouse_up.raise(&MouseButtons::RIGHT),
        WM_MBUTTONUP => icon.0.mouse_up.raise(&MouseButtons::MIDDLE),
        NIN_BALLOONUSERCLICK => icon.0.balloon_tip_clicked.fire(),
        _ => {}
    }
}

/// Explorer restarted (TaskbarCreated): add every visible icon again.
pub(crate) fn readd_all() {
    let all: Vec<Rc<Inner>> = ICONS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|w| w.strong_count() > 0);
        v.iter().filter_map(|w| w.upgrade()).collect()
    });
    for i in all {
        if i.visible.get() {
            i.added.set(false);
            NotifyIcon(i).update();
        }
    }
}
