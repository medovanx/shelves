//! `System.Drawing.Font` and `FontFamily`, backed by both GDI+ (`GpFont`, for `Graphics::draw_string` and paths) and
//! GDI (`HFONT`, for `TextRenderer` and native controls), each made on first use.
//!
//! C# made fonts in points (`new Font("Segoe UI", 9.5f)`) or pixels (`new Font(name, 12f * s, GraphicsUnit.Pixel)`).
//! Here every font is held in pixels: [`Font::new`] takes pixels, [`Font::from_points`] converts with the DPI you pass.
//! C# converted points with the system DPI; pass the window's DPI (`ControlBase::device_dpi`) and a window on a monitor
//! with another scale gets text of the right size (on the primary monitor both are the same).

use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DEFAULT_CHARSET, DEFAULT_QUALITY, DeleteObject, FONT_QUALITY, GetDC, GetTextMetricsW, HFONT, HGDIOBJ, LOGFONTW,
    ReleaseDC, SelectObject, TEXTMETRICW,
};
use windows::Win32::Graphics::GdiPlus::*;
use windows::core::PCWSTR;

/// C# `FontStyle` (bit set).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct FontStyle(pub i32);

impl FontStyle {
    pub const REGULAR: FontStyle = FontStyle(0);
    pub const BOLD: FontStyle = FontStyle(1);
    pub const ITALIC: FontStyle = FontStyle(2);
    pub const UNDERLINE: FontStyle = FontStyle(4);
    pub const STRIKEOUT: FontStyle = FontStyle(8);
    pub const fn contains(self, o: FontStyle) -> bool {
        self.0 & o.0 == o.0 && o.0 != 0
    }
}

impl std::ops::BitOr for FontStyle {
    type Output = FontStyle;
    fn bitor(self, o: FontStyle) -> FontStyle {
        FontStyle(self.0 | o.0)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// C# `FontFamily`.
pub struct FontFamily(*mut GpFontFamily);

impl FontFamily {
    /// The named family, or GDI+'s generic sans serif when it is not installed (as .NET falls back).
    pub fn new(name: &str) -> FontFamily {
        let w = wide(name);
        let mut f = std::ptr::null_mut();
        let s = unsafe { GdipCreateFontFamilyFromName(PCWSTR(w.as_ptr()), std::ptr::null_mut(), &mut f) };
        if !super::ok(s) || f.is_null() {
            unsafe { GdipGetGenericFontFamilySansSerif(&mut f) };
        }
        FontFamily(f)
    }
    /// True when a family with exactly this name is installed (C# `InstalledFontCollection().Families.Any(f => f.Name == name)`).
    pub fn is_installed(name: &str) -> bool {
        thread_local!(static CACHE: std::cell::RefCell<HashMap<String, bool>> = Default::default());
        if let Some(hit) = CACHE.with(|c| c.borrow().get(name).copied()) {
            return hit;
        }
        let found = installed_family_names().iter().any(|n| n == name);
        CACHE.with(|c| c.borrow_mut().insert(name.to_string(), found));
        found
    }
    pub(crate) fn raw(&self) -> *const GpFontFamily {
        self.0
    }
}

impl Drop for FontFamily {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDeleteFontFamily(self.0) };
        }
    }
}

/// Names of every installed font family, as GDI+ lists them.
pub fn installed_family_names() -> Vec<String> {
    super::startup();
    let mut names = Vec::new();
    unsafe {
        let mut coll = std::ptr::null_mut();
        if !super::ok(GdipNewInstalledFontCollection(&mut coll)) {
            return names;
        }
        let mut count = 0;
        GdipGetFontCollectionFamilyCount(coll, &mut count);
        let mut fams = vec![std::ptr::null_mut::<GpFontFamily>(); count.max(0) as usize];
        let mut found = 0;
        GdipGetFontCollectionFamilyList(coll, &mut fams, &mut found);
        for f in fams.into_iter().take(found.max(0) as usize) {
            let mut buf = [0u16; 32];
            if super::ok(GdipGetFamilyName(f, &mut buf, 0)) {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                names.push(String::from_utf16_lossy(&buf[..len]));
            }
        }
    }
    names
}

/// C# `Font`, held in pixels. Cheap to make; the GDI+ and GDI objects are created on first use and freed on drop.
pub struct Font {
    family: String,
    px: f32,
    style: FontStyle,
    dpi: u32,
    gp: OnceCell<*mut GpFont>,
    hfont: OnceCell<HFONT>,
    text_hfont: OnceCell<HFONT>,
    tm_height: Cell<i32>,
}

impl Font {
    /// C# `new Font(family, px, style, GraphicsUnit.Pixel)`.
    pub fn new(family: &str, px: f32, style: FontStyle) -> Font {
        Font {
            family: family.to_string(),
            px,
            style,
            dpi: 96,
            gp: OnceCell::new(),
            hfont: OnceCell::new(),
            text_hfont: OnceCell::new(),
            tm_height: Cell::new(-1),
        }
    }
    /// C# `new Font(family, pt, style)` (points), converted to pixels at `dpi` (`pt * dpi / 72`).
    pub fn from_points(family: &str, pt: f32, style: FontStyle, dpi: u32) -> Font {
        let mut f = Font::new(family, pt * dpi as f32 / 72.0, style);
        f.dpi = dpi;
        f
    }
    /// C# `new Font(font, style)`: same family and size, another style.
    pub fn with_style(&self, style: FontStyle) -> Font {
        let mut f = Font::new(&self.family, self.px, style);
        f.dpi = self.dpi;
        f
    }
    /// The em size in pixels.
    #[cfg(test)]
    pub fn size_px(&self) -> f32 {
        self.px
    }
    /// C# `Font.SizeInPoints` (at the DPI the font was made for; 96 for pixel fonts).
    pub fn size_in_points(&self) -> f32 {
        self.px * 72.0 / self.dpi as f32
    }
    pub fn bold(&self) -> bool {
        self.style.contains(FontStyle::BOLD)
    }

    /// The GDI+ font (UnitPixel), made on first use.
    pub fn gp(&self) -> *mut GpFont {
        *self.gp.get_or_init(|| {
            super::startup();
            let fam = FontFamily::new(&self.family);
            let mut f = std::ptr::null_mut();
            unsafe { GdipCreateFont(fam.raw(), self.px, self.style.0, UnitPixel, &mut f) };
            f
        })
    }

    /// The GDI font for native controls (`lfHeight = -round(px)`, as .NET's `Font.ToHfont` behind `WM_SETFONT`), made
    /// on first use, default quality (the system's ClearType setting).
    pub fn hfont(&self) -> HFONT {
        *self.hfont.get_or_init(|| self.make_hfont_px(self.native_px(), DEFAULT_QUALITY))
    }

    /// The GDI font `TextRenderer` draws and measures with, made on first use. WinForms' font cache sizes it
    /// `ceil(dpi * SizeInPoints / 72)` pixels, not rounded: a 10 pt font is 14 px at 96 DPI where `ToHfont` gives 13.
    pub fn text_hfont(&self) -> HFONT {
        *self.text_hfont.get_or_init(|| self.make_hfont_px(self.text_px(), DEFAULT_QUALITY))
    }

    /// `ToHfont`'s cell height: the em size rounded.
    fn native_px(&self) -> i32 {
        self.px.round() as i32
    }
    /// `TextRenderer`'s cell height: the em size rounded up. A whole-pixel size stays as it is (the small tolerance
    /// absorbs the float error .NET's points round trip leaves on pixel fonts, which lands just below the whole number).
    pub(crate) fn text_px(&self) -> i32 {
        (self.px - 0.001).ceil() as i32
    }

    fn make_hfont_px(&self, px: i32, quality: FONT_QUALITY) -> HFONT {
        let mut lf = LOGFONTW {
            lfHeight: -px,
            lfWeight: if self.bold() { 700 } else { 400 },
            lfItalic: self.style.contains(FontStyle::ITALIC) as u8,
            lfUnderline: self.style.contains(FontStyle::UNDERLINE) as u8,
            lfStrikeOut: self.style.contains(FontStyle::STRIKEOUT) as u8,
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: quality,
            ..Default::default()
        };
        for (i, c) in self.family.encode_utf16().take(31).enumerate() {
            lf.lfFaceName[i] = c;
        }
        unsafe { CreateFontIndirectW(&lf) }
    }

    /// GDI's `tmHeight` for this font (WinForms' `WindowsFont.Height`), which `TextRenderer` padding is based on.
    pub fn text_metric_height(&self) -> i32 {
        if self.tm_height.get() < 0 {
            unsafe {
                let dc = GetDC(Some(HWND::default()));
                let old = SelectObject(dc, HGDIOBJ(self.text_hfont().0));
                let mut tm = TEXTMETRICW::default();
                let h = if GetTextMetricsW(dc, &mut tm).as_bool() { tm.tmHeight } else { self.px.ceil() as i32 };
                SelectObject(dc, old);
                ReleaseDC(Some(HWND::default()), dc);
                self.tm_height.set(h);
            }
        }
        self.tm_height.get()
    }

    /// C# `Font.GetHeight(Graphics)`: the line spacing in pixels (pixel fonts do not depend on the Graphics' DPI).
    pub fn get_height(&self) -> f32 {
        let mut h = 0f32;
        unsafe { GdipGetFontHeightGivenDPI(self.gp(), 96.0, &mut h) };
        h
    }

    /// C# `Font.Height`: the line spacing rounded up.
    pub fn height(&self) -> i32 {
        self.get_height().ceil() as i32
    }
}

impl Clone for Font {
    fn clone(&self) -> Font {
        let mut f = Font::new(&self.family, self.px, self.style);
        f.dpi = self.dpi;
        f
    }
}

impl std::fmt::Debug for Font {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Font({:?}, {}px, {:?})", self.family, self.px, self.style)
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if let Some(&gp) = self.gp.get()
            && !gp.is_null()
        {
            unsafe { GdipDeleteFont(gp) };
        }
        for cell in [&self.hfont, &self.text_hfont] {
            if let Some(&h) = cell.get()
                && !h.is_invalid()
            {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(h.0));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_renderer_rounds_the_cell_height_up() {
        // WinForms' TextRenderer: ceil(dpi * points / 72); whole pixel sizes stay as they are.
        assert_eq!(Font::from_points("Segoe UI", 10.0, FontStyle::REGULAR, 96).text_px(), 14);
        assert_eq!(Font::from_points("Segoe UI", 9.75, FontStyle::REGULAR, 96).text_px(), 13);
        assert_eq!(Font::from_points("Segoe UI", 8.5, FontStyle::REGULAR, 96).text_px(), 12);
        assert_eq!(Font::from_points("Segoe UI", 9.0, FontStyle::REGULAR, 96).text_px(), 12);
        assert_eq!(Font::from_points("Segoe UI", 10.0, FontStyle::REGULAR, 120).text_px(), 17);
        assert_eq!(Font::new("Segoe UI", 13.0, FontStyle::REGULAR).text_px(), 13);
        assert_eq!(Font::new("Segoe UI", 13.2, FontStyle::REGULAR).text_px(), 14);
        // Native controls keep ToHfont's rounding.
        assert_eq!(Font::from_points("Segoe UI", 10.0, FontStyle::REGULAR, 96).native_px(), 13);
    }
}
