//! `ToggleSwitch`: an on/off switch in the Windows 11 style.

use crate::forms::{Control, ControlBase, Cursor, Event, KeyEventArgs, Keys, MouseEventArgs, PaintEventArgs};
use crate::gfx::{Color, DashStyle, Pen, RectF, Size, SmoothingMode, SolidBrush};
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use std::cell::Cell;
use std::rc::{Rc, Weak};

/// On/off switch in the Windows 11 style.
pub struct ToggleSwitch {
    pub(crate) base: ControlBase,
    pub(crate) on: Cell<bool>,
    pub(crate) hover: Cell<bool>,
    pub(crate) theme: Cell<Theme>,
    /// C# `CheckedChanged`.
    pub checked_changed: Event<()>,
}

impl ToggleSwitch {
    /// 44 x 22, hand cursor, tab stop.
    pub fn new() -> Rc<ToggleSwitch> {
        Rc::new_cyclic(|me: &Weak<ToggleSwitch>| {
            let base = ControlBase::new(me.clone());
            // C# SetStyle(... | Selectable) without UserMouse: a press does not focus it (WinForms focuses on the press
            // only for UserMouse controls); OnClick calls Focus() itself.
            base.set_size(Size::new(44, 22));
            base.set_cursor(Cursor::Hand);
            base.set_tab_stop(true);
            ToggleSwitch {
                base,
                on: Cell::new(false),
                hover: Cell::new(false),
                theme: Cell::new(Theme::current()),
                checked_changed: Event::new(),
            }
        })
    }
    pub fn checked(&self) -> bool {
        self.on.get()
    }
    /// Sets the state, repaints and raises `checked_changed` when it changed.
    pub fn set_checked(&self, on: bool) {
        if self.on.get() == on {
            return;
        }
        self.on.set(on);
        self.base.invalidate();
        self.checked_changed.fire();
    }
    pub fn set_theme(&self, t: Theme) {
        self.theme.set(t);
    }
}

impl Control for ToggleSwitch {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    /// Any mouse button (single clicks only, as WinForms): focus, toggle.
    fn on_click(&self, _e: &MouseEventArgs) {
        self.base.focus();
        self.set_checked(!self.checked());
    }
    fn on_key_down(&self, e: &KeyEventArgs) {
        if e.key_code() == Keys::Space {
            self.set_checked(!self.checked());
        }
    }
    fn on_mouse_enter(&self) {
        self.hover.set(true);
        self.base.invalidate();
    }
    fn on_mouse_leave(&self) {
        self.hover.set(false);
        self.base.invalidate();
    }
    fn on_enabled_changed(&self) {
        self.base.invalidate();
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.clear(self.base.backdrop(t.surface()));
        let s = self.base.scale();
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let track = RectF::new(1.0, (h - 20.0 * s) / 2.0, w - 3.0, 20.0 * s);
        let on = self.on.get();
        let alpha = if self.base.enabled() { 255 } else { 110 };
        {
            let p = Art::round_rect(track, track.height / 2.0);
            if on {
                let c = if self.hover.get() { t.accent() } else { t.accent_fill() };
                g.fill_path(&SolidBrush::new(Color::with_alpha(alpha, c)), &p);
            } else {
                g.draw_path(&Pen::new(Color::with_alpha(alpha, t.dim()), 1.2 * s), &p);
            }
        }
        let k = if on { 14.0 * s } else { 10.0 * s };
        let right = on ^ self.base.right_to_left();
        let cx = if right { track.right() - track.height / 2.0 } else { track.left() + track.height / 2.0 };
        let cy = track.top() + track.height / 2.0;
        let knob = Color::with_alpha(alpha, if on { Color::WHITE } else { t.dim() });
        g.fill_ellipse(&SolidBrush::new(knob), RectF::new(cx - k / 2.0, cy - k / 2.0, k, k));
        if self.base.focused() && self.base.show_focus_cues() {
            let fp = Pen::new(t.accent(), 1.0);
            fp.set_dash_style(DashStyle::Dot);
            let p = Art::round_rect(track.inflate(0.0, 0.0), track.height / 2.0);
            g.draw_path(&fp, &p);
        }
    }
}
