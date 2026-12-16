//! `Native`: small safe wrappers over the Win32 calls the app makes in many places, plus the
//! theme and registry probes and the DWM/layered-window helpers. Everything else the C# declared with `DllImport`
//! comes straight from the `windows` crate (`windows::Win32::...`); call it there.
//!
//! The C# structs (`RECT`, `POINT`, `SIZE`, `BLENDFUNCTION`, `WINDOWPOS`, `MSLLHOOKSTRUCT`, ...) are the `windows`
//! crate's; the delegates (`WinEventProc`, `HookProc`, `EnumProc`) become `unsafe extern "system" fn` items that reach
//! app state through a thread-local and wrap their body in `forms::app::guard`.

use crate::gfx::{self, Bitmap, Point};
use crate::sys::registry::{Hive, RegKey};
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, LockWindowUpdate, REDRAW_WINDOW_FLAGS, RedrawWindow, SetWindowRgn};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCSTR, PCWSTR};

pub struct Native;

thread_local! {
    static FORCE_DARK: Cell<Option<bool>> = const { Cell::new(None) };
}

impl Native {
    /// C# `ClassOf(hwnd)`: the window's class name, or "" (256-char buffer).
    pub fn class_of(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// C# `ForceDark` (for --shots: light or dark whatever Windows uses).
    pub fn force_dark() -> Option<bool> {
        FORCE_DARK.with(|f| f.get())
    }
    pub fn set_force_dark(v: Option<bool>) {
        FORCE_DARK.with(|f| f.set(v));
    }

    /// C# `SystemDark()`: true when Windows uses a dark app theme. Missing key, missing value, a non-DWORD or 0 all
    /// mean dark (`SystemUsesLightTheme` as the C# read it).
    pub fn system_dark() -> bool {
        if let Some(forced) = Native::force_dark() {
            return forced;
        }
        let v = RegKey::open(Hive::CurrentUser, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", false)
            .and_then(|k| k.get_dword("SystemUsesLightTheme"));
        !matches!(v, Some(v) if v != 0)
    }

    /// C# `LabelShadows()`: Windows' "Use drop shadows for icon labels on the desktop" (DWORD != 0; missing = false).
    pub fn label_shadows() -> bool {
        let v = RegKey::open(Hive::CurrentUser, r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", false)
            .and_then(|k| k.get_dword("ListviewShadow"));
        matches!(v, Some(v) if v != 0)
    }

    fn dwm_set(hwnd: HWND, attr: i32, value: i32) {
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(attr), &value as *const i32 as *const _, 4);
        }
    }

    /// C# `DwmSetWindowAttribute(hwnd, attr, ref int, 4)` with the HRESULT ignored (attributes Windows 10 lacks fail
    /// silently, as wanted).
    pub fn dwm_set_int(hwnd: HWND, attr: i32, value: i32) {
        Native::dwm_set(hwnd, attr, value);
    }

    /// C# `RoundCorners(hwnd, dark, round)`: DWMWA_WINDOW_CORNER_PREFERENCE (33) round/do-not-round, and
    /// DWMWA_USE_IMMERSIVE_DARK_MODE (20).
    pub fn round_corners(hwnd: HWND, dark: bool, round: bool) {
        Native::dwm_set(hwnd, 33, if round { 2 } else { 1 });
        Native::dwm_set(hwnd, 20, dark as i32);
    }

    /// C# `RoundCornersNoShadow(hwnd, dark)`: rounded through a window region (radius 8 px x DPI scale) so Windows 11
    /// adds no popup shadow; no non-client rendering, no accent border.
    pub fn round_corners_no_shadow(hwnd: HWND, dark: bool) {
        Native::round_corners(hwnd, dark, false);
        let mut r = RECT::default();
        unsafe {
            if GetWindowRect(hwnd, &mut r).is_ok() {
                let s = GetDpiForWindow(hwnd) as f32 / 96.0;
                let d = (8.0 * s) as i32;
                let rgn = CreateRoundRectRgn(0, 0, r.right - r.left + 1, r.bottom - r.top + 1, d, d);
                // The region belongs to the window now: never delete it.
                SetWindowRgn(hwnd, Some(rgn), true);
            }
        }
        Native::dwm_set(hwnd, 2, 1);
        Native::dwm_set(hwnd, 34, 0xFFFF_FFFEu32 as i32);
    }

    /// C# `PushLayered(hwnd, bmp, x, y, alpha)`: a 32bpp bitmap onto a layered window at a screen position.
    pub fn push_layered(hwnd: HWND, bmp: &Bitmap, x: i32, y: i32, alpha: u8) {
        gfx::push_layered(hwnd, bmp, x, y, alpha);
    }

    fn uxtheme_ordinal(n: usize) -> Option<unsafe extern "system" fn() -> isize> {
        unsafe {
            let h = LoadLibraryW(&HSTRING::from("uxtheme.dll")).ok()?;
            GetProcAddress(h, PCSTR(n as *const u8))
        }
    }

    /// C# `FollowDarkMode()`: Windows' own menus in this process (the shell's context menus) follow dark mode, through
    /// uxtheme's unnamed exports #135 `SetPreferredAppMode(AllowDark)` and #136 `FlushMenuThemes`. Without them,
    /// nothing changes.
    pub fn follow_dark_mode() {
        if let Some(f) = Native::uxtheme_ordinal(135) {
            let set: unsafe extern "system" fn(i32) -> i32 = unsafe { std::mem::transmute(f) };
            unsafe { set(1) };
        }
        Native::refresh_dark_mode();
    }

    /// C# `RefreshDarkMode()`: the system switched between light and dark; menus made after this follow.
    pub fn refresh_dark_mode() {
        if let Some(f) = Native::uxtheme_ordinal(136) {
            let flush: unsafe extern "system" fn() = unsafe { std::mem::transmute(f) };
            unsafe { flush() };
        }
    }

    // ---- Thin wrappers for calls made all over the app -------------------------------------------------------

    /// `FindWindowW(class, None)` (zero when missing).
    pub fn find_window(class: &str) -> HWND {
        unsafe { FindWindowW(&HSTRING::from(class), PCWSTR::null()) }.unwrap_or_default()
    }
    /// `FindWindowExW(parent, after, class, None)`.
    pub fn find_window_ex(parent: HWND, after: HWND, class: &str) -> HWND {
        unsafe {
            FindWindowExW(
                if parent.is_invalid() { None } else { Some(parent) },
                if after.is_invalid() { None } else { Some(after) },
                &HSTRING::from(class),
                PCWSTR::null(),
            )
        }
        .unwrap_or_default()
    }
    /// `WindowFromPoint`.
    pub fn window_from_point(p: Point) -> HWND {
        unsafe { WindowFromPoint(p.to_win()) }
    }
    /// `GetForegroundWindow`.
    pub fn foreground_window() -> HWND {
        unsafe { GetForegroundWindow() }
    }
    /// `SetForegroundWindow`.
    pub fn set_foreground_window(h: HWND) -> bool {
        unsafe { SetForegroundWindow(h).as_bool() }
    }
    /// `AllowSetForegroundWindow(ASFW_ANY)`.
    pub fn allow_set_foreground_window_any() {
        unsafe {
            let _ = AllowSetForegroundWindow(u32::MAX);
        }
    }
    /// `IsWindow`.
    pub fn is_window(h: HWND) -> bool {
        !h.is_invalid() && unsafe { IsWindow(Some(h)).as_bool() }
    }
    /// `IsWindowVisible`.
    pub fn is_window_visible(h: HWND) -> bool {
        !h.is_invalid() && unsafe { IsWindowVisible(h).as_bool() }
    }
    /// `ShowWindow(h, cmd)` with the C#'s raw values (5 = SW_SHOW, 0 = SW_HIDE, 8 = SW_SHOWNA).
    pub fn show_window(h: HWND, cmd: i32) -> bool {
        unsafe { ShowWindow(h, SHOW_WINDOW_CMD(cmd)).as_bool() }
    }
    /// `GetWindow(h, cmd)` (3 = GW_HWNDPREV), zero when none.
    pub fn get_window(h: HWND, cmd: u32) -> HWND {
        unsafe { GetWindow(h, GET_WINDOW_CMD(cmd)) }.unwrap_or_default()
    }
    /// `GetParent`, zero when none.
    pub fn get_parent(h: HWND) -> HWND {
        unsafe { GetParent(h) }.unwrap_or_default()
    }
    /// `GetAncestor(h, 2 /* GA_ROOT */)`.
    pub fn root_of(h: HWND) -> HWND {
        unsafe { GetAncestor(h, GA_ROOT) }
    }
    /// `SetWindowPos(h, after, x, y, cx, cy, flags)` (after = zero means HWND_TOP, as C# passed `IntPtr.Zero`).
    pub fn set_window_pos(h: HWND, after: HWND, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> bool {
        unsafe { SetWindowPos(h, Some(after), x, y, cx, cy, SET_WINDOW_POS_FLAGS(flags)) }.is_ok()
    }
    /// `GetWindowThreadProcessId`: (thread, process).
    pub fn window_thread_process_id(h: HWND) -> (u32, u32) {
        let mut pid = 0u32;
        let tid = unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        (tid, pid)
    }
    /// `RegisterWindowMessageW`.
    pub fn register_window_message(name: &str) -> u32 {
        unsafe { RegisterWindowMessageW(&HSTRING::from(name)) }
    }
    /// `PostMessageW` (C# `PostMessage((IntPtr)0xFFFF, ...)` is `windows::Win32::UI::WindowsAndMessaging::HWND_BROADCAST`).
    pub fn post_message(h: HWND, msg: u32, w: usize, l: isize) -> bool {
        unsafe { PostMessageW(Some(h), msg, WPARAM(w), LPARAM(l)) }.is_ok()
    }
    /// `LockWindowUpdate(h)` (zero unlocks whatever is locked).
    pub fn lock_window_update(h: HWND) -> bool {
        unsafe { LockWindowUpdate(if h.is_invalid() { None } else { Some(h) }).as_bool() }
    }
    /// `RedrawWindow(h, NULL, NULL, flags)` with the C#'s raw flag values (0x85, 0x185).
    pub fn redraw_window(h: HWND, flags: u32) -> bool {
        unsafe { RedrawWindow(Some(h), None, None, REDRAW_WINDOW_FLAGS(flags)).as_bool() }
    }
}

// C# `Native.HWND_BOTTOM` is `windows::Win32::UI::WindowsAndMessaging::HWND_BOTTOM`.
pub const SWP_NOSIZE: u32 = 0x1;
pub const SWP_NOMOVE: u32 = 0x2;
pub const SWP_NOZORDER: u32 = 0x4;
pub const SWP_NOACTIVATE: u32 = 0x10;
