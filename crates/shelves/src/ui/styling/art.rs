//! `Art`: shared drawing: icon-font glyphs, text ink and rounded shapes.

use crate::gfx::{
    Color, FontFamily, FontStyle, Graphics, GraphicsPath, Matrix, Pen, PointF, RectF, SmoothingMode, SolidBrush, StringFormat,
};
use std::cell::OnceCell;

/// Shared drawing: icon-font glyphs, text ink and rounded shapes.
pub struct Art;

impl Art {
    /// Brand gradient, from the top-left of the app icon to the bottom-right.
    pub const BRAND_LIGHT: Color = Color::from_rgb(96, 120, 255);
    pub const BRAND_DARK: Color = Color::from_rgb(44, 44, 150);

    // Windows icon font: Segoe Fluent Icons (Win11) or Segoe MDL2 Assets (Win10) share these code points.
    pub const ICON_SETTINGS: &'static str = "\u{E713}";
    pub const ICON_ADD: &'static str = "\u{E710}";
    pub const ICON_HIDE: &'static str = "\u{ED1A}";
    pub const ICON_SNAPSHOT: &'static str = "\u{E81C}";
    pub const ICON_RESTORE: &'static str = "\u{E777}";
    pub const ICON_OPEN: &'static str = "\u{E8A7}";
    pub const ICON_FOLDER: &'static str = "\u{E8B7}";
    pub const ICON_UPDATE: &'static str = "\u{E895}";
    pub const ICON_EXIT: &'static str = "\u{E7E8}";
    pub const ICON_RENAME: &'static str = "\u{E8AC}";
    pub const ICON_DELETE: &'static str = "\u{E74D}";
    pub const ICON_SORT: &'static str = "\u{E8CB}";
    pub const ICON_SIZE: &'static str = "\u{E8E9}";
    pub const ICON_PIN: &'static str = "\u{E718}";
    pub const ICON_ROLL: &'static str = "\u{E70E}";
    pub const ICON_DOCK: &'static str = "\u{E90C}";

    /// "Segoe Fluent Icons" when installed, else "Segoe MDL2 Assets" (checked once).
    pub fn icon_font_name() -> &'static str {
        thread_local!(static NAME: OnceCell<&'static str> = const { OnceCell::new() });
        NAME.with(|n| {
            *n.get_or_init(|| if FontFamily::is_installed("Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" })
        })
    }

    /// The app's mark: two shelves, the top one open with three icons, the lower one rolled up.
    pub fn mark(g: &mut Graphics, b: RectF, c: Color) {
        let n = b.width;
        if n < 22.0 {
            Art::fill_round(g, RectF::new(b.x, b.y + n * 0.08, n, n * 0.5), n * 0.12, c);
            Art::fill_round(g, RectF::new(b.x, b.y + n * 0.7, n, n * 0.22), n * 0.1, c);
            return;
        }
        // Open shelf: an outline with three icons inside.
        let top = RectF::new(b.x, b.y, n, n * 0.6);
        {
            let pen = Pen::new(c, (n * 0.07).max(1.5));
            let path = Art::round_rect(top, n * 0.12);
            g.draw_path(&pen, &path);
        }
        let cell = n * 0.2;
        let gap = (n - cell * 3.0) / 4.0;
        let cy = top.y + n * 0.21;
        for i in 0..3 {
            Art::fill_round(g, RectF::new(b.x + gap + i as f32 * (cell + gap), cy, cell, cell), cell * 0.25, c);
        }
        // Rolled-up shelf: just its title bar.
        Art::fill_round(g, RectF::new(b.x, b.y + n * 0.74, n, n * 0.22), n * 0.1, c);
    }

    /// Draws an icon-font glyph with its real ink centred in `b` (glyph boxes sit off-centre).
    pub fn glyph_centered(g: &mut Graphics, glyph: &str, em_pixels: f32, b: RectF, c: Color) {
        let path = GraphicsPath::new();
        let family = FontFamily::new(Art::icon_font_name());
        path.add_string(glyph, &family, FontStyle::REGULAR.0, em_pixels, PointF::EMPTY, &StringFormat::generic_typographic());
        let ink = path.get_bounds();
        if ink.width <= 0.0 || ink.height <= 0.0 {
            return;
        }
        let m = Matrix::new();
        m.translate(b.left() + (b.width - ink.width) / 2.0 - ink.left(), b.top() + (b.height - ink.height) / 2.0 - ink.top());
        path.transform(&m);
        let old = g.smoothing_mode();
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.fill_path(&SolidBrush::new(c), &path);
        g.set_smoothing_mode(old);
    }

    pub fn fill_round(g: &mut Graphics, r: RectF, rad: f32, c: Color) {
        let p = Art::round_rect(r, rad);
        g.fill_path(&SolidBrush::new(c), &p);
    }

    /// A rectangle with only some corners rounded (the ones against a screen edge stay square).
    pub fn round_rect_corners(r: RectF, rad: f32, tl: bool, tr: bool, br: bool, bl: bool) -> GraphicsPath {
        let p = GraphicsPath::new();
        let d = (rad * 2.0).min(r.width.min(r.height));
        if d <= 0.0 {
            p.add_rectangle(r);
            return p;
        }
        if tl {
            p.add_arc(r.left(), r.top(), d, d, 180.0, 90.0)
        } else {
            p.add_line(r.left(), r.top(), r.left(), r.top())
        }
        if tr {
            p.add_arc(r.right() - d, r.top(), d, d, 270.0, 90.0)
        } else {
            p.add_line(r.right(), r.top(), r.right(), r.top())
        }
        if br {
            p.add_arc(r.right() - d, r.bottom() - d, d, d, 0.0, 90.0)
        } else {
            p.add_line(r.right(), r.bottom(), r.right(), r.bottom())
        }
        if bl {
            p.add_arc(r.left(), r.bottom() - d, d, d, 90.0, 90.0)
        } else {
            p.add_line(r.left(), r.bottom(), r.left(), r.bottom())
        }
        p.close_figure();
        p
    }

    /// A rounded rectangle (four quarter arcs of diameter `min(2 rad, w, h)`). C# threw on a zero size (GDI+ refuses
    /// an empty arc); here that gives a plain rectangle.
    pub fn round_rect(r: RectF, rad: f32) -> GraphicsPath {
        let d = (rad * 2.0).min(r.width.min(r.height));
        if d <= 0.0 {
            let p = GraphicsPath::new();
            p.add_rectangle(r);
            return p;
        }
        let p = GraphicsPath::new();
        p.add_arc(r.left(), r.top(), d, d, 180.0, 90.0);
        p.add_arc(r.right() - d, r.top(), d, d, 270.0, 90.0);
        p.add_arc(r.right() - d, r.bottom() - d, d, d, 0.0, 90.0);
        p.add_arc(r.left(), r.bottom() - d, d, d, 90.0, 90.0);
        p.close_figure();
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Bitmap;

    #[test]
    fn round_rect_bounds_match_the_rectangle() {
        crate::gfx::startup();
        let r = RectF::new(0.5, 0.5, 99.0, 39.0);
        let b = Art::round_rect(r, 6.0).get_bounds();
        assert!((b.x - 0.5).abs() < 0.01 && (b.width - 99.0).abs() < 0.01 && (b.height - 39.0).abs() < 0.01);
        // A zero-size rectangle does not fail.
        let _ = Art::round_rect(RectF::new(0.0, 0.0, 0.0, 10.0), 4.0);
    }

    #[test]
    fn filled_round_rect_paints_pixels() {
        crate::gfx::startup();
        let bmp = Bitmap::new(20, 20);
        {
            let mut g = Graphics::from_image(&bmp);
            Art::fill_round(&mut g, RectF::new(0.0, 0.0, 20.0, 20.0), 4.0, Color::from_rgb(10, 20, 30));
        }
        assert_eq!(bmp.get_pixel(10, 10), Color::from_rgb(10, 20, 30));
        // The corner pixel stays transparent (outside the arc).
        assert_eq!(bmp.get_pixel(0, 0).a, 0);
    }
}
