//! `System.Drawing.Icon` essentials: owning an `HICON`, the app's own icon, drawing and converting.

use super::bitmap::Bitmap;
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXSMICON, SM_CYSMICON,
};
use windows::core::PCWSTR;

/// The icon resource id the build embeds `res/app.ico` under (also the exe's icon in Explorer).
pub const APP_ICON_ID: u16 = 1;

/// An `HICON`, destroyed on drop when owned.
pub struct Icon {
    h: HICON,
    owned: bool,
}

impl Icon {
    /// The app icon at a size (the frame closest to it), from the exe's resources.
    pub fn app(cx: i32, cy: i32) -> Option<Icon> {
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            let h = LoadImageW(Some(HINSTANCE(module.0)), PCWSTR(APP_ICON_ID as usize as *const u16), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR)
                .ok()?;
            Some(Icon { h: HICON(h.0), owned: true })
        }
    }
    /// C# `ShelvesApp.AppIcon()`: the app icon at the small icon size (SM_CXSMICON x SM_CYSMICON).
    pub fn app_small() -> Option<Icon> {
        let (cx, cy) = unsafe { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)) };
        Icon::app(cx, cy)
    }
    pub fn handle(&self) -> HICON {
        self.h
    }
    /// C# `Icon.ToBitmap()`.
    pub fn to_bitmap(&self) -> Option<Bitmap> {
        Bitmap::from_hicon(self.h)
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if self.owned && !self.h.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.h);
            }
        }
    }
}
