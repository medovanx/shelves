//! `ProgressLine`: a slim progress bar in the accent colour.

use crate::forms::{Control, ControlBase, PaintEventArgs, Timer};
use crate::gfx::{Color, RectF, Size, SmoothingMode};
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use std::cell::Cell;
use std::rc::{Rc, Weak};

/// A slim rounded progress bar in the accent colour. A None `value` shows a sliding segment for work with no known end
/// (checking, verifying); it animates only while visible.
pub struct ProgressLine {
    pub(crate) me: Weak<ProgressLine>,
    pub(crate) base: ControlBase,
    /// 16 ms animation timer.
    pub(crate) anim: Timer,
    pub(crate) value: Cell<Option<f64>>,
    /// Starts mid-track so the segment shows at once.
    pub(crate) phase: Cell<f32>,
    pub(crate) theme: Cell<Theme>,
}

impl ProgressLine {
    /// 200 x 32; the timer advances `phase` by 0.012 per tick and repaints.
    pub fn new() -> Rc<ProgressLine> {
        let bar = Rc::new_cyclic(|me: &Weak<ProgressLine>| {
            let base = ControlBase::new(me.clone());
            base.set_size(Size::new(200, 32));
            // A WinForms Control is Selectable with TabStop on by default: Tab stops here while it shows, as in C#.
            base.set_tab_stop(true);
            ProgressLine {
                me: me.clone(),
                base,
                anim: Timer::new(16),
                value: Cell::new(None),
                // starts mid-track so the segment shows at once
                phase: Cell::new(0.4),
                theme: Cell::new(Theme::current()),
            }
        });
        let me = bar.me.clone();
        bar.anim.on_tick(move |_| {
            if let Some(b) = me.upgrade() {
                b.phase.set((b.phase.get() + 0.012) % 1.0);
                b.base.invalidate();
            }
        });
        bar
    }
    pub fn set_value(&self, v: Option<f64>) {
        self.value.set(v.map(|v| v.clamp(0.0, 1.0)));
        self.sync_timer();
        self.base.invalidate();
    }
    pub fn set_theme(&self, t: Theme) {
        self.theme.set(t);
    }
    /// Runs the animation only while indeterminate, visible and made.
    pub(crate) fn sync_timer(&self) {
        self.anim.set_enabled(self.value.get().is_none() && self.base.visible() && self.base.is_handle_created());
    }
}

/// The filled part of the track: the value's share (at least one bar height), or the indeterminate segment a third
/// of the track wide, eased so it speeds up in the middle. None when nothing shows. Mirrored in RTL.
fn fill_rect(track: RectF, value: Option<f64>, phase: f32, rtl: bool) -> Option<RectF> {
    let h = track.height;
    let mut fill = match value {
        Some(v) => {
            if v <= 0.0 {
                return None;
            }
            RectF::new(track.x, track.y, h.max(track.width * v as f32), h)
        }
        None => {
            // A segment a third of the track wide, eased so it speeds up in the middle.
            let seg = track.width / 3.0;
            let t = (1.0 - (phase * std::f32::consts::PI).cos()) / 2.0;
            let x = track.x - seg + (track.width + seg) * t;
            let (l, r) = (track.x.max(x), track.right().min(x + seg));
            if r - l < 1.0 {
                return None;
            }
            RectF::new(l, track.y, r - l, h)
        }
    };
    if rtl {
        fill.x = track.right() - (fill.x - track.x) - fill.width;
    }
    Some(fill)
}

impl Control for ProgressLine {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_visible_changed(&self) {
        self.sync_timer();
    }
    fn on_handle_created(&self) {
        self.sync_timer();
    }
    /// C# `Dispose`: the timer stops with the window.
    fn on_handle_destroyed(&self) {
        self.anim.stop();
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.clear(self.base.backdrop(t.surface()));
        let s = self.base.scale();
        let h = 6.0 * s;
        let (w, hh) = (self.base.width() as f32, self.base.height() as f32);
        let track = RectF::new(1.0, (hh - h) / 2.0, w - 2.0, h);
        Art::fill_round(g, track, h / 2.0, Color::with_alpha(if t.dark { 46 } else { 30 }, t.text()));
        if let Some(fill) = fill_rect(track, self.value.get(), self.phase.get(), self.base.right_to_left()) {
            Art::fill_round(g, fill, h / 2.0, t.accent());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn determinate_fill_has_a_minimum_and_mirrors() {
        let track = RectF::new(1.0, 12.0, 198.0, 6.0);
        assert!(fill_rect(track, Some(0.0), 0.4, false).is_none());
        let f = fill_rect(track, Some(0.01), 0.4, false).unwrap();
        assert_eq!((f.x, f.width), (1.0, 6.0));
        let f = fill_rect(track, Some(0.5), 0.4, true).unwrap();
        assert_eq!((f.x, f.width), (100.0, 99.0));
    }

    #[test]
    fn indeterminate_segment_slides_and_clips_to_the_track() {
        let track = RectF::new(1.0, 12.0, 198.0, 6.0);
        // Phase 0: the segment is just left of the track (nothing shows).
        assert!(fill_rect(track, None, 0.0, false).is_none());
        // Phase 0.5: eased to the middle of its travel.
        let f = fill_rect(track, None, 0.5, false).unwrap();
        assert!((f.width - 66.0).abs() < 0.01, "{f:?}");
        assert!((f.x - 67.0).abs() < 0.01, "{f:?}");
    }
}
