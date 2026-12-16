//! `Segmented`: pill options side by side, one selected.

use crate::forms::{Control, ControlBase, Cursor, Event, MouseEventArgs, PaintEventArgs};
use crate::gfx::{Color, FontStyle, Pen, Rect, RectF, SmoothingMode, SolidBrush, TextFormatFlags, TextRenderer};
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use std::cell::Cell;
use std::rc::{Rc, Weak};

/// Two or more pill options side by side; one is selected.
pub struct Segmented {
    pub(crate) base: ControlBase,
    pub(crate) options: Vec<String>,
    pub(crate) selected: Cell<i32>,
    pub(crate) hover: Cell<i32>,
    pub(crate) theme: Cell<Theme>,
    /// C# `SelectedChanged`.
    pub selected_changed: Event<()>,
}

impl Segmented {
    /// Height 34, hand cursor.
    pub fn new(options: &[&str]) -> Rc<Segmented> {
        Rc::new_cyclic(|me: &Weak<Segmented>| {
            let base = ControlBase::new(me.clone());
            base.set_height(34);
            base.set_cursor(Cursor::Hand);
            // A WinForms Control is Selectable with TabStop on by default: Tab stops here (no key handling, as C#).
            base.set_tab_stop(true);
            Segmented {
                base,
                options: options.iter().map(|o| o.to_string()).collect(),
                selected: Cell::new(0),
                hover: Cell::new(-1),
                theme: Cell::new(Theme::current()),
                selected_changed: Event::new(),
            }
        })
    }
    pub fn selected(&self) -> i32 {
        self.selected.get()
    }
    /// Sets the selection, repaints and raises `selected_changed` when it changed (no range check, as C#).
    pub fn set_selected(&self, i: i32) {
        if self.selected.get() == i {
            return;
        }
        self.selected.set(i);
        self.base.invalidate();
        self.selected_changed.fire();
    }
    pub fn set_theme(&self, t: Theme) {
        self.theme.set(t);
    }
    /// Option `i`'s pill (3 px insets, unscaled; mirrored in RTL).
    pub(crate) fn seg(&self, i: i32) -> Rect {
        seg_rect(self.base.width(), self.base.height(), self.options.len() as i32, i, self.base.right_to_left())
    }
    fn hit(&self, e: &MouseEventArgs) -> i32 {
        (0..self.options.len() as i32).find(|&i| self.seg(i).contains(e.location())).unwrap_or(-1)
    }
}

/// C# `Seg(i)` for a control `w` x `h` with `n` options.
fn seg_rect(w: i32, h: i32, n: i32, i: i32, rtl: bool) -> Rect {
    let sw = (w - 6) / n;
    let idx = if rtl { n - 1 - i } else { i };
    Rect::new(3 + idx * sw, 3, sw, h - 6)
}

impl Control for Segmented {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_mouse_move(&self, e: &MouseEventArgs) {
        let h = self.hit(e);
        if h != self.hover.get() {
            self.hover.set(h);
            self.base.invalidate();
        }
    }
    fn on_mouse_leave(&self) {
        self.hover.set(-1);
        self.base.invalidate();
    }
    fn on_mouse_click(&self, e: &MouseEventArgs) {
        for i in 0..self.options.len() as i32 {
            if self.seg(i).contains(e.location()) {
                self.set_selected(i);
            }
        }
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.clear(self.base.backdrop(t.surface()));
        let s = self.base.scale();
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        {
            let p = Art::round_rect(RectF::new(0.5, 0.5, w - 1.0, h - 1.0), 8.0 * s);
            g.fill_path(&SolidBrush::new(t.input()), &p);
            g.draw_path(&Pen::new(t.border(), 1.0), &p);
        }
        let rtl = self.base.right_to_left();
        let font = self.base.font();
        let (selected, hover) = (self.selected.get(), self.hover.get());
        for (i, option) in self.options.iter().enumerate() {
            let i = i as i32;
            let r = self.seg(i);
            if i == selected || i == hover {
                let p = Art::round_rect(r.to_rectf(), 6.0 * s);
                let c = if i == selected { t.accent_fill() } else { Color::with_alpha(if t.dark { 30 } else { 18 }, t.text()) };
                g.fill_path(&SolidBrush::new(c), &p);
            }
            let mut flags = TextFormatFlags::HORIZONTAL_CENTER | TextFormatFlags::VERTICAL_CENTER | TextFormatFlags::END_ELLIPSIS;
            if rtl {
                flags |= TextFormatFlags::RIGHT_TO_LEFT;
            }
            let f = font.with_style(if i == selected { FontStyle::BOLD } else { FontStyle::REGULAR });
            let fore = if i == selected { Color::WHITE } else { t.text() };
            TextRenderer::draw_text_on(g, option, &f, r, fore, None, flags);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pills_split_the_inner_width_and_mirror_in_rtl() {
        // 260 wide, 3 options: (260 - 6) / 3 = 84 each, 3 px insets.
        assert_eq!(seg_rect(260, 34, 3, 0, false), Rect::new(3, 3, 84, 28));
        assert_eq!(seg_rect(260, 34, 3, 2, false), Rect::new(171, 3, 84, 28));
        assert_eq!(seg_rect(260, 34, 3, 0, true), Rect::new(171, 3, 84, 28));
        assert_eq!(seg_rect(260, 34, 3, 1, true), Rect::new(87, 3, 84, 28));
    }
}
