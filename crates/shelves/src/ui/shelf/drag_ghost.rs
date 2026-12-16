//! `DragGhost`: the icon that follows the mouse while Shelves drags icons out of a shelf.

use crate::forms::{Control, ControlBase, CreateParams};
use crate::gfx::text_renderer::MAX_SIZE;
use crate::gfx::{
    Bitmap, Color, Font, FontStyle, Graphics, ImageAttributes, ImageLockMode, InterpolationMode, PixelFormat, Point, Rect, RectF,
    SmoothingMode, SolidBrush, TextFormatFlags, TextRenderer,
};
use crate::interop::native::Native;
use crate::ui::shelf::shelf_item::IconCache;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::UI::WindowsAndMessaging::{WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_EX_TRANSPARENT};

/// The icon that follows the mouse while icons are dragged out of a shelf by Shelves itself (to the desktop or another
/// shelf). Click-through (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE), so
/// the window under the mouse is always the real target. Pushed with `Native::push_layered`.
pub struct DragGhost {
    pub(crate) base: ControlBase,
    pub(crate) image: Bitmap,
    pub(crate) hotspot: Point,
    /// The picture with the tip beside it (an `Rc` so it can be pushed without holding the cell's borrow).
    pub(crate) with_tip: RefCell<Option<Rc<Bitmap>>>,
    pub(crate) tip: RefCell<Option<String>>,
    pub(crate) at: Cell<Point>,
}

impl DragGhost {
    /// C# `CreateParams` + `ShowWithoutActivation`: a borderless top-most tool window, layered, click-through (so hit
    /// tests see what is under it), never activated.
    fn make(image: Bitmap, hotspot: Point) -> Rc<DragGhost> {
        // FormBorderStyle.None + ShowInTaskbar = false + TopMost, then ExStyle |= 0x80 | 0x80000 | 0x20 | 0x08000000.
        let params = CreateParams::layered_tool().with_ex_style(WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST);
        Rc::new_cyclic(|me: &Weak<DragGhost>| {
            let base = ControlBase::new_form(me.clone(), params);
            base.set_show_without_activation(true);
            DragGhost { base, image, hotspot, with_tip: RefCell::new(None), tip: RefCell::new(None), at: Cell::new(Point::default()) }
        })
    }

    /// A ready picture, with the point of it that sits under the mouse.
    pub fn from_picture(picture: Bitmap, hotspot: Point) -> Rc<DragGhost> {
        DragGhost::make(picture, hotspot)
    }

    /// The dragged items' icons, stacked (up to three, fanned out), at `px` and scale `s`.
    pub fn from_names(names: &[String], px: i32, s: f32) -> Rc<DragGhost> {
        let pad = (6.0 * s) as i32;
        let extra = (names.len() as i32 - 1).min(2) * (6.0 * s) as i32;
        let image = Bitmap::with_format(px + pad * 2 + extra, px + pad * 2 + extra, PixelFormat::Format32bppPArgb);
        {
            let mut g = Graphics::from_image(&image);
            g.set_interpolation_mode(InterpolationMode::HighQualityBicubic);
            // Up to three icons fanned out, the first on top, about two thirds opaque.
            let fade = ImageAttributes::faded(0.7);
            for i in (0..names.len().min(3)).rev() {
                let Some(icon) = IconCache::get(&names[i], px) else { continue };
                let off = i as i32 * (6.0 * s) as i32;
                let dest = RectF::new((pad + off) as f32, (pad + off) as f32, px as f32, px as f32);
                let src = RectF::new(0.0, 0.0, icon.width() as f32, icon.height() as f32);
                g.draw_image_src(&icon, dest, src, Some(&fade));
            }
        }
        let hotspot = Point::new(px / 2 + pad, px / 2 + pad);
        DragGhost::make(image, hotspot)
    }

    /// Follows the mouse (shows the window the first time).
    pub fn move_to(&self, screen: Point) {
        self.at.set(screen);
        if !self.base.visible() {
            self.base.show();
        }
        let tip = self.with_tip.borrow().clone();
        let bmp: &Bitmap = match &tip {
            Some(b) => b,
            None => &self.image,
        };
        Native::push_layered(self.base.handle(), bmp, screen.x - self.hotspot.x, screen.y - self.hotspot.y, 255);
    }

    /// The note beside the mouse that says what a drop does, as Windows shows it ("Move to Recycle Bin"), with the
    /// target's name in blue; None for none. `format` holds {0} where the name goes.
    pub fn set_tip(&self, format: Option<&str>, name: Option<&str>) {
        let key = format.map(|f| format!("{f}|{}", name.unwrap_or("")));
        if *self.tip.borrow() == key {
            return;
        }
        *self.tip.borrow_mut() = key;
        let composed = format.map(|f| Rc::new(self.compose(f, name.unwrap_or(""))));
        *self.with_tip.borrow_mut() = composed;
        if self.base.visible() {
            self.move_to(self.at.get());
        }
    }

    /// The picture with the tip box beside it.
    pub(crate) fn compose(&self, format: &str, name: &str) -> Bitmap {
        let s = self.base.scale();
        let (before, after, has_name) = split_tip(format);
        let name = if has_name { name } else { "" };
        let font = Font::new("Segoe UI", 12.0 * s, FontStyle::REGULAR);
        let flags = TextFormatFlags::NO_PADDING | TextFormatFlags::SINGLE_LINE | TextFormatFlags::NO_PREFIX;
        let measure = |t: &str| TextRenderer::measure_text_with(t, &font, MAX_SIZE, flags);
        let w1 = if !before.is_empty() { measure(before).width } else { 0 };
        let w2 = if !name.is_empty() { measure(name).width } else { 0 };
        let w3 = if !after.is_empty() { measure(after).width } else { 0 };
        let th = measure("Ag").height;
        let round = |v: f32| (v as f64).round_ties_even() as i32;
        let (pad, arrow, gap) = (round(4.0 * s), round(10.0 * s), round(5.0 * s));
        let tw = pad + arrow + gap + w1 + w2 + w3 + pad + round(2.0 * s);
        let tht = th + pad * 2 - round(2.0 * s);
        // Right of the mouse and a little below it, where Windows puts its own.
        let tx = self.hotspot.x + round(14.0 * s);
        let ty = self.hotspot.y + round(2.0 * s);
        let bmp = Bitmap::with_format(self.image.width().max(tx + tw), self.image.height().max(ty + tht), PixelFormat::Format32bppPArgb);
        let bx = Rect::new(tx, ty, tw - 1, tht - 1);
        {
            let mut g = Graphics::from_image(&bmp);
            g.draw_image(&self.image, RectF::new(0.0, 0.0, self.image.width() as f32, self.image.height() as f32));
            g.fill_rect(&SolidBrush::new(Color::WHITE), bx);
            g.draw_rectangle(&crate::gfx::Pen::new(Color::from_rgb(118, 118, 118), 1.0), bx.to_rectf());
            // A small arrow, as Windows draws for a move.
            let (ax, ay) = (tx + pad, ty + tht / 2);
            g.set_smoothing_mode(SmoothingMode::AntiAlias);
            {
                let pen = crate::gfx::Pen::new(Color::from_rgb(40, 40, 40), s.max(1.0));
                let (axf, ayf, arf) = (ax as f32, ay as f32, arrow as f32);
                g.draw_line(&pen, axf, ayf, axf + arf, ayf);
                g.draw_line(&pen, axf + arf - arf * 0.4, ayf - arf * 0.4, axf + arf, ayf);
                g.draw_line(&pen, axf + arf - arf * 0.4, ayf + arf * 0.4, axf + arf, ayf);
            }
            g.set_smoothing_mode(SmoothingMode::None);
            let (x, y) = (ax + arrow + gap, ty + (tht - th) / 2);
            let dark = Color::from_rgb(30, 30, 30);
            let blue = Color::from_rgb(0, 51, 153);
            let at = |px: i32| Rect::from_loc_size(Point::new(px, y), MAX_SIZE);
            // GDI text over the white box: the box is opaque, so the text keeps it whole.
            if w1 > 0 {
                TextRenderer::draw_text_on(&mut g, before, &font, at(x), dark, Some(Color::WHITE), flags);
            }
            if w2 > 0 {
                TextRenderer::draw_text_on(&mut g, name, &font, at(x + w1), blue, Some(Color::WHITE), flags);
            }
            if w3 > 0 {
                TextRenderer::draw_text_on(&mut g, after, &font, at(x + w1 + w2), dark, Some(Color::WHITE), flags);
            }
            g.flush();
        }
        // GDI leaves alpha at zero where it drew: the box is fully opaque, so set it back.
        let whole = Rect::new(bx.x, bx.y, bx.width + 1, bx.height + 1);
        if let Some(data) = bmp.lock_bits(whole, ImageLockMode::ReadWrite, PixelFormat::Format32bppPArgb) {
            for r in 0..data.height() {
                for px in data.row_mut(r).iter_mut() {
                    *px |= 0xFF00_0000;
                }
            }
        }
        bmp
    }

    /// C# `Close()` + `Dispose()`.
    pub fn close(&self) {
        self.base.dispose();
    }
}

/// Splits a tip format at its `{0}`: (text before, text after, whether there was a `{0}`). Without one the whole
/// format is the text and no name is shown.
pub(crate) fn split_tip(format: &str) -> (&str, &str, bool) {
    match format.find("{0}") {
        Some(i) => (&format[..i], &format[i + 3..], true),
        None => (format, "", false),
    }
}

impl Control for DragGhost {
    fn base(&self) -> &ControlBase {
        &self.base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_format_splits_at_the_placeholder() {
        assert_eq!(split_tip("Move to {0}"), ("Move to ", "", true));
        assert_eq!(split_tip("{0} open"), ("", " open", true));
        assert_eq!(split_tip("Copy"), ("Copy", "", false));
        assert_eq!(split_tip("نقل إلى {0} الآن"), ("نقل إلى ", " الآن", true));
    }
}
