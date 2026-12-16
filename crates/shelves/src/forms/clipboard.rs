//! WinForms `Clipboard.SetText` and the clipboard change listener.

use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, OpenClipboard, RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

/// `CF_UNICODETEXT`.
const CF_UNICODETEXT: u32 = 13;

/// C# `Clipboard.SetText(text)`: retries while another program holds the clipboard (WinForms tried 10 times, 100 ms
/// apart). False if it could not.
pub fn set_text(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        unsafe {
            if OpenClipboard(Some(super::app::message_hwnd())).is_err() {
                continue;
            }
            let _ = EmptyClipboard();
            let ok = (|| {
                let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).ok()?;
                let p = GlobalLock(mem) as *mut u16;
                if p.is_null() {
                    let _ = GlobalFree(Some(mem));
                    return None;
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(mem);
                if SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).is_err() {
                    let _ = GlobalFree(Some(mem));
                    return None;
                }
                Some(())
            })()
            .is_some();
            let _ = CloseClipboard();
            return ok;
        }
    }
    false
}

/// `AddClipboardFormatListener`: the window gets WM_CLIPBOARDUPDATE on every change (removed with the window).
pub fn add_listener(hwnd: HWND) -> bool {
    unsafe { AddClipboardFormatListener(hwnd).is_ok() }
}

pub fn remove_listener(hwnd: HWND) {
    unsafe {
        let _ = RemoveClipboardFormatListener(hwnd);
    }
}
