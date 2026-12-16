//! `SwatchPicker`: a row of colour circles and a "+" for any colour.

use crate::forms::dialogs;
use crate::forms::{Control, ControlBase, Cursor, Event, MouseEventArgs, PaintEventArgs};
use crate::gfx::{Color, Pen, Rect, Size, SmoothingMode, SolidBrush};
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use shelves_core::model::Colors;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor};

/// A row of colour circles: the theme's own colour first, then the presets, then a "+" that opens a colour dialog.
/// `value` is "" for the theme's colour or "#RRGGBB".
pub struct SwatchPicker {
    pub(crate) base: ControlBase,
    pub(crate) value: RefCell<String>,
    pub(crate) hover: Cell<i32>,
    pub(crate) theme: Cell<Theme>,
    /// C# `ValueChanged` (raised by clicks, even when unchanged; not by `set_value`).
    pub value_changed: Event<()>,
}

impl SwatchPicker {
    /// Hand cursor, size (count x 26) x 26 logical pixels. C# relied on WinForms painting the parent under a
    /// transparent BackColor; here paint the backdrop colour first.
    pub fn new() -> Rc<SwatchPicker> {
        Rc::new_cyclic(|me: &Weak<SwatchPicker>| {
            let base = ControlBase::new(me.clone());
            base.set_cursor(Cursor::Hand);
            base.set_size(Size::new(SwatchPicker::count() * 26, 26));
            // A WinForms Control is Selectable with TabStop on by default: Tab stops here (no key handling, as C#).
            base.set_tab_stop(true);
            SwatchPicker {
                base,
                value: RefCell::new(String::new()),
                hover: Cell::new(-1),
                theme: Cell::new(Theme::current()),
                value_changed: Event::new(),
            }
        })
    }
    pub fn value(&self) -> String {
        self.value.borrow().clone()
    }
    /// Normalises (`Colors::normalize`) and repaints; no event.
    pub fn set_value(&self, v: &str) {
        *self.value.borrow_mut() = Colors::normalize(Some(v));
        self.base.invalidate();
    }
    pub fn set_theme(&self, t: Theme) {
        self.theme.set(t);
    }
    /// Presets + the theme colour + "+".
    pub fn count() -> i32 {
        shelves_core::model::Colors::PRESETS.len() as i32 + 2
    }
    /// The control's DPI scale.
    pub(crate) fn s(&self) -> f32 {
        self.base.scale()
    }
    /// Cell `i`'s circle (mirrored in RTL).
    pub(crate) fn cell(&self, i: i32) -> Rect {
        cell_rect(self.base.width(), self.base.height(), self.s(), i, self.base.right_to_left())
    }
    /// The colour of cell `i`: None for the theme's own and for the "+" cell.
    pub(crate) fn hex_at(i: i32) -> Option<&'static str> {
        if i == 0 || i == SwatchPicker::count() - 1 {
            return None;
        }
        Colors::PRESETS.get((i - 1) as usize).map(|p| p.hex)
    }
}

/// C# `Cell(i)`: a `20 S` circle centred in a `26 S` step, laid out from the right in RTL.
fn cell_rect(width: i32, height: i32, s: f32, i: i32, rtl: bool) -> Rect {
    let d = (20.0 * s) as i32;
    let step = (26.0 * s) as i32;
    let x = if rtl { width - (i + 1) * step + (step - d) / 2 } else { i * step + (step - d) / 2 };
    Rect::new(x, (height - d) / 2, d, d)
}

/// C# `Selected` for a value.
fn selected_cell(value: &str) -> i32 {
    if value.is_empty() {
        return 0;
    }
    match Colors::PRESETS.iter().position(|p| p.hex == value) {
        Some(k) => k as i32 + 1,
        None => SwatchPicker::count() - 1,
    }
}

fn rgb((r, g, b): (i32, i32, i32)) -> Color {
    Color::from_rgb(r, g, b)
}

impl Control for SwatchPicker {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_mouse_move(&self, e: &MouseEventArgs) {
        let h = (0..SwatchPicker::count()).find(|&i| self.cell(i).contains(e.location())).unwrap_or(-1);
        if h != self.hover.get() {
            self.hover.set(h);
            self.base.invalidate();
        }
    }
    fn on_mouse_leave(&self) {
        self.hover.set(-1);
        self.base.invalidate();
    }
    /// The "+" opens the colour dialog (`forms::dialogs::choose_color`, modal); others pick their colour.
    fn on_mouse_click(&self, e: &MouseEventArgs) {
        let count = SwatchPicker::count();
        for i in 0..count {
            if !self.cell(i).contains(e.location()) {
                continue;
            }
            if i == count - 1 {
                let current = self.value();
                let initial = Colors::parse(Some(&current)).map(rgb);
                // C# ShowDialog(FindForm()): the window this control sits in owns the dialog.
                let h = self.base.handle();
                let owner = if h.is_invalid() { None } else { Some(unsafe { GetAncestor(h, GA_ROOT) }) };
                // Modal: nothing borrowed while it runs.
                let Some(c) = dialogs::choose_color(owner, initial, true, true) else { return };
                *self.value.borrow_mut() = Colors::to_hex(c.r as i32, c.g as i32, c.b as i32);
            } else {
                *self.value.borrow_mut() = SwatchPicker::hex_at(i).unwrap_or("").to_string();
            }
            self.base.invalidate();
            self.value_changed.fire();
            return;
        }
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        // C# relied on a transparent BackColor (WinForms painted the parent underneath).
        g.clear(self.base.backdrop(t.surface()));
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        let s = self.s();
        let count = SwatchPicker::count();
        let value = self.value();
        let sel = selected_cell(&value);
        let hover = self.hover.get();
        for i in 0..count {
            let r = self.cell(i);
            let rf = r.to_rectf();
            let fill = if i == 0 {
                t.window()
            } else if i == count - 1 {
                match Colors::parse(Some(&value)) {
                    Some(c) if sel == count - 1 => rgb(c),
                    _ => t.input(),
                }
            } else {
                Colors::parse(SwatchPicker::hex_at(i)).map(rgb).unwrap_or(t.window())
            };
            g.fill_ellipse(&SolidBrush::new(fill), rf);
            g.draw_ellipse(&Pen::new(Color::with_alpha(90, t.text()), 1.0), rf);
            if i == 0 {
                // The theme's own colour: half dark, half light.
                let half = if t.dark { Color::from_rgb(243, 245, 244) } else { Color::from_rgb(30, 32, 32) };
                g.fill_pie(&SolidBrush::new(half), rf, -45.0, 180.0);
            }
            if i == count - 1 && sel != count - 1 {
                Art::glyph_centered(g, Art::ICON_ADD, 10.0 * s, rf, t.dim());
            }
            if i == sel || i == hover {
                let ring = r.inflate((3.0 * s) as i32, (3.0 * s) as i32);
                let pen = if i == sel { Pen::new(t.accent(), 2.0 * s) } else { Pen::new(Color::with_alpha(120, t.text()), 1.0) };
                g.draw_ellipse(&pen, ring.to_rectf());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_step_26_and_mirror_in_rtl() {
        assert_eq!(SwatchPicker::count(), 11);
        assert_eq!(cell_rect(286, 26, 1.0, 0, false), Rect::new(3, 3, 20, 20));
        assert_eq!(cell_rect(286, 26, 1.0, 10, false), Rect::new(263, 3, 20, 20));
        assert_eq!(cell_rect(286, 26, 1.0, 0, true), Rect::new(263, 3, 20, 20));
        // 150%: 30 px circles in 39 px steps.
        assert_eq!(cell_rect(429, 39, 1.5, 1, false), Rect::new(43, 4, 30, 30));
    }

    #[test]
    fn selection_follows_the_value() {
        assert_eq!(selected_cell(""), 0);
        assert_eq!(selected_cell("#2E3648"), 1);
        assert_eq!(selected_cell("#0B0B0D"), 9);
        assert_eq!(selected_cell("#123456"), 10);
        assert_eq!(SwatchPicker::hex_at(0), None);
        assert_eq!(SwatchPicker::hex_at(1), Some("#2E3648"));
        assert_eq!(SwatchPicker::hex_at(10), None);
    }
}
