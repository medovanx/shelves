//! `ThemedMenuRenderer`, as the painter of the `forms::menu` engine.

use crate::forms::menu::{ContextMenu, ItemLayout, ItemState, MenuItem, MenuMetrics, MenuRenderer};
use crate::gfx::{
    Color, Font, FontStyle, Graphics, InterpolationMode, Pen, PointF, Rect, RectF, SmoothingMode, SolidBrush, TextFormatFlags, TextRenderer,
};
use crate::interop::native::Native;
use crate::ui::styling::{art::Art, theme::Theme};
use std::rc::Rc;
use windows::Win32::Foundation::HWND;

/// Menus in the app's own style: the theme surface, rounded hover rows inset from the edges, an accent check, dim
/// separators and submenu arrows, and an icon-font glyph beside an item that has a [`MenuGlyph`]. Menus made with
/// [`ThemedMenuRenderer::menu`] are also rounded (without a shadow) and get roomier rows (C# `Style`).
pub struct ThemedMenuRenderer {
    t: Theme,
}

impl ThemedMenuRenderer {
    /// The red of delete items.
    pub const DANGER: Color = Color::from_rgb(232, 72, 85);

    pub fn new(t: Theme) -> Rc<ThemedMenuRenderer> {
        Rc::new(ThemedMenuRenderer { t })
    }

    /// C# `new ContextMenuStrip { RightToLeft = ... }` + `ThemedMenuRenderer.Style(menu, theme)`.
    pub fn menu(theme: Theme, rtl: bool) -> ContextMenu {
        let mut m = ContextMenu::new(ThemedMenuRenderer::new(theme));
        m.right_to_left = rtl;
        m
    }

    fn is_danger(item: &MenuItem) -> bool {
        item.fore_color.map(|c| c.to_argb()) == Some(Self::DANGER.to_argb())
    }

    /// The icon or check in the image margin, centred on the text's own rectangle rather than the row.
    fn draw_margin_glyph(&self, g: &mut Graphics, item: &MenuItem, l: &ItemLayout, line: Rect, s: f32, rtl: bool) {
        let m = l.margin;
        if m.width <= 0 {
            return;
        }
        let icon = item.glyph.is_some();
        let glyph = match &item.glyph {
            Some(mg) => mg.glyph.clone(),
            None if item.checked => "\u{E73E}".to_string(),
            None => return,
        };
        let mut b = RectF::new(m.x as f32, line.y as f32, m.width as f32, line.height as f32);
        b = b.offset(if rtl { -2.0 * s } else { 2.0 * s }, 0.0);
        let c = match &item.glyph {
            Some(mg) => {
                if !item.enabled {
                    Color::with_alpha(120, self.t.dim())
                } else {
                    mg.color.unwrap_or(self.t.dim())
                }
            }
            None => self.t.accent(),
        };
        Art::glyph_centered(g, &glyph, (if icon { 14.0 } else { 11.0 }) * s, b, c);
    }
}

impl MenuRenderer for ThemedMenuRenderer {
    fn metrics(&self, dpi: u32) -> MenuMetrics {
        let s = dpi as f32 / 96.0;
        let px = |v: f32| (v * s) as i32;
        MenuMetrics {
            padding_top: px(4.0),
            padding_bottom: px(4.0),
            item_padding: px(4.0),
            separator_height: px(6.0).max(3),
            image_margin: px(16.0) + px(8.0),
            image_size: px(16.0),
            text_left: px(8.0),
            text_right: px(9.0),
            arrow_width: px(20.0),
        }
    }

    fn font(&self, dpi: u32) -> Font {
        Font::from_points("Segoe UI", 9.5, FontStyle::REGULAR, dpi)
    }

    fn render_background(&self, g: &mut Graphics, r: Rect, _dpi: u32) {
        g.fill_rect(&SolidBrush::new(self.t.surface()), r);
    }

    fn render_item(&self, g: &mut Graphics, item: &MenuItem, l: &ItemLayout, state: ItemState, font: &Font) {
        let s = state.dpi as f32 / 96.0;
        let b = l.bounds;
        // Background: a rounded pill inset from the edges.
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        if state.selected && item.enabled {
            let r = RectF::new(b.x as f32 + 4.0 * s, b.y as f32 + 1.0 * s, b.width as f32 - 8.0 * s, b.height as f32 - 2.0 * s);
            let base = if Self::is_danger(item) { Self::DANGER } else { self.t.accent() };
            Art::fill_round(g, r, 5.0 * s, Color::with_alpha(if self.t.dark { 40 } else { 24 }, base));
        }
        // Image (the app icon in the header) in full colour, even when disabled; same 2px inset as the glyphs.
        if let Some(img) = &item.image {
            g.set_interpolation_mode(InterpolationMode::HighQualityBicubic);
            let inset = (2.0 * s).round() as i32 * if state.rtl { -1 } else { 1 };
            let r = l.image_rect;
            g.draw_image(img, RectF::new((r.x + inset) as f32, (b.y + (b.height - r.height) / 2) as f32, r.width as f32, r.height as f32));
        }
        // Text, centred in the row (Windows put it ~3.5 px above the middle).
        let mut flags =
            TextFormatFlags::LEFT | TextFormatFlags::VERTICAL_CENTER | TextFormatFlags::SINGLE_LINE | TextFormatFlags::HIDE_PREFIX;
        if state.rtl {
            flags = TextFormatFlags::RIGHT
                | TextFormatFlags::VERTICAL_CENTER
                | TextFormatFlags::SINGLE_LINE
                | TextFormatFlags::HIDE_PREFIX
                | TextFormatFlags::RIGHT_TO_LEFT;
        }
        let th = TextRenderer::measure_text(if item.text.is_empty() { " " } else { &item.text }, font).height;
        let tr = Rect::new(l.text_rect.x, b.y + (b.height - th) / 2, l.text_rect.width, th);
        self.draw_margin_glyph(g, item, l, tr, s, state.rtl);
        let color = if !item.enabled {
            self.t.dim()
        } else if Self::is_danger(item) {
            Self::DANGER
        } else if item.checked {
            self.t.accent()
        } else {
            self.t.text()
        };
        TextRenderer::draw_text_on(g, &item.text, font, tr, color, None, flags);
        // Submenu arrow in Dim.
        if item.has_submenu() {
            let a = l.arrow_rect;
            let cx = a.x as f32 + a.width as f32 / 2.0;
            let cy = b.y as f32 + b.height as f32 / 2.0;
            let h = 4.0 * s;
            let w = 2.0 * s;
            let pts = if state.rtl {
                [PointF::new(cx + w, cy - h), PointF::new(cx - w, cy), PointF::new(cx + w, cy + h)]
            } else {
                [PointF::new(cx - w, cy - h), PointF::new(cx + w, cy), PointF::new(cx - w, cy + h)]
            };
            g.fill_polygon(&SolidBrush::new(self.t.dim()), &pts);
        }
    }

    fn render_separator(&self, g: &mut Graphics, b: Rect, dpi: u32) {
        let s = dpi as f32 / 96.0;
        let y = (b.y + b.height / 2) as f32;
        let pen = Pen::new(self.t.border(), s.max(1.0));
        g.draw_line(&pen, b.x as f32 + 12.0 * s, y, b.right() as f32 - 12.0 * s, y);
    }

    fn on_popup_shown(&self, hwnd: HWND, _dpi: u32) {
        Native::round_corners_no_shadow(hwnd, self.t.dark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forms::menu::ItemLayout;
    use crate::gfx::Bitmap;

    #[test]
    fn renders_items_and_separators_into_a_bitmap() {
        crate::gfx::startup();
        let r = ThemedMenuRenderer::new(Theme::new(true));
        let m = r.metrics(96);
        assert_eq!((m.padding_top, m.item_padding, m.image_size), (4, 4, 16));
        let font = r.font(96);
        assert!((font.size_px() - 12.666_667).abs() < 0.01);
        let bmp = Bitmap::new(200, 60);
        {
            let mut g = Graphics::from_image(&bmp);
            r.render_background(&mut g, Rect::new(0, 0, 200, 60), 96);
            let l = ItemLayout {
                bounds: Rect::new(0, 4, 200, 27),
                text_rect: Rect::new(32, 4, 130, 27),
                margin: Rect::new(0, 4, 24, 27),
                image_rect: Rect::new(4, 9, 16, 16),
                arrow_rect: Rect::new(180, 4, 20, 27),
            };
            let item = MenuItem::new("Rename").glyph(Art::ICON_RENAME).submenu(vec![MenuItem::new("x")]);
            r.render_item(&mut g, &item, &l, ItemState { selected: true, rtl: false, dpi: 96 }, &font);
            r.render_separator(&mut g, Rect::new(0, 31, 200, 6), 96);
        }
        // Background is the dark Surface, and something was drawn over it in the item row.
        assert_eq!(bmp.get_pixel(199, 59), Theme::new(true).surface());
        let row_has_ink = (0..200).any(|x| (4..31).any(|y| bmp.get_pixel(x, y) != Theme::new(true).surface()));
        assert!(row_has_ink);
    }
}
