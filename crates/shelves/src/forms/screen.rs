//! WinForms `Screen` and DPI helpers. Everything is in physical pixels (the process is per-monitor DPI aware v2).
//! Unlike WinForms, which cached `AllScreens` until a display change, monitors are enumerated fresh on every call.

use crate::gfx::{Point, Rect};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW,
    MonitorFromPoint, MonitorFromRect,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::core::BOOL;

/// C# `System.Windows.Forms.Screen`.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub handle: HMONITOR,
    /// C# `DeviceName`, e.g. `\\.\DISPLAY1` (saved in the layout).
    pub device_name: String,
    /// C# `Bounds` (rcMonitor).
    pub bounds: Rect,
    /// C# `WorkingArea` (rcWork: without the taskbar).
    pub working_area: Rect,
    /// C# `Primary`.
    pub primary: bool,
}

impl Screen {
    fn from_monitor(h: HMONITOR) -> Option<Screen> {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        let ok = unsafe { GetMonitorInfoW(h, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO) };
        if !ok.as_bool() {
            return None;
        }
        let len = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
        Some(Screen {
            handle: h,
            device_name: String::from_utf16_lossy(&mi.szDevice[..len]),
            bounds: Rect::from_win(mi.monitorInfo.rcMonitor),
            working_area: Rect::from_win(mi.monitorInfo.rcWork),
            primary: mi.monitorInfo.dwFlags & 1 != 0,
        })
    }
    /// C# `Screen.AllScreens` (in Windows' enumeration order).
    pub fn all_screens() -> Vec<Screen> {
        unsafe extern "system" fn cb(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
            let v = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
            v.push(h);
            BOOL(1)
        }
        let mut handles: Vec<HMONITOR> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut handles as *mut _ as isize));
        }
        let all: Vec<Screen> = handles.into_iter().filter_map(Screen::from_monitor).collect();
        if all.is_empty() { vec![Screen::primary_screen()] } else { all }
    }
    /// C# `Screen.PrimaryScreen`.
    pub fn primary_screen() -> Screen {
        let h = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        Screen::from_monitor(h).unwrap_or(Screen {
            handle: h,
            device_name: String::new(),
            bounds: Rect::new(0, 0, 1920, 1080),
            working_area: Rect::new(0, 0, 1920, 1040),
            primary: true,
        })
    }
    /// C# `Screen.FromPoint` (nearest monitor).
    pub fn from_point(p: Point) -> Screen {
        let h = unsafe { MonitorFromPoint(p.to_win(), MONITOR_DEFAULTTONEAREST) };
        Screen::from_monitor(h).unwrap_or_else(Screen::primary_screen)
    }
    /// C# `Screen.FromRectangle` (the monitor with the largest overlap, else the nearest).
    pub fn from_rectangle(r: Rect) -> Screen {
        let rc = r.to_win();
        let h = unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) };
        Screen::from_monitor(h).unwrap_or_else(Screen::primary_screen)
    }
    /// C# `ShelvesApp.GetScale(screen)`: the effective DPI of the monitor at `Bounds.X + 1, Bounds.Y + 1`, over 96.
    pub fn scale(&self) -> f32 {
        let h = unsafe { MonitorFromPoint(POINT { x: self.bounds.x + 1, y: self.bounds.y + 1 }, MONITOR_DEFAULTTONEAREST) };
        let (mut x, mut y) = (0u32, 0u32);
        match unsafe { GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
            Ok(()) => x as f32 / 96.0,
            Err(_) => 1.0,
        }
    }
}

/// A monitor's effective DPI (96 on failure).
pub fn dpi_for_monitor(h: HMONITOR) -> u32 {
    let (mut x, mut y) = (0u32, 0u32);
    match unsafe { GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
        Ok(()) if x > 0 => x,
        _ => 96,
    }
}

/// `GetDpiForWindow` (96 for an invalid window).
pub fn dpi_for_window(hwnd: HWND) -> u32 {
    let d = unsafe { GetDpiForWindow(hwnd) };
    if d == 0 { 96 } else { d }
}

/// The system DPI (what WinForms called `DeviceDpi` before a window existed, and what C# point fonts used).
pub fn system_dpi() -> u32 {
    let d = unsafe { GetDpiForSystem() };
    if d == 0 { 96 } else { d }
}

/// The DPI of the monitor under a screen point.
pub fn dpi_at(p: Point) -> u32 {
    dpi_for_monitor(unsafe { MonitorFromPoint(p.to_win(), MONITOR_DEFAULTTONEAREST) })
}
