//! WinForms `TextRenderer`: GDI `DrawTextExW` with the same padding, vertical centring and measuring rules, so control
//! text lands on the same pixels as in the C# app.

use super::font::Font;
use super::graphics::Graphics;
use super::{Color, Rect, Size};
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DRAW_TEXT_FORMAT, DRAWTEXTPARAMS, DT_BOTTOM, DT_CALCRECT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DrawTextExW,
    HDC, HGDIOBJ, OPAQUE, RestoreDC, SaveDC, SelectObject, SetBkColor, SetBkMode, SetTextAlign, SetTextColor, TEXT_ALIGN_OPTIONS,
    TRANSPARENT,
};

/// C# `TextFormatFlags` (same values; the GDI ones are passed to `DrawTextExW` as they are).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct TextFormatFlags(pub u32);

impl TextFormatFlags {
    pub const LEFT: TextFormatFlags = TextFormatFlags(0);
    pub const TOP: TextFormatFlags = TextFormatFlags(0);
    pub const HORIZONTAL_CENTER: TextFormatFlags = TextFormatFlags(0x1);
    pub const RIGHT: TextFormatFlags = TextFormatFlags(0x2);
    pub const VERTICAL_CENTER: TextFormatFlags = TextFormatFlags(0x4);
    pub const BOTTOM: TextFormatFlags = TextFormatFlags(0x8);
    pub const WORD_BREAK: TextFormatFlags = TextFormatFlags(0x10);
    pub const SINGLE_LINE: TextFormatFlags = TextFormatFlags(0x20);
    pub const NO_PREFIX: TextFormatFlags = TextFormatFlags(0x800);
    pub const TEXT_BOX_CONTROL: TextFormatFlags = TextFormatFlags(0x2000);
    pub const END_ELLIPSIS: TextFormatFlags = TextFormatFlags(0x8000);
    pub const RIGHT_TO_LEFT: TextFormatFlags = TextFormatFlags(0x20000);
    pub const HIDE_PREFIX: TextFormatFlags = TextFormatFlags(0x100000);
    pub const NO_PADDING: TextFormatFlags = TextFormatFlags(0x10000000);
    pub const LEFT_AND_RIGHT_PADDING: TextFormatFlags = TextFormatFlags(0x20000000);

    pub const fn contains(self, o: TextFormatFlags) -> bool {
        self.0 & o.0 == o.0 && o.0 != 0
    }
    /// The bits `DrawTextExW` understands (the WinForms-only ones removed).
    pub const fn dt(self) -> DRAW_TEXT_FORMAT {
        DRAW_TEXT_FORMAT(self.0 & 0x00FF_FFFF)
    }
}

impl std::ops::BitOr for TextFormatFlags {
    type Output = TextFormatFlags;
    fn bitor(self, o: TextFormatFlags) -> TextFormatFlags {
        TextFormatFlags(self.0 | o.0)
    }
}

impl std::ops::BitOrAssign for TextFormatFlags {
    fn bitor_assign(&mut self, o: TextFormatFlags) {
        self.0 |= o.0;
    }
}

impl std::ops::BitAnd for TextFormatFlags {
    type Output = TextFormatFlags;
    fn bitand(self, o: TextFormatFlags) -> TextFormatFlags {
        TextFormatFlags(self.0 & o.0)
    }
}

impl std::ops::Not for TextFormatFlags {
    type Output = TextFormatFlags;
    fn not(self) -> TextFormatFlags {
        TextFormatFlags(!self.0)
    }
}

/// WinForms' unbounded size (`int.MaxValue` both ways).
pub const MAX_SIZE: Size = Size { width: i32::MAX, height: i32::MAX };

/// WinForms `TextRenderer`.
pub struct TextRenderer;

impl TextRenderer {
    /// The left and right margins WinForms gives `DrawTextExW` (`GlyphOverhangPadding` unless `NoPadding`).
    fn margins(font: &Font, flags: TextFormatFlags) -> DRAWTEXTPARAMS {
        let h = font.text_metric_height() as f32;
        let (l, r) = if flags.contains(TextFormatFlags::NO_PADDING) {
            (0, 0)
        } else if flags.contains(TextFormatFlags::LEFT_AND_RIGHT_PADDING) {
            let o = h * 2.0 / 6.0;
            (o.ceil() as i32, (o * 1.5).ceil() as i32)
        } else {
            let o = h / 6.0;
            (o.ceil() as i32, (o * 1.5).ceil() as i32)
        };
        DRAWTEXTPARAMS { cbSize: std::mem::size_of::<DRAWTEXTPARAMS>() as u32, iLeftMargin: l, iRightMargin: r, ..Default::default() }
    }

    /// C# `TextRenderer.DrawText(dc, text, font, bounds, foreColor, backColor, flags)` on a GDI device context.
    /// `back = None` draws on a transparent background (C# `Color.Empty`).
    pub fn draw_text(hdc: HDC, text: &str, font: &Font, bounds: Rect, fore: Color, back: Option<Color>, flags: TextFormatFlags) {
        if text.is_empty() {
            return;
        }
        let mut w: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let saved = SaveDC(hdc);
            SetTextAlign(hdc, TEXT_ALIGN_OPTIONS(0));
            SetTextColor(hdc, COLORREF(fore.to_colorref()));
            SelectObject(hdc, HGDIOBJ(font.text_hfont().0));
            match back {
                Some(b) if b.a != 0 => {
                    SetBkMode(hdc, OPAQUE);
                    SetBkColor(hdc, COLORREF(b.to_colorref()));
                }
                _ => {
                    SetBkMode(hdc, TRANSPARENT);
                }
            }
            let mut params = Self::margins(font, flags);
            let mut b = Self::adjust_vertical(hdc, &mut w, bounds, flags, &mut params);
            if b.width == MAX_SIZE.width {
                b.width -= b.x;
            }
            if b.height == MAX_SIZE.height {
                b.height -= b.y;
            }
            let mut rc: RECT = b.to_win();
            DrawTextExW(hdc, &mut w, &mut rc, flags.dt(), Some(&params));
            let _ = RestoreDC(hdc, saved);
        }
    }

    /// `draw_text` onto a GDI+ Graphics (C# passed `e.Graphics` / a bitmap's Graphics as the `IDeviceContext`).
    pub fn draw_text_on(g: &mut Graphics, text: &str, font: &Font, bounds: Rect, fore: Color, back: Option<Color>, flags: TextFormatFlags) {
        g.with_hdc(|hdc| Self::draw_text(hdc, text, font, bounds, fore, back, flags));
    }

    /// C# `TextRenderer.MeasureText(text, font)`.
    pub fn measure_text(text: &str, font: &Font) -> Size {
        Self::measure_text_with(text, font, MAX_SIZE, TextFormatFlags::BOTTOM)
    }

    /// C# `TextRenderer.MeasureText(text, font, proposedSize, flags)` (also the `(IDeviceContext, ...)` overloads: GDI
    /// measures the same on any device context for these pixel-sized fonts).
    pub fn measure_text_with(text: &str, font: &Font, proposed: Size, flags: TextFormatFlags) -> Size {
        if text.is_empty() {
            return Size::EMPTY;
        }
        let mut w: Vec<u16> = text.encode_utf16().collect();
        let params = Self::margins(font, flags);
        let mut proposed = proposed;
        let min_width = 1 + params.iLeftMargin + params.iRightMargin;
        if proposed.width <= min_width {
            proposed.width = min_width;
        }
        if proposed.height <= 0 {
            proposed.height = 1;
        }
        let mut dt = flags.dt();
        if proposed.height == MAX_SIZE.height && dt.0 & DT_SINGLELINE.0 != 0 {
            dt.0 &= !(DT_BOTTOM.0 | DT_VCENTER.0);
        }
        if proposed.width == MAX_SIZE.width {
            dt.0 &= !DT_WORDBREAK.0;
        }
        dt.0 |= DT_CALCRECT.0;
        let mut rc = RECT { left: 0, top: 0, right: proposed.width, bottom: proposed.height };
        unsafe {
            let dc = measure_dc();
            let old = SelectObject(dc, HGDIOBJ(font.text_hfont().0));
            DrawTextExW(dc, &mut w, &mut rc, dt, Some(&params));
            SelectObject(dc, old);
        }
        Size::new(rc.right - rc.left, rc.bottom - rc.top)
    }

    /// WinForms' `AdjustForVerticalAlignment`: GDI ignores VCENTER/BOTTOM for multi-line text, so move the box instead.
    fn adjust_vertical(hdc: HDC, text: &mut [u16], bounds: Rect, flags: TextFormatFlags, params: &mut DRAWTEXTPARAMS) -> Rect {
        let dt = flags.dt().0;
        let is_top = dt & DT_BOTTOM.0 == 0 && dt & DT_VCENTER.0 == 0;
        if is_top || dt & DT_SINGLELINE.0 != 0 || dt & DT_CALCRECT.0 != 0 {
            return bounds;
        }
        let mut rc: RECT = bounds.to_win();
        let text_h = unsafe { DrawTextExW(hdc, text, &mut rc, DRAW_TEXT_FORMAT(dt | DT_CALCRECT.0), Some(params)) };
        if text_h > bounds.height {
            return bounds;
        }
        let mut b = bounds;
        if dt & DT_VCENTER.0 != 0 {
            b.y = bounds.y + bounds.height / 2 - text_h / 2;
        } else {
            b.y = bounds.bottom() - text_h;
        }
        b
    }
}

/// A memory DC for measuring, made once per thread.
fn measure_dc() -> HDC {
    thread_local!(static DC: HDC = unsafe { CreateCompatibleDC(None) });
    DC.with(|d| *d)
}
