//! `IconButton`: a flat button with an icon-font glyph and its text.

use crate::forms::{Control, ControlBase, Cursor, FontSpec, MouseEventArgs, PaintEventArgs};
use crate::gfx::{Color, Font, FontStyle, Pen, Rect, RectF, Size, SmoothingMode, SolidBrush, TextFormatFlags, TextRenderer};
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Flat button with an icon-font glyph and text centred together as one group.
pub struct IconButton {
    pub(crate) base: ControlBase,
    pub(crate) hover: Cell<bool>,
    pub(crate) down: Cell<bool>,
    pub(crate) glyph: RefCell<String>,
    pub(crate) theme: Cell<Theme>,
}

impl IconButton {
    /// Hand cursor, Segoe UI 9 pt, resize redraw.
    pub fn new() -> Rc<IconButton> {
        Rc::new_cyclic(|me: &Weak<IconButton>| {
            let base = ControlBase::new(me.clone());
            base.set_resize_redraw(true);
            base.set_cursor(Cursor::Hand);
            base.set_font(Some(FontSpec::points("Segoe UI", 9.0)));
            // A WinForms Control is Selectable with TabStop on by default: Tab stops here (no key handling, as C#).
            base.set_tab_stop(true);
            IconButton {
                base,
                hover: Cell::new(false),
                down: Cell::new(false),
                glyph: RefCell::new(String::new()),
                theme: Cell::new(Theme::current()),
            }
        })
    }
    pub fn set_glyph(&self, g: &str) {
        *self.glyph.borrow_mut() = g.to_string();
        self.base.invalidate();
    }
    pub fn set_theme(&self, t: Theme) {
        self.theme.set(t);
    }
}

/// Where the glyph and the text go when the group (`icon_w` + gap + `text_w`) is centred in `width`:
/// (icon x, text x). In RTL the text comes first.
fn group_x(width: i32, icon_w: i32, gap: i32, text_w: i32, rtl: bool) -> (i32, i32) {
    let total = icon_w + gap + text_w;
    let x = (width - total) / 2;
    let icon_x = if rtl { x + text_w + gap } else { x };
    let text_x = if rtl { x } else { x + icon_w + gap };
    (icon_x, text_x)
}

impl Control for IconButton {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_mouse_enter(&self) {
        self.hover.set(true);
        self.base.invalidate();
    }
    fn on_mouse_leave(&self) {
        self.hover.set(false);
        self.down.set(false);
        self.base.invalidate();
    }
    fn on_mouse_down(&self, _e: &MouseEventArgs) {
        self.down.set(true);
        self.base.invalidate();
    }
    fn on_mouse_up(&self, _e: &MouseEventArgs) {
        self.down.set(false);
        self.base.invalidate();
    }
    fn on_text_changed(&self) {
        self.base.invalidate();
    }
    fn on_enabled_changed(&self) {
        self.base.invalidate();
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.clear(self.base.backdrop(t.window()));
        let s = self.base.scale();
        let (hover, down) = (self.hover.get(), self.down.get());
        let bg = if t.dark {
            if down {
                Color::from_rgb(40, 43, 43)
            } else if hover {
                Color::from_rgb(58, 62, 62)
            } else {
                Color::from_rgb(46, 49, 49)
            }
        } else if down {
            Color::from_rgb(232, 235, 234)
        } else if hover {
            Color::from_rgb(242, 245, 244)
        } else {
            Color::WHITE
        };
        let mut fg = t.text();
        if !self.base.enabled() {
            fg = Color::with_alpha(120, fg);
        }
        let (w, h) = (self.base.width(), self.base.height());
        {
            let p = Art::round_rect(RectF::new(0.5, 0.5, (w - 1) as f32, (h - 1) as f32), 6.0 * s);
            g.fill_path(&SolidBrush::new(bg), &p);
            g.draw_path(&Pen::new(t.border(), 1.0), &p);
        }

        let rtl = self.base.right_to_left();
        let font = self.base.font();
        let f_icon = Font::from_points(Art::icon_font_name(), font.size_in_points() + 1.5, FontStyle::REGULAR, self.base.device_dpi());
        let mut flags = TextFormatFlags::NO_PADDING | TextFormatFlags::SINGLE_LINE;
        if rtl {
            flags |= TextFormatFlags::RIGHT_TO_LEFT;
        }
        let glyph = self.glyph.borrow().clone();
        let text = self.base.text();
        let it = if glyph.is_empty() {
            Size::EMPTY
        } else {
            TextRenderer::measure_text_with(&glyph, &f_icon, Size::EMPTY, TextFormatFlags::NO_PADDING)
        };
        let tt = TextRenderer::measure_text_with(&text, &font, Size::EMPTY, flags);
        let gap = if glyph.is_empty() { 0 } else { (8.0 * s) as i32 };
        let (icon_x, text_x) = group_x(w, it.width, gap, tt.width, rtl);
        if !glyph.is_empty() {
            TextRenderer::draw_text_on(
                g,
                &glyph,
                &f_icon,
                Rect::new(icon_x, 0, it.width, h),
                fg,
                None,
                TextFormatFlags::NO_PADDING | TextFormatFlags::VERTICAL_CENTER | TextFormatFlags::HORIZONTAL_CENTER,
            );
        }
        TextRenderer::draw_text_on(
            g,
            &text,
            &font,
            Rect::new(text_x, 0, tt.width + 2, h),
            fg,
            None,
            flags | TextFormatFlags::VERTICAL_CENTER,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_and_text_centre_as_one_group() {
        // 150 wide, 16 px glyph, 8 px gap, 70 px text: the group is 94 wide, starting at 28.
        assert_eq!(group_x(150, 16, 8, 70, false), (28, 52));
        // RTL: the text first, the glyph after it.
        assert_eq!(group_x(150, 16, 8, 70, true), (106, 28));
        // No glyph: no gap either.
        assert_eq!(group_x(150, 0, 0, 70, false), (40, 40));
    }
}
