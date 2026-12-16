//! `ThemedButton`: a flat button that paints its own text in the app theme.

use crate::forms::{Control, ControlBase, Message, MouseEventArgs, PaintEventArgs};
use crate::gfx::text_renderer::MAX_SIZE;
use crate::gfx::{Color, Graphics, Padding, Pen, Rect, RectF, Size, SmoothingMode, SolidBrush, TextFormatFlags, TextRenderer};
use std::cell::Cell;
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::LRESULT;
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageW, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_XBUTTONDBLCLK, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

/// A flat button that paints its own text. A stock disabled button ignores ForeColor and draws its text in the system
/// grey, which looks black on the dark theme; this one fades to the theme instead.
///
/// C# inherited `Button`: `base.set_is_button(true)` gives Space and Enter (dialog) clicks; `FlatAppearance` is kept as
/// the fields below; AutoSize (GrowOnly) is `preferred_size`.
pub struct ThemedButton {
    pub(crate) base: ControlBase,
    pub(crate) hover: Cell<bool>,
    pub(crate) down: Cell<bool>,
    /// C# `FlatAppearance.BorderColor` (None = ForeColor), `BorderSize`, `MouseOverBackColor`, `MouseDownBackColor`.
    pub(crate) border_color: Cell<Option<Color>>,
    pub(crate) border_size: Cell<i32>,
    pub(crate) mouse_over_back_color: Cell<Option<Color>>,
    pub(crate) mouse_down_back_color: Cell<Option<Color>>,
    /// C# `AutoSize` and `Padding`.
    pub(crate) auto_size: Cell<bool>,
    pub(crate) padding: Cell<Padding>,
}

/// A stock button's `BackColor` (SystemColors.Control) until the theme sets one.
const CONTROL: Color = Color::from_rgb(240, 240, 240);

impl ThemedButton {
    pub fn new() -> Rc<ThemedButton> {
        Rc::new_cyclic(|me: &Weak<ThemedButton>| {
            let base = ControlBase::new(me.clone());
            // A Button: Space and the dialog's Enter click it, a left click focuses it, Tab reaches it.
            base.set_is_button(true);
            base.set_selectable(true);
            base.set_tab_stop(true);
            // C# Button's default size.
            base.set_size(Size::new(75, 23));
            ThemedButton {
                base,
                hover: Cell::new(false),
                down: Cell::new(false),
                border_color: Cell::new(None),
                border_size: Cell::new(1),
                mouse_over_back_color: Cell::new(None),
                mouse_down_back_color: Cell::new(None),
                auto_size: Cell::new(false),
                padding: Cell::new(Padding::EMPTY),
            }
        })
    }
    pub fn set_border_color(&self, c: Option<Color>) {
        self.border_color.set(c);
        self.base.invalidate();
    }
    pub fn set_mouse_over_back_color(&self, c: Option<Color>) {
        self.mouse_over_back_color.set(c);
    }
    /// C# `AutoSize = true`: grows (never shrinks) to the text plus padding and border.
    pub fn set_auto_size(&self, on: bool) {
        self.auto_size.set(on);
    }
    /// The AutoSize size: text size + padding + border, at least the current size (GrowOnly).
    pub fn preferred_size(&self) -> Size {
        // WinForms' flat button layout: the text (TextRenderer with the button's WordBreak | TextBoxControl flags,
        // its usual side padding included) inside the border and 5 px of inner space on every side, plus Padding.
        let text = self.base.text();
        let font = self.base.font();
        let t = TextRenderer::measure_text_with(&text, &font, MAX_SIZE, TextFormatFlags::WORD_BREAK | TextFormatFlags::TEXT_BOX_CONTROL);
        let p = self.padding.get();
        let pref = preferred(t, self.border_size.get(), p);
        let cur = self.base.size();
        Size::new(pref.width.max(cur.width), pref.height.max(cur.height))
    }
    /// The colour the button is filled with now.
    fn back(&self) -> Color {
        self.base.back_color().unwrap_or(CONTROL)
    }
}

/// A flat button's preferred size around a measured text: border and 5 px of inner space on each side, plus Padding.
/// (Measured on .NET 10 with GDI text, as `ApplicationConfiguration.Initialize` sets it: "Save snapshot" in Segoe UI
/// 9.75 pt measures 92 x 17 and a border of 0, 1, 2 gives 102 x 27, 104 x 29, 106 x 31.)
fn preferred(text: Size, border: i32, p: Padding) -> Size {
    let linear = border * 2 + 5 * 2;
    Size::new(text.width + linear + p.horizontal(), text.height + linear + p.vertical())
}

/// C# `ControlPaint.DrawFocusRectangle(g, r, fore, back)`: a dotted 1 px frame, every other pixel (a 2 x 2 checker
/// pattern anchored at the origin) black on light backgrounds, or black and the inverted background on dark ones.
pub(crate) fn draw_focus_rectangle(g: &mut Graphics, r: Rect, _fore: Color, back: Color) {
    let (c1, c2) = if back.brightness() <= 0.5 {
        (Some(Color::BLACK), Color::from_rgb(255 - back.r as i32, 255 - back.g as i32, 255 - back.b as i32))
    } else if back == Color::TRANSPARENT {
        (Some(Color::WHITE), Color::BLACK)
    } else {
        (None, Color::BLACK)
    };
    let r = Rect::new(r.x, r.y, r.width - 1, r.height - 1);
    if r.width < 0 || r.height < 0 {
        return;
    }
    let old = g.smoothing_mode();
    g.set_smoothing_mode(SmoothingMode::None);
    let b1 = c1.map(SolidBrush::new);
    let b2 = SolidBrush::new(c2);
    let dot = |g: &mut Graphics, x: i32, y: i32| {
        // Pixels where x + y is odd take the second colour; the others the first (transparent when None).
        if (x + y) & 1 == 1 {
            g.fill_rect(&b2, Rect::new(x, y, 1, 1));
        } else if let Some(b) = &b1 {
            g.fill_rect(b, Rect::new(x, y, 1, 1));
        }
    };
    for x in r.left()..=r.right() {
        dot(g, x, r.top());
        if r.height > 0 {
            dot(g, x, r.bottom());
        }
    }
    for y in r.top() + 1..r.bottom() {
        dot(g, r.left(), y);
        if r.width > 0 {
            dot(g, r.right(), y);
        }
    }
    g.set_smoothing_mode(old);
}

impl Control for ThemedButton {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    /// WinForms' Button click rules, which differ from a plain Control's: Button turns StandardDoubleClick off, so the
    /// second press of a quick double-click is another click (not a DoubleClick), and `Button.OnMouseUp` clicks only for
    /// the left button. Other buttons still press and release the look (`down`, as the C# OnMouseDown/Up overrides).
    fn wnd_proc(&self, m: &mut Message) -> bool {
        match m.msg {
            WM_LBUTTONDBLCLK => {
                // A plain second press: the default handling then clicks on release.
                unsafe { SendMessageW(m.hwnd, WM_LBUTTONDOWN, Some(m.wparam), Some(m.lparam)) };
                m.result = LRESULT(0);
                true
            }
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDBLCLK | WM_XBUTTONDBLCLK => {
                self.down.set(true);
                self.base.invalidate();
                m.result = LRESULT(matches!(m.msg, WM_XBUTTONDOWN | WM_XBUTTONDBLCLK) as isize);
                true
            }
            WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
                self.down.set(false);
                self.base.invalidate();
                m.result = LRESULT((m.msg == WM_XBUTTONUP) as isize);
                true
            }
            _ => false,
        }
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
    fn on_enabled_changed(&self) {
        self.base.invalidate();
    }
    fn on_text_changed(&self) {
        if self.auto_size.get() {
            let size = self.preferred_size();
            self.base.set_size(size);
        }
        self.base.invalidate();
    }
    fn on_got_focus(&self) {
        self.base.invalidate();
    }
    fn on_lost_focus(&self) {
        self.base.invalidate();
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let g = &mut *e.graphics;
        let enabled = self.base.enabled();
        let back = self.back();
        let bg = if !enabled {
            back
        } else if let (true, Some(c)) = (self.down.get(), self.mouse_down_back_color.get()) {
            c
        } else if let (true, Some(c)) = (self.hover.get(), self.mouse_over_back_color.get()) {
            c
        } else {
            back
        };
        g.clear(bg);
        let fore = self.base.fore_color();
        let (w, h) = (self.base.width(), self.base.height());
        let border = self.border_size.get();
        if border > 0 {
            let pen = Pen::new(self.border_color.get().unwrap_or(fore), border as f32);
            g.draw_rectangle(&pen, RectF::new(0.0, 0.0, (w - 1) as f32, (h - 1) as f32));
        }
        // Disabled: the text colour pulled most of the way to the background.
        let fg = if enabled { fore } else { ThemedButton::blend(fore, bg, 0.55) };
        let rtl = self.base.right_to_left();
        let mut flags = TextFormatFlags::HORIZONTAL_CENTER
            | TextFormatFlags::VERTICAL_CENTER
            | TextFormatFlags::SINGLE_LINE
            | TextFormatFlags::END_ELLIPSIS;
        if rtl {
            flags |= TextFormatFlags::RIGHT_TO_LEFT;
        }
        let text = self.base.text();
        let font = self.base.font();
        let text_rect = self.base.client_rectangle();
        TextRenderer::draw_text_on(g, &text, &font, text_rect, fg, None, flags);
        if self.base.focused() && self.base.show_focus_cues() {
            draw_focus_rectangle(g, self.base.client_rectangle().inflate(-3, -3), fg, bg);
        }
    }
}

impl ThemedButton {
    /// Per-channel blend from `a` toward `b` (alpha 255), as C# `Blend`.
    pub(crate) fn blend(a: Color, b: Color, t: f32) -> Color {
        Color::from_rgb(
            (a.r as f32 + (b.r as f32 - a.r as f32) * t) as i32,
            (a.g as f32 + (b.g as f32 - a.g as f32) * t) as i32,
            (a.b as f32 + (b.b as f32 - a.b as f32) * t) as i32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_truncates_like_the_csharp() {
        let a = Color::from_rgb(255, 255, 255);
        let b = Color::from_rgb(76, 96, 226);
        assert_eq!(ThemedButton::blend(a, b, 0.55), Color::from_rgb(156, 167, 239));
        assert_eq!(ThemedButton::blend(a, b, 0.0), a);
    }

    #[test]
    fn preferred_size_wraps_the_text_in_border_and_padding() {
        assert_eq!(preferred(Size::new(92, 17), 0, Padding::EMPTY), Size::new(102, 27));
        assert_eq!(preferred(Size::new(92, 17), 1, Padding::EMPTY), Size::new(104, 29));
        assert_eq!(preferred(Size::new(92, 17), 2, Padding::EMPTY), Size::new(106, 31));
        assert_eq!(preferred(Size::new(92, 17), 1, Padding::new(22, 0, 0, 0)), Size::new(126, 29));
    }
}
