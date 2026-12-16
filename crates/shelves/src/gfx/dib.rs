//! 32bpp premultiplied DIB sections and pushing pictures onto layered windows (`UpdateLayeredWindow`).

use super::bitmap::{Bitmap, PixelFormat};
use super::{Color, Point, Rect};
use windows::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindow, UpdateLayeredWindowIndirect};

/// A top-down 32bpp DIB section (premultiplied BGRA, i.e. `u32` 0xAARRGGBB) selected into its own memory DC.
/// GDI draws on [`DibSection::hdc`]; GDI+ draws through [`DibSection::bitmap`] (a PArgb bitmap over the same pixels).
pub struct DibSection {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl DibSection {
    /// A transparent `w` x `h` picture (sizes below 1 become 1, as LayerSurface did).
    pub fn new(w: i32, h: i32) -> Option<DibSection> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            Some(DibSection { dc, bmp, old, bits: bits as *mut u32, width: w, height: h })
        }
    }
    pub fn width(&self) -> i32 {
        self.width
    }
    pub fn height(&self) -> i32 {
        self.height
    }
    /// The pixels, row by row from the top (premultiplied 0xAARRGGBB).
    #[allow(clippy::mut_from_ref)]
    pub fn pixels(&self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }
    /// A GDI+ bitmap over these same pixels (C# `new Bitmap(w, h, w * 4, Format32bppPArgb, bits)`). It must be dropped
    /// before this section.
    pub fn bitmap(&self) -> Bitmap {
        unsafe { Bitmap::from_scan0(self.width, self.height, self.width * 4, PixelFormat::Format32bppPArgb, self.bits as *mut u8) }
    }
    /// Shows the picture on a layered window at screen position `at` (C# `LayerSurface.Push`): only `dirty` (client
    /// rectangle) is updated when given; when Windows refuses a partial update (the window was never shown whole) the
    /// whole picture is pushed instead. Returns false if both failed.
    pub fn push(&self, hwnd: HWND, at: Point, dirty: Option<Rect>, alpha: u8) -> bool {
        let dst = POINT { x: at.x, y: at.y };
        let src = POINT { x: 0, y: 0 };
        let size = SIZE { cx: self.width, cy: self.height };
        let blend =
            BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
        let r: RECT = dirty.map(|d| d.to_win()).unwrap_or_default();
        let mut info = UPDATELAYEREDWINDOWINFO {
            cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: HDC::default(),
            pptDst: &dst,
            psize: &size,
            hdcSrc: self.dc,
            pptSrc: &src,
            crKey: Default::default(),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: if dirty.is_some() { &r } else { std::ptr::null() },
        };
        unsafe {
            if UpdateLayeredWindowIndirect(hwnd, &info).as_bool() {
                return true;
            }
            if dirty.is_none() {
                return false;
            }
            info.prcDirty = std::ptr::null();
            UpdateLayeredWindowIndirect(hwnd, &info).as_bool()
        }
    }
    /// Gives up the DC and hands the bitmap to the caller (who frees it with `DeleteObject`), e.g. for a menu item image.
    pub fn into_hbitmap(self) -> HBITMAP {
        let me = std::mem::ManuallyDrop::new(self);
        unsafe {
            SelectObject(me.dc, me.old);
            let _ = DeleteDC(me.dc);
        }
        me.bmp
    }
}

impl Drop for DibSection {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

/// C# `Native.PushLayered(hwnd, bmp, x, y, alpha)`: puts a 32bpp bitmap on a layered window at a screen position; the
/// window takes the bitmap's size.
pub fn push_layered(hwnd: HWND, bmp: &Bitmap, x: i32, y: i32, alpha: u8) -> bool {
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let hbmp = bmp.get_hbitmap(Color::from_argb(0, 0, 0, 0));
        let old = SelectObject(mem, HGDIOBJ(hbmp.0));
        let size = SIZE { cx: bmp.width(), cy: bmp.height() };
        let src = POINT { x: 0, y: 0 };
        let dst = POINT { x, y };
        let blend =
            BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
        let ok = UpdateLayeredWindow(
            hwnd,
            Some(screen),
            Some(&dst),
            Some(&size),
            Some(mem),
            Some(&src),
            Default::default(),
            Some(&blend),
            ULW_ALPHA,
        )
        .is_ok();
        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        ok
    }
}
