//! `ThemedNumber`: a number box drawn in the app theme.

use crate::forms::{Control, ControlBase, Cursor, Event, HorizontalAlignment, Keys, MouseButtons, MouseEventArgs, PaintEventArgs, TextBox};
use crate::gfx::{Color, Font, FontStyle, Pen, Rect, RectF, Size, SmoothingMode, SolidBrush, TextFormatFlags, TextRenderer};
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use std::cell::Cell;
use std::rc::{Rc, Weak};
use windows::Win32::UI::WindowsAndMessaging::{WS_CLIPCHILDREN, WS_EX_CONTROLPARENT};

/// Number box drawn in the app theme: [-] value [+], typing, arrow keys and mouse wheel.
///
/// C# kept a `decimal`; every use has `DecimalPlaces = 0`, so values are whole numbers held in an `f64` (rounding with
/// `round_ties_even`, as `Math.Round(decimal)`).
pub struct ThemedNumber {
    pub(crate) me: Weak<ThemedNumber>,
    pub(crate) base: ControlBase,
    /// The borderless centred EDIT inside.
    pub(crate) text: Rc<TextBox>,
    pub(crate) value: Cell<f64>,
    pub(crate) r_minus: Cell<Rect>,
    pub(crate) r_plus: Cell<Rect>,
    /// -1 over minus, 1 over plus, 0 elsewhere.
    pub(crate) hot: Cell<i32>,
    pub(crate) theme: Cell<Theme>,
    pub(crate) minimum: Cell<f64>,
    pub(crate) maximum: Cell<f64>,
    pub(crate) decimal_places: Cell<i32>,
    pub(crate) increment: Cell<f64>,
    /// C# `ValueChanged`.
    pub value_changed: Event<()>,
}

impl ThemedNumber {
    /// 130 x 30; the text box commits on leave and Enter, steps on Up/Down and the wheel.
    pub fn new() -> Rc<ThemedNumber> {
        let n = Rc::new_cyclic(|me: &Weak<ThemedNumber>| {
            let base = ControlBase::new(me.clone());
            // A container: Tab walks into the text box, and painting leaves it alone.
            base.set_create_params(|p| {
                p.style |= WS_CLIPCHILDREN;
                p.ex_style |= WS_EX_CONTROLPARENT;
            });
            base.set_resize_redraw(true);
            base.set_size(Size::new(130, 30));
            ThemedNumber {
                me: me.clone(),
                base,
                text: TextBox::new(false, HorizontalAlignment::Center),
                value: Cell::new(0.0),
                r_minus: Cell::new(Rect::EMPTY),
                r_plus: Cell::new(Rect::EMPTY),
                hot: Cell::new(0),
                theme: Cell::new(Theme::current()),
                minimum: Cell::new(0.0),
                maximum: Cell::new(100.0),
                decimal_places: Cell::new(0),
                increment: Cell::new(1.0),
                value_changed: Event::new(),
            }
        });
        n.base.add_child(&n.text.as_control());
        let tb = n.text.base();
        let me = n.me.clone();
        tb.lost_focus.add(move |_| {
            if let Some(n) = me.upgrade() {
                n.commit();
                n.base.invalidate();
            }
        });
        let me = n.me.clone();
        tb.key_down.add(move |e| {
            let Some(n) = me.upgrade() else { return };
            let k = e.key_code();
            if k == Keys::Enter {
                n.commit();
                e.suppress();
            } else if k == Keys::Up {
                n.step(1);
                e.suppress();
            } else if k == Keys::Down {
                n.step(-1);
                e.suppress();
            }
        });
        let me = n.me.clone();
        tb.mouse_wheel.add(move |e| {
            if let Some(n) = me.upgrade() {
                n.step(if e.delta > 0 { 1 } else { -1 });
            }
            // The C# let the wheel go on to this control too (the EDIT passes it to its parent), which stepped a
            // second time: step once.
            e.handled.set(true);
        });
        let me = n.me.clone();
        tb.got_focus.add(move |_| {
            if let Some(n) = me.upgrade() {
                n.base.invalidate();
            }
        });
        n.text.base().set_text("0");
        n
    }
    pub fn value(&self) -> f64 {
        self.value.get()
    }
    /// Clamped to min..max and rounded; updates the text; raises `value_changed` when it changed.
    pub fn set_value(&self, v: f64) {
        let dp = self.decimal_places.get();
        let v = clamp_round(v, self.minimum.get(), self.maximum.get(), dp);
        let changed = v != self.value.get();
        self.value.set(v);
        self.text.base().set_text(&format_fixed(v, dp));
        if changed {
            self.value_changed.fire();
        }
    }
    pub fn set_minimum(&self, v: f64) {
        self.minimum.set(v);
    }
    pub fn set_maximum(&self, v: f64) {
        self.maximum.set(v);
    }
    pub fn set_decimal_places(&self, n: i32) {
        self.decimal_places.set(n);
    }
    pub fn set_increment(&self, v: f64) {
        self.increment.set(v);
    }
    pub fn set_theme(&self, t: Theme) {
        self.theme.set(t);
    }
    /// Parses the typed text (invariant culture); a bad entry restores the current value.
    pub(crate) fn commit(&self) {
        let typed = self.text.base().text();
        match parse_number(typed.trim()) {
            Some(v) => self.set_value(v),
            // restore the last good value
            None => self.set_value(self.value.get()),
        }
    }
    /// Commit, then add `dir` x `increment`.
    pub(crate) fn step(&self, dir: i32) {
        self.commit();
        self.set_value(self.value.get() + dir as f64 * self.increment.get());
    }
    /// Text box colours: Input background, Text (or Dim when disabled).
    pub(crate) fn apply_colors(&self) {
        let t = self.theme.get();
        let tb = self.text.base();
        // Only on a change, as WinForms' BackColor/ForeColor setters (this runs from on_paint).
        if tb.back_color() != Some(t.input()) {
            tb.set_back_color(Some(t.input()));
        }
        let fore = if self.base.enabled() { t.text() } else { t.dim() };
        if tb.fore_color() != fore {
            tb.set_fore_color(Some(fore));
        }
    }
}

/// C# `Math.Round(Math.Clamp(value, Minimum, Maximum), DecimalPlaces)` (banker's rounding).
fn clamp_round(v: f64, min: f64, max: f64, dp: i32) -> f64 {
    let v = v.max(min).min(max);
    let k = 10f64.powi(dp.max(0));
    let r = (v * k).round_ties_even() / k;
    // A decimal has no negative zero to show.
    if r == 0.0 { 0.0 } else { r }
}

/// C# `v.ToString("F" + dp, CultureInfo.InvariantCulture)`.
fn format_fixed(v: f64, dp: i32) -> String {
    format!("{:.*}", dp.max(0) as usize, v)
}

/// C# `decimal.TryParse(s, NumberStyles.Number, CultureInfo.InvariantCulture)`: optional white space around, one sign
/// in front or behind (`-5`, `+5`, `5-`), digits with `,` group separators after the first digit, an optional `.`
/// and fraction. No exponent, no parentheses, no currency. Values past decimal's range fail.
pub(crate) fn parse_number(s: &str) -> Option<f64> {
    let is_white = |c: char| matches!(c, '\u{9}'..='\u{D}' | ' ');
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() && is_white(chars[i]) {
        i += 1;
    }
    let mut negative = false;
    let mut signed = false;
    if i < chars.len() && (chars[i] == '-' || chars[i] == '+') {
        negative = chars[i] == '-';
        signed = true;
        i += 1;
    }
    let mut digits = String::new();
    let mut any_digit = false;
    let mut decimal = false;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            digits.push(c);
            any_digit = true;
        } else if c == ',' && any_digit && !decimal {
            // group separator: ignored
        } else if c == '.' && !decimal {
            decimal = true;
            digits.push('.');
        } else {
            break;
        }
        i += 1;
    }
    if !any_digit {
        return None;
    }
    // Trailing white space and, without a leading one, a trailing sign.
    while i < chars.len() {
        let c = chars[i];
        if is_white(c) {
        } else if !signed && (c == '-' || c == '+') {
            negative = c == '-';
            signed = true;
        } else {
            return None;
        }
        i += 1;
    }
    let v: f64 = digits.parse().ok()?;
    // decimal.MaxValue
    if v >= 79_228_162_514_264_337_593_543_950_335.0 {
        return None;
    }
    Some(if negative { -v } else { v })
}

impl Control for ThemedNumber {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_mouse_wheel(&self, e: &MouseEventArgs) {
        self.step(if e.delta > 0 { 1 } else { -1 });
    }
    fn on_layout(&self) {
        let (w, h) = (self.base.width(), self.base.height());
        let b = h;
        self.r_minus.set(Rect::new(0, 0, b, h));
        self.r_plus.set(Rect::new(w - b, 0, b, h));
        let spec = self.base.font_spec();
        if self.text.base().font_spec() != spec {
            self.text.set_font(spec);
        }
        let ph = self.text.preferred_height();
        self.text.base().set_bounds(Rect::new(b + 2, (h - ph) / 2 + 1, (w - 2 * b - 4).max(10), ph));
        self.apply_colors();
    }
    fn on_enabled_changed(&self) {
        self.text.base().set_enabled(self.base.enabled());
        self.apply_colors();
        self.base.invalidate();
    }
    fn on_mouse_move(&self, e: &MouseEventArgs) {
        let p = e.location();
        let h = if self.r_minus.get().contains(p) {
            -1
        } else if self.r_plus.get().contains(p) {
            1
        } else {
            0
        };
        self.base.set_cursor(if h != 0 { Cursor::Hand } else { Cursor::Default });
        if h != self.hot.get() {
            self.hot.set(h);
            self.base.invalidate();
        }
    }
    fn on_mouse_leave(&self) {
        self.hot.set(0);
        self.base.invalidate();
    }
    fn on_mouse_down(&self, e: &MouseEventArgs) {
        if !self.base.enabled() || e.button != MouseButtons::LEFT {
            return;
        }
        let p = e.location();
        if self.r_minus.get().contains(p) {
            self.step(-1);
        } else if self.r_plus.get().contains(p) {
            self.step(1);
        } else {
            self.text.base().focus();
        }
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.clear(self.base.backdrop(t.surface()));
        self.apply_colors();
        let s = self.base.scale();
        let (w, h) = (self.base.width(), self.base.height());
        let focused = self.text.base().focused();
        {
            let p = Art::round_rect(RectF::new(0.5, 0.5, (w - 1) as f32, (h - 1) as f32), 6.0 * s);
            g.fill_path(&SolidBrush::new(t.input()), &p);
            let pen = if focused { Pen::new(t.accent(), 1.4 * s) } else { Pen::new(t.border(), 1.0) };
            g.draw_path(&pen, &p);
        }
        let f = Font::from_points(Art::icon_font_name(), 8.0, FontStyle::REGULAR, self.base.device_dpi());
        let enabled = self.base.enabled();
        let c = if enabled { t.text() } else { t.dim() };
        for (r, glyph, id) in [(self.r_minus.get(), "\u{E738}", -1), (self.r_plus.get(), "\u{E710}", 1)] {
            if self.hot.get() == id && enabled {
                let k = (3.0 * s) as i32;
                let hp = Art::round_rect(r.inflate(-k, -k).to_rectf(), 4.0 * s);
                g.fill_path(&SolidBrush::new(Color::with_alpha(if t.dark { 36 } else { 20 }, t.accent())), &hp);
            }
            TextRenderer::draw_text_on(g, glyph, &f, r, c, None, TextFormatFlags::HORIZONTAL_CENTER | TextFormatFlags::VERTICAL_CENTER);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_like_decimal_try_parse_with_number_style() {
        assert_eq!(parse_number("50"), Some(50.0));
        assert_eq!(parse_number("  7 "), Some(7.0));
        assert_eq!(parse_number("-5"), Some(-5.0));
        assert_eq!(parse_number("+5"), Some(5.0));
        assert_eq!(parse_number("5-"), Some(-5.0));
        assert_eq!(parse_number("1,000"), Some(1000.0));
        assert_eq!(parse_number("2.5"), Some(2.5));
        assert_eq!(parse_number(".5"), Some(0.5));
        assert_eq!(parse_number("5."), Some(5.0));
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("."), None);
        assert_eq!(parse_number(",5"), None);
        assert_eq!(parse_number("-5-"), None);
        assert_eq!(parse_number("- 5"), None);
        assert_eq!(parse_number("1e3"), None);
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number("1.000,5"), None);
    }

    #[test]
    fn values_clamp_round_and_format() {
        assert_eq!(clamp_round(150.0, 0.0, 100.0, 0), 100.0);
        assert_eq!(clamp_round(-3.0, 1.0, 3.0, 0), 1.0);
        assert_eq!(clamp_round(2.5, 0.0, 100.0, 0), 2.0);
        assert_eq!(clamp_round(3.5, 0.0, 100.0, 0), 4.0);
        assert_eq!(clamp_round(-0.4, -5.0, 5.0, 0), 0.0);
        assert_eq!(format_fixed(clamp_round(-0.4, -5.0, 5.0, 0), 0), "0");
        assert_eq!(format_fixed(45.0, 0), "45");
        assert_eq!(format_fixed(1.5, 1), "1.5");
    }
}
