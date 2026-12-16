//! `System.Drawing.Bitmap` over a GDI+ `GpBitmap`.

use super::{Color, Rect, ok};
use std::path::Path;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ, HPALETTE,
    ReleaseDC,
};
use windows::Win32::Graphics::GdiPlus::*;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO};
use windows::core::{GUID, PCWSTR};

/// C# `PixelFormat` (the ones the app uses). GDI+ constants are C macros, so their values are spelled out here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PixelFormat {
    /// `Format32bppArgb` (straight alpha; the default of `new Bitmap(w, h)`).
    Format32bppArgb,
    /// `Format32bppPArgb` (premultiplied; what layered windows and DIB sections hold).
    Format32bppPArgb,
}

impl PixelFormat {
    pub const fn gp(self) -> i32 {
        match self {
            PixelFormat::Format32bppArgb => 0x0026_200A,
            PixelFormat::Format32bppPArgb => 0x000E_200B,
        }
    }
}

/// C# `ImageLockMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImageLockMode {
    ReadOnly = 1,
    WriteOnly = 2,
    ReadWrite = 3,
}

/// C# `Bitmap`. Freed on drop.
pub struct Bitmap {
    bmp: *mut GpBitmap,
}

impl Bitmap {
    /// C# `new Bitmap(w, h)` (32bpp ARGB, transparent). Panics on a size GDI+ refuses (C# threw ArgumentException).
    pub fn new(w: i32, h: i32) -> Bitmap {
        Bitmap::with_format(w, h, PixelFormat::Format32bppArgb)
    }
    /// C# `new Bitmap(w, h, format)`. Panics on a size GDI+ refuses.
    pub fn with_format(w: i32, h: i32, f: PixelFormat) -> Bitmap {
        Bitmap::try_new(w, h, f).unwrap_or_else(|| panic!("Bitmap {w}x{h} could not be created"))
    }
    /// `None` instead of a panic when GDI+ refuses the size (zero, negative, out of memory).
    pub fn try_new(w: i32, h: i32, f: PixelFormat) -> Option<Bitmap> {
        super::startup();
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut b = std::ptr::null_mut();
        let s = unsafe { GdipCreateBitmapFromScan0(w, h, 0, f.gp(), None, &mut b) };
        (ok(s) && !b.is_null()).then_some(Bitmap { bmp: b })
    }
    /// C# `new Bitmap(w, h, stride, format, scan0)`: a bitmap over pixels someone else owns (LayerSurface's DIB).
    ///
    /// # Safety
    /// `scan0` must point to `h` rows of `stride` bytes that outlive the returned bitmap.
    pub unsafe fn from_scan0(w: i32, h: i32, stride: i32, f: PixelFormat, scan0: *mut u8) -> Bitmap {
        super::startup();
        let mut b = std::ptr::null_mut();
        unsafe { GdipCreateBitmapFromScan0(w, h, stride, f.gp(), Some(scan0 as *const u8), &mut b) };
        Bitmap { bmp: b }
    }
    /// C# `Icon.ToBitmap()`: the icon's own colours with its alpha (or its mask when it has none), 32bpp ARGB.
    pub fn from_hicon(hicon: HICON) -> Option<Bitmap> {
        unsafe {
            let mut ii = ICONINFO::default();
            GetIconInfo(hicon, &mut ii).ok()?;
            let cleanup = |ii: &ICONINFO| {
                if !ii.hbmColor.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
                }
                if !ii.hbmMask.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
                }
            };
            if ii.hbmColor.is_invalid() {
                cleanup(&ii);
                return None;
            }
            let mut bm = BITMAP::default();
            GetObjectW(HGDIOBJ(ii.hbmColor.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _));
            let (w, h) = (bm.bmWidth, bm.bmHeight);
            let color = read_bits(ii.hbmColor, w, h);
            let mask = read_bits(ii.hbmMask, w, h);
            cleanup(&ii);
            let color = color?;
            let has_alpha = color.iter().any(|p| p >> 24 != 0);
            let out = Bitmap::try_new(w, h, PixelFormat::Format32bppArgb)?;
            {
                let lock = out.lock_bits(Rect::new(0, 0, w, h), ImageLockMode::WriteOnly, PixelFormat::Format32bppArgb)?;
                for y in 0..h {
                    let row = lock.row_mut(y);
                    for x in 0..w {
                        let i = (y * w + x) as usize;
                        let c = color[i];
                        row[x as usize] = if has_alpha {
                            c
                        } else {
                            let transparent = mask.as_ref().is_some_and(|m| m[i] & 0x00FF_FFFF != 0);
                            if transparent { 0 } else { c | 0xFF00_0000 }
                        };
                    }
                }
            }
            Some(out)
        }
    }
    /// C# `Image.FromHbitmap(hbitmap)` (GDI+ conversion: alpha is not kept, as in .NET).
    pub fn from_hbitmap(hbmp: HBITMAP) -> Option<Bitmap> {
        super::startup();
        let mut b = std::ptr::null_mut();
        let s = unsafe { GdipCreateBitmapFromHBITMAP(hbmp, HPALETTE::default(), &mut b) };
        (ok(s) && !b.is_null()).then_some(Bitmap { bmp: b })
    }
    /// An image file decoded into a 32bpp ARGB bitmap of its own (the file is not kept open or locked).
    pub fn from_file(path: &Path) -> Option<Bitmap> {
        let bytes = std::fs::read(path).ok()?;
        Bitmap::from_bytes(&bytes)
    }
    /// An encoded image (PNG, JPEG, BMP, ...) decoded into a 32bpp ARGB bitmap.
    pub fn from_bytes(bytes: &[u8]) -> Option<Bitmap> {
        super::startup();
        unsafe {
            let stream = SHCreateMemStream(Some(bytes))?;
            let mut b = std::ptr::null_mut();
            if !ok(GdipCreateBitmapFromStream(&stream, &mut b)) || b.is_null() {
                return None;
            }
            let src = Bitmap { bmp: b };
            src.clone_area(Rect::new(0, 0, src.width(), src.height()), PixelFormat::Format32bppArgb)
        }
    }
    pub fn raw(&self) -> *mut GpBitmap {
        self.bmp
    }
    pub fn width(&self) -> i32 {
        let mut w = 0u32;
        unsafe { GdipGetImageWidth(self.bmp as *mut GpImage, &mut w) };
        w as i32
    }
    pub fn height(&self) -> i32 {
        let mut h = 0u32;
        unsafe { GdipGetImageHeight(self.bmp as *mut GpImage, &mut h) };
        h as i32
    }
    #[cfg(test)]
    pub fn size(&self) -> crate::gfx::Size {
        crate::gfx::Size::new(self.width(), self.height())
    }
    /// The GDI+ pixel format code (compare with [`PixelFormat::gp`]).
    #[cfg(test)]
    pub fn pixel_format(&self) -> i32 {
        let mut f = 0;
        unsafe { GdipGetImagePixelFormat(self.bmp as *mut GpImage, &mut f) };
        f
    }
    /// C# `GetPixel` (tests read pixels back with it).
    #[cfg(test)]
    pub fn get_pixel(&self, x: i32, y: i32) -> Color {
        let mut c = 0u32;
        unsafe { GdipBitmapGetPixel(self.bmp, x, y, &mut c) };
        Color::from_u32(c)
    }
    #[cfg(test)]
    pub fn set_pixel(&self, x: i32, y: i32, c: Color) {
        unsafe { GdipBitmapSetPixel(self.bmp, x, y, c.to_argb()) };
    }
    /// C# `LockBits(rect, mode, format)`; unlocked when the guard drops.
    pub fn lock_bits(&self, r: Rect, mode: ImageLockMode, f: PixelFormat) -> Option<BitmapLock<'_>> {
        let rect = windows::Win32::Graphics::GdiPlus::Rect { X: r.x, Y: r.y, Width: r.width, Height: r.height };
        let mut data = BitmapData::default();
        let s = unsafe { GdipBitmapLockBits(self.bmp, &rect, mode as u32, f.gp(), &mut data) };
        ok(s).then_some(BitmapLock { bmp: self, data })
    }
    /// C# `Bitmap.Clone(rect, format)`: a copy of part of the bitmap in another pixel format.
    pub fn clone_area(&self, r: Rect, f: PixelFormat) -> Option<Bitmap> {
        let mut b = std::ptr::null_mut();
        let s = unsafe { GdipCloneBitmapAreaI(r.x, r.y, r.width, r.height, f.gp(), self.bmp, &mut b) };
        (ok(s) && !b.is_null()).then_some(Bitmap { bmp: b })
    }
    /// C# `bmp.Save(path)` / `Save(path, ImageFormat.Png)`: writes a PNG. False if it could not.
    pub fn save_png(&self, path: &Path) -> bool {
        let Some(clsid) = png_encoder() else { return false };
        let w: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        let s = unsafe { GdipSaveImageToFile(self.bmp as *mut GpImage, PCWSTR(w.as_ptr()), &clsid, std::ptr::null()) };
        ok(s)
    }
    /// C# `GetHbitmap(background)`: a 32bpp DIB section copy (the caller frees it with `DeleteObject`).
    pub fn get_hbitmap(&self, background: Color) -> HBITMAP {
        let mut h = HBITMAP::default();
        unsafe { GdipCreateHBITMAPFromBitmap(self.bmp, &mut h, background.to_argb()) };
        h
    }
    /// C# `Graphics.CopyFromScreen` into a new bitmap: what is on screen in `r` now (32bpp ARGB, opaque), or None.
    pub fn copy_from_screen(r: Rect) -> Option<Bitmap> {
        use windows::Win32::Graphics::Gdi::{
            BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, SRCCOPY, SelectObject,
        };
        if r.width <= 0 || r.height <= 0 {
            return None;
        }
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let hbmp = CreateCompatibleBitmap(screen, r.width, r.height);
            let old = SelectObject(mem, HGDIOBJ(hbmp.0));
            let ok = BitBlt(mem, 0, 0, r.width, r.height, Some(screen), r.x, r.y, SRCCOPY | CAPTUREBLT).is_ok();
            SelectObject(mem, old);
            let out = if ok {
                Bitmap::from_hbitmap(hbmp).and_then(|b| b.clone_area(Rect::new(0, 0, r.width, r.height), PixelFormat::Format32bppArgb))
            } else {
                None
            };
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            out
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.bmp.is_null() {
            unsafe { GdipDisposeImage(self.bmp as *mut GpImage) };
        }
    }
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bitmap({}x{})", self.width(), self.height())
    }
}

/// Locked pixels of a [`Bitmap`] (C# `BitmapData`); unlocks on drop. Rows are `u32` pixels in 0xAARRGGBB order.
pub struct BitmapLock<'a> {
    bmp: &'a Bitmap,
    data: BitmapData,
}

impl BitmapLock<'_> {
    pub fn width(&self) -> i32 {
        self.data.Width as i32
    }
    pub fn height(&self) -> i32 {
        self.data.Height as i32
    }
    /// Bytes per row (may be negative for bottom-up data; GDI+ locks top-down).
    pub fn stride(&self) -> i32 {
        self.data.Stride
    }
    pub fn scan0(&self) -> *mut u8 {
        self.data.Scan0 as *mut u8
    }
    /// One row of 32-bit pixels (only for 32bpp locks).
    pub fn row(&self, y: i32) -> &[u32] {
        assert!(y >= 0 && y < self.height());
        unsafe { std::slice::from_raw_parts(self.scan0().offset(y as isize * self.stride() as isize) as *const u32, self.width() as usize) }
    }
    /// One row of 32-bit pixels, writable (only for 32bpp locks).
    #[allow(clippy::mut_from_ref)]
    pub fn row_mut(&self, y: i32) -> &mut [u32] {
        assert!(y >= 0 && y < self.height());
        unsafe {
            std::slice::from_raw_parts_mut(self.scan0().offset(y as isize * self.stride() as isize) as *mut u32, self.width() as usize)
        }
    }
}

impl Drop for BitmapLock<'_> {
    fn drop(&mut self) {
        unsafe { GdipBitmapUnlockBits(self.bmp.bmp, &mut self.data) };
    }
}

/// A GDI bitmap's pixels as top-down 32bpp (0xAARRGGBB), or None.
unsafe fn read_bits(hbmp: HBITMAP, w: i32, h: i32) -> Option<Vec<u32>> {
    if hbmp.is_invalid() || w <= 0 || h <= 0 {
        return None;
    }
    let mut px = vec![0u32; (w * h) as usize];
    let mut bi = BITMAPINFO {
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
    unsafe {
        let dc = GetDC(None);
        let lines = GetDIBits(dc, hbmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        (lines == h).then_some(px)
    }
}

/// The CLSID of GDI+'s PNG encoder.
fn png_encoder() -> Option<GUID> {
    thread_local!(static PNG: std::cell::OnceCell<Option<GUID>> = const { std::cell::OnceCell::new() });
    PNG.with(|c| {
        *c.get_or_init(|| unsafe {
            let (mut n, mut size) = (0u32, 0u32);
            if !ok(GdipGetImageEncodersSize(&mut n, &mut size)) || size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            let codecs = buf.as_mut_ptr() as *mut ImageCodecInfo;
            if !ok(GdipGetImageEncoders(n, size, codecs)) {
                return None;
            }
            (0..n as usize)
                .map(|i| &*codecs.add(i))
                .find(|c| c.MimeType.to_string().map(|m| m == "image/png").unwrap_or(false))
                .map(|c| c.Clsid)
        })
    })
}
