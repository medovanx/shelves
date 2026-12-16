//! The tab strip (shown once a shelf has two tabs or more), tab menus, renames, and tabs
//! dragged along the strip like a browser's.

use crate::forms::MenuItem;
use crate::forms::Timer;
use crate::forms::dialogs::{DialogResult, MessageBoxButtons, MessageBoxDefaultButton, MessageBoxIcon, message_box};
use crate::gfx::{
    Color, Font, FontStyle, Graphics, Point, Rect, SolidBrush, StringAlignment, StringFormat, StringFormatFlags, StringTrimming,
    TextRenderer,
};
use crate::localization::strings::L;
use crate::ui::controls::themed_menu_renderer::ThemedMenuRenderer;
use crate::ui::shelf::shelf_window::ShelfWindow;
use crate::ui::shelf::shelf_window_input::DragKind;
use crate::ui::styling::art::Art;
use shelves_core::geometry::Edge;
use shelves_core::model::{ShelfModel, ShelfTab};
use std::cell::{Cell, RefCell};
use std::time::Instant;

/// A shelf window's tabs state (the window embeds it as `tabs`).
pub struct TabsState {
    /// The tab under the mouse, or -2 for the "+" button, or -1.
    pub(crate) hover_tab: Cell<i32>,
    /// Where each tab is drawn now (open coordinates), by tab position; tabs slide from here to their slot. C# keyed
    /// this by the tab object; here it is kept in step with the model's tab order (permute it in `move_tab_to`).
    /// A tab without a position yet is NaN, or past the end.
    pub(crate) tab_x: RefCell<Vec<f32>>,
    /// 10 ms slide animation.
    pub(crate) tab_timer: Timer,
    /// Where the dragged tab was grabbed, and where its left edge is now.
    pub(crate) drag_grab: Cell<f32>,
    pub(crate) drag_x: Cell<f32>,
    /// The tab a drag is resting on, and since when.
    pub(crate) drag_tab: Cell<i32>,
    pub(crate) drag_tab_since: Cell<Option<Instant>>,
}

impl TabsState {
    pub fn new() -> TabsState {
        TabsState {
            hover_tab: Cell::new(-1),
            tab_x: RefCell::new(Vec::new()),
            tab_timer: Timer::new(10),
            drag_grab: Cell::new(0.0),
            drag_x: Cell::new(0.0),
            drag_tab: Cell::new(-1),
            drag_tab_since: Cell::new(None),
        }
    }
}

impl Default for TabsState {
    fn default() -> Self {
        TabsState::new()
    }
}

/// Tab `i`'s title, or "Tab n".
fn title_of(m: &ShelfModel, i: usize) -> String {
    match m.tabs.get(i) {
        Some(t) if !t.title.is_empty() => t.title.clone(),
        _ => L::f("TabN", &[&(i + 1)]),
    }
}

/// Lays tabs of the measured `widths` out along `strip` (mirrored in Arabic), then the "+" button: when they do not
/// fit, each is cut to an equal share (at least `min_w`).
fn layout_tabs(strip: Rect, mut widths: Vec<i32>, add: i32, gap: i32, min_w: i32, inner: (i32, i32), ar: bool) -> (Vec<Rect>, Rect) {
    let room = strip.width - add - gap * widths.len() as i32;
    if widths.iter().sum::<i32>() > room {
        let each = min_w.max(room / (widths.len() as i32).max(1));
        widths = widths.into_iter().map(|w| w.min(each)).collect();
    }
    let (y, h) = inner;
    let mut rects = Vec::with_capacity(widths.len());
    let mut x = 0;
    for w in widths {
        rects.push(if ar { Rect::new(strip.right() - x - w, y, w, h) } else { Rect::new(strip.x + x, y, w, h) });
        x += w + gap;
    }
    let plus = if ar { Rect::new(strip.right() - x - add, y, add, h) } else { Rect::new(strip.x + x, y, add, h) };
    (rects, plus)
}

/// Where the dragged tab belongs: a neighbour gives way once the dragged tab's leading edge passes its middle (its
/// right edge for tabs after it, its left edge for tabs before it; mirrored right to left).
fn drag_index(tabs: &[Rect], dragged: usize, left: f32, right: f32, ar: bool) -> usize {
    let mut index = 0;
    for (i, t) in tabs.iter().enumerate() {
        if i == dragged {
            continue;
        }
        let c = t.x as f32 + t.width as f32 / 2.0;
        let after = i > dragged;
        let passed = if ar {
            if after { left < c } else { right > c }
        } else if after {
            right > c
        } else {
            left < c
        };
        // Tabs before it stay before unless passed back over; tabs after it come before once passed.
        if if after { passed } else { !passed } {
            index += 1;
        }
    }
    index
}

/// One slide step: 30% of the way to the slot, snapping once closer than 0.6 px.
fn slide_step(x: f32, target: f32) -> f32 {
    if (target - x).abs() < 0.6 { target } else { x + (target - x) * 0.3 }
}

/// Moves `v[from]` to `to` (C# `RemoveAt(from)` + `Insert(to, item)`).
fn move_in<T>(v: &mut Vec<T>, from: usize, to: usize) {
    let item = v.remove(from);
    v.insert(to, item);
}

/// The new place of the item at `cur` after moving `from` to `to`.
fn moved_index(cur: usize, from: usize, to: usize) -> usize {
    if cur == from {
        to
    } else if from < cur && cur <= to {
        cur - 1
    } else if to <= cur && cur < from {
        cur + 1
    } else {
        cur
    }
}

impl ShelfWindow {
    /// The strip shows once a shelf has two tabs or more.
    pub(crate) fn tabs_shown(&self) -> bool {
        self.read_model(|m| m.tabs.len() > 1)
    }
    pub(crate) fn tab_h(&self) -> i32 {
        if self.tabs_shown() { (28.0 * self.s()) as i32 } else { 0 }
    }
    /// The strip, in the open shelf's coordinates: under the title, or above it on a bottom shelf.
    pub(crate) fn tab_strip(&self) -> Rect {
        let open = self.open.get();
        let (pad, title_h, tab_h) = (self.pad(), self.title_h(), self.tab_h());
        if self.edge() == Edge::Bottom {
            Rect::new(pad, open.h - title_h - tab_h, open.w - pad * 2, tab_h)
        } else {
            Rect::new(pad, title_h + (2.0 * self.s()) as i32, open.w - pad * 2, tab_h)
        }
    }
    /// The tab's title, or "Tab n".
    pub(crate) fn tab_title(&self, i: usize) -> String {
        self.read_model(|m| title_of(m, i))
    }
    /// Segoe UI 12 px x scale.
    pub(crate) fn tab_font(&self) -> Font {
        Font::new("Segoe UI", 12.0 * self.s(), FontStyle::REGULAR)
    }
    fn tab_count(&self) -> usize {
        self.read_model(|m| m.tabs.len())
    }
    /// Each tab's rectangle, then the "+" button's, in the open shelf's coordinates.
    pub(crate) fn tab_rects(&self) -> (Vec<Rect>, Rect) {
        let strip = self.tab_strip();
        let s = self.s();
        let (add, gap, pad) = ((24.0 * s) as i32, (4.0 * s) as i32, (12.0 * s) as i32);
        let f = self.tab_font();
        let titles: Vec<String> = self.read_model(|m| (0..m.tabs.len()).map(|i| title_of(m, i)).collect());
        let widths = titles.iter().map(|t| TextRenderer::measure_text(t, &f).width + pad * 2).collect();
        let h = strip.height - (4.0 * s) as i32;
        let y = strip.y + (2.0 * s) as i32;
        layout_tabs(strip, widths, add, gap, (40.0 * s) as i32, (y, h), L::ar())
    }
    /// The tab at a window point (-2 for the "+" button), or -1.
    pub(crate) fn tab_at(&self, window: Point) -> i32 {
        if !self.tabs_shown() || !(self.is_open() || self.peeking.get()) {
            return -1;
        }
        let p = self.to_open(window);
        let (tabs, add) = self.tab_rects();
        if let Some(i) = tabs.iter().position(|r| r.contains(p)) {
            return i as i32;
        }
        if add.contains(p) { -2 } else { -1 }
    }
    /// Where tab `i` is drawn now, if it has a position of its own.
    fn tab_x_at(&self, i: usize) -> Option<f32> {
        self.tabs.tab_x.borrow().get(i).copied().filter(|x| !x.is_nan())
    }
    fn set_tab_x(&self, i: usize, x: f32) {
        let mut v = self.tabs.tab_x.borrow_mut();
        if v.len() <= i {
            v.resize(i + 1, f32::NAN);
        }
        v[i] = x;
    }
    pub(crate) fn paint_tabs(&self, g: &mut Graphics, b: crate::common::CoreBox) {
        if !self.tabs_shown() {
            return;
        }
        let shift = self.content_shift(b);
        let (tabs, add) = self.tab_rects();
        let f = self.tab_font();
        let s = self.s();
        let th = self.th();
        let text_color = self.text_color();
        let dim = Color::with_alpha(170, text_color);
        let (active_tab, titles) = self.read_model(|m| (m.active, (0..m.tabs.len()).map(|i| title_of(m, i)).collect::<Vec<_>>()));
        let dragged = self.input.dragged_tab.get();
        let moving = self.input.drag.get() == DragKind::TabMove;
        let (hover_tab, drag_tab) = (self.tabs.hover_tab.get(), self.tabs.drag_tab.get());
        // The dragged tab is drawn last, on top of the ones sliding under it.
        let mut order: Vec<usize> = (0..tabs.len()).collect();
        order.sort_by_key(|&i| if i as i32 == dragged && moving { 1 } else { 0 });
        for i in order {
            let mut r = tabs[i];
            let x = if i as i32 == dragged && moving { self.tabs.drag_x.get() } else { self.tab_x_at(i).unwrap_or(r.x as f32) };
            r.x = (x as f64).round_ties_even() as i32;
            let r = r.offset(shift.x, shift.y);
            let ii = i as i32;
            let active = ii == active_tab;
            let over = ii == hover_tab || ii == drag_tab || ii == dragged;
            if active || over {
                let c = if active {
                    Color::with_alpha(if th.dark { 70 } else { 55 }, th.accent())
                } else {
                    Color::with_alpha(if th.dark { 26 } else { 20 }, text_color)
                };
                Art::fill_round(g, r.to_rectf(), 6.0 * s, c);
            }
            // GDI+ text: TextRenderer cannot draw on a transparent bitmap.
            let sf = StringFormat::new();
            let mut flags = StringFormatFlags::NO_WRAP;
            if L::ar() {
                flags |= StringFormatFlags::DIRECTION_RIGHT_TO_LEFT;
            }
            sf.set_format_flags(flags);
            sf.set_alignment(StringAlignment::Center);
            sf.set_line_alignment(StringAlignment::Center);
            sf.set_trimming(StringTrimming::EllipsisCharacter);
            let brush = SolidBrush::new(if active { text_color } else { dim });
            let title = titles.get(i).cloned().unwrap_or_default();
            g.draw_string(&title, &f, &brush, r.inflate(-((6.0 * s) as i32), 0).to_rectf(), Some(&sf));
        }
        let a = add.offset(shift.x, shift.y);
        if hover_tab == -2 {
            Art::fill_round(g, a.to_rectf(), 6.0 * s, Color::with_alpha(if th.dark { 26 } else { 20 }, text_color));
        }
        Art::glyph_centered(g, Art::ICON_ADD, 10.0 * s, a.to_rectf(), dim);
    }
    /// Shows tab `i`.
    pub(crate) fn select_tab(&self, i: i32) {
        let changed = self.with_model(|m| {
            if i < 0 || i as usize >= m.tabs.len() || i == m.active {
                return false;
            }
            m.active = i;
            true
        });
        if !changed {
            return;
        }
        self.items.selected.borrow_mut().clear();
        self.items.scroll.set(0);
        self.app().save_soon();
        self.load_items();
    }
    /// Adds a tab and opens its name for typing. The first new tab also names the existing one.
    pub fn add_tab(&self) {
        let (active, rolled) = self.with_model(|m| {
            m.tabs.push(ShelfTab::default());
            m.active = m.tabs.len() as i32 - 1;
            (m.active, m.rolled)
        });
        if rolled {
            self.peek(true);
        }
        self.items.selected.borrow_mut().clear();
        self.items.scroll.set(0);
        self.app().save_soon();
        self.load_items();
        self.begin_tab_rename(active);
    }
    pub(crate) fn begin_tab_rename(&self, i: i32) {
        let (tabs, _) = self.tab_rects();
        if i < 0 || i as usize >= tabs.len() {
            return;
        }
        let shift = self.content_shift(self.target());
        let r = tabs[i as usize].offset(shift.x, shift.y).inflate((8.0 * self.s()) as i32, 0);
        let me = self.me.clone();
        let text = self.tab_title(i as usize);
        self.show_rename_box(
            r,
            &text,
            true,
            Box::new(move |name: String| {
                let Some(w) = me.upgrade() else { return };
                let set = w.with_model(|m| match m.tabs.get_mut(i as usize) {
                    Some(t) => {
                        t.title = name.trim().to_string();
                        true
                    }
                    None => false,
                });
                if !set {
                    return;
                }
                w.app().save_soon();
                w.apply();
            }),
        );
    }
    /// Removes a tab. Its desktop icons go back to the desktop; no files are touched.
    pub(crate) fn delete_tab(&self, i: i32) {
        let info = self.read_model(|m| {
            let n = m.tabs.len();
            if n <= 1 || i < 0 || i as usize >= n {
                return None;
            }
            let t = &m.tabs[i as usize];
            Some((t.portal.is_none() && !t.items.is_empty(), title_of(m, i as usize)))
        });
        let Some((ask, title)) = info else { return };
        let idx = i as usize;
        if ask {
            let answer = message_box(
                None,
                &L::f("DeleteTabAsk", &[&title]),
                &L::t("AppName"),
                MessageBoxButtons::OkCancel,
                MessageBoxIcon::Question,
                MessageBoxDefaultButton::Button2,
                L::ar(),
            );
            if answer != DialogResult::Ok {
                return;
            }
            let names = self.read_model(|m| m.tabs.get(idx).map(|t| t.items.clone()).unwrap_or_default());
            let keeper = self.app().keeper.clone();
            for n in names {
                self.with_model(|m| {
                    if let Some(t) = m.tabs.get_mut(idx)
                        && let Some(p) = t.items.iter().position(|x| *x == n)
                    {
                        t.items.remove(p);
                    }
                });
                keeper.unhide(&n, None);
            }
        }
        let removed = self.with_model(|m| {
            if m.tabs.len() <= 1 || idx >= m.tabs.len() {
                return false;
            }
            m.tabs.remove(idx);
            if m.active >= i && m.active > 0 {
                m.active -= 1;
            }
            true
        });
        if !removed {
            return;
        }
        // Keep the slide positions in step with the tabs (C# dropped the gone tab's entry on the next slide tick).
        {
            let mut v = self.tabs.tab_x.borrow_mut();
            if idx < v.len() {
                v.remove(idx);
            }
        }
        self.items.selected.borrow_mut().clear();
        self.app().save_soon();
        self.load_items();
    }
    pub(crate) fn show_tab_menu(&self, i: i32, screen: Point) {
        let count = self.tab_count() as i32;
        let mut m = ThemedMenuRenderer::menu(self.th(), L::ar());
        let item = |text: &str, glyph: &str, click: Box<dyn Fn(&ShelfWindow)>| {
            let me = self.me.clone();
            MenuItem::new(text).glyph(glyph).on_click(move || {
                if let Some(w) = me.upgrade() {
                    click(&w);
                }
            })
        };
        m.add(item(&L::t("RenameTab"), Art::ICON_RENAME, Box::new(move |w| w.begin_tab_rename(i))));
        m.add(item(&L::t("NewTab"), Art::ICON_ADD, Box::new(|w| w.add_tab())));
        if i > 0 {
            m.add(item(&L::t("MoveTabLeft"), if L::ar() { "\u{E76C}" } else { "\u{E76B}" }, Box::new(move |w| w.move_tab(i, -1))));
        }
        if i < count - 1 {
            m.add(item(&L::t("MoveTabRight"), if L::ar() { "\u{E76B}" } else { "\u{E76C}" }, Box::new(move |w| w.move_tab(i, 1))));
        }
        m.add(MenuItem::separator());
        let del = item(&L::t("DeleteTab"), Art::ICON_DELETE, Box::new(move |w| w.delete_tab(i)))
            .fore_color(ThemedMenuRenderer::DANGER)
            .glyph_colored(Art::ICON_DELETE, ThemedMenuRenderer::DANGER);
        m.add(del);
        self.input.menu_open.set(true);
        let me = self.me.clone();
        m.on_closed(move || {
            if let Some(w) = me.upgrade() {
                w.input.menu_open.set(false);
            }
        });
        m.show(screen);
    }
    pub(crate) fn move_tab(&self, i: i32, by: i32) {
        self.move_tab_to(i, i + by);
        self.app().save_soon();
        self.start_tab_slide();
    }
    /// Grabs tab `i` at a window point, for dragging along the strip.
    pub(crate) fn grab_tab(&self, i: i32, window: Point) {
        let (tabs, _) = self.tab_rects();
        if i < 0 || i as usize >= tabs.len() {
            return;
        }
        let p = self.to_open(window);
        let r = tabs[i as usize];
        self.tabs.drag_grab.set((p.x - r.x) as f32);
        self.tabs.drag_x.set(r.x as f32);
        *self.tabs.tab_x.borrow_mut() = tabs.iter().map(|t| t.x as f32).collect();
    }
    /// The dragged tab follows the mouse along the strip; once its middle passes another tab's middle it takes that
    /// place, and the others slide over to make room, as tabs do in a browser.
    pub(crate) fn drag_tab_to(&self, window: Point) {
        let dragged = self.input.dragged_tab.get();
        if dragged < 0 || dragged as usize >= self.tab_count() {
            return;
        }
        let (tabs, _add) = self.tab_rects();
        let Some(&dr) = tabs.get(dragged as usize) else { return };
        let w = dr.width;
        let p = self.to_open(window);
        // Within the tabs' own row: never over the "+" button.
        let lo = tabs.iter().map(|r| r.left()).min().unwrap_or(0) as f32;
        let hi = (tabs.iter().map(|r| r.right()).max().unwrap_or(0) - w) as f32;
        let drag_x = (p.x as f32 - self.tabs.drag_grab.get()).clamp(lo, lo.max(hi));
        self.tabs.drag_x.set(drag_x);
        self.tabs.hover_tab.set(-1);
        // A neighbour gives way once the dragged tab's leading edge passes its middle: its right edge for tabs after
        // it, its left edge for tabs before it (mirrored right to left). So the last place is reachable even when the
        // tabs are the same width.
        let index = drag_index(&tabs, dragged as usize, drag_x, drag_x + w as f32, L::ar()) as i32;
        if index != dragged {
            self.move_tab_to(dragged, index);
            self.input.dragged_tab.set(index);
        }
        self.start_tab_slide();
        self.apply();
    }
    /// The dragged tab was let go: it slides into its slot from where it was dropped.
    pub(crate) fn drop_tab(&self) {
        let dragged = self.input.dragged_tab.get();
        if dragged >= 0 && (dragged as usize) < self.tab_count() {
            self.set_tab_x(dragged as usize, self.tabs.drag_x.get());
        }
        self.input.dragged_tab.set(-1);
        self.tabs.hover_tab.set(-1);
        self.app().save_soon();
        self.start_tab_slide();
    }
    pub(crate) fn start_tab_slide(&self) {
        if self.tabs.tab_timer.enabled() {
            return;
        }
        // The tick is wired to `tab_slide_tick` once, in the constructor.
        self.tabs.tab_timer.start();
    }
    /// Eases every tab (but the dragged one) toward its slot; stops once all are there.
    pub(crate) fn tab_slide_tick(&self) {
        let (tabs, _) = self.tab_rects();
        let dragged = self.input.dragged_tab.get();
        let dragging = self.input.drag.get() == DragKind::TabMove;
        let mut moving = false;
        for (i, r) in tabs.iter().enumerate() {
            if i as i32 == dragged && dragging {
                continue;
            }
            let x = self.tab_x_at(i).unwrap_or(r.x as f32);
            let target = r.x as f32;
            let next = slide_step(x, target);
            self.set_tab_x(i, next);
            moving |= next != target;
        }
        // Positions of tabs that are gone.
        self.tabs.tab_x.borrow_mut().truncate(tabs.len());
        self.apply();
        if !moving && !dragging {
            self.tabs.tab_timer.stop();
        }
    }
    /// Moves tab `from` to position `to`, keeping the same tab shown.
    pub(crate) fn move_tab_to(&self, from: i32, to: i32) {
        let moved = self.with_model(|m| {
            let n = m.tabs.len() as i32;
            if from < 0 || from >= n || to < 0 || to >= n || from == to {
                return false;
            }
            m.current();
            let shown = m.active as usize;
            move_in(&mut m.tabs, from as usize, to as usize);
            m.active = moved_index(shown, from as usize, to as usize) as i32;
            true
        });
        if !moved {
            return;
        }
        {
            let n = self.tab_count();
            let mut v = self.tabs.tab_x.borrow_mut();
            if v.len() < n {
                v.resize(n, f32::NAN);
            }
            move_in(&mut v, from as usize, to as usize);
        }
        self.apply();
    }
    /// During a drag, resting on a tab for a moment shows it, so icons can be dropped into it.
    pub(crate) fn drag_over_tabs(&self, window: Point) {
        let t = self.tab_at(window);
        if t < 0 {
            if self.tabs.drag_tab.get() != -1 {
                self.tabs.drag_tab.set(-1);
                self.apply();
            }
            return;
        }
        if t != self.tabs.drag_tab.get() {
            self.tabs.drag_tab.set(t);
            self.tabs.drag_tab_since.set(Some(Instant::now()));
            self.apply();
            return;
        }
        let rested = self.tabs.drag_tab_since.get().is_some_and(|s| s.elapsed().as_secs_f64() * 1000.0 > 400.0);
        if t != self.read_model(|m| m.active) && rested {
            self.select_tab(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_lay_out_left_to_right_then_plus() {
        let strip = Rect::new(8, 32, 300, 28);
        let (tabs, add) = layout_tabs(strip, vec![60, 80], 24, 4, 40, (34, 24), false);
        assert_eq!(tabs, vec![Rect::new(8, 34, 60, 24), Rect::new(72, 34, 80, 24)]);
        assert_eq!(add, Rect::new(156, 34, 24, 24));
    }

    #[test]
    fn tabs_mirror_in_arabic() {
        let strip = Rect::new(8, 32, 300, 28);
        let (tabs, add) = layout_tabs(strip, vec![60, 80], 24, 4, 40, (34, 24), true);
        assert_eq!(tabs, vec![Rect::new(248, 34, 60, 24), Rect::new(164, 34, 80, 24)]);
        assert_eq!(add, Rect::new(136, 34, 24, 24));
    }

    #[test]
    fn crowded_tabs_share_the_room() {
        // Room = 200 - 24 - 3 * 4 = 164: each gets 54, short ones keep their width.
        let strip = Rect::new(0, 0, 200, 28);
        let (tabs, _) = layout_tabs(strip, vec![100, 30, 100], 24, 4, 40, (2, 24), false);
        assert_eq!(tabs.iter().map(|r| r.width).collect::<Vec<_>>(), vec![54, 30, 54]);
        // Never below the minimum.
        let (tabs, _) = layout_tabs(Rect::new(0, 0, 100, 28), vec![100, 100, 100], 24, 4, 40, (2, 24), false);
        assert!(tabs.iter().all(|r| r.width == 40));
    }

    #[test]
    fn dragged_tab_takes_a_place_once_past_the_middle() {
        let tabs = [Rect::new(0, 0, 50, 20), Rect::new(54, 0, 50, 20), Rect::new(108, 0, 50, 20)];
        // Dragging tab 0 right: stays until its right edge passes tab 1's middle (79).
        assert_eq!(drag_index(&tabs, 0, 28.0, 78.0, false), 0);
        assert_eq!(drag_index(&tabs, 0, 30.0, 80.0, false), 1);
        assert_eq!(drag_index(&tabs, 0, 90.0, 140.0, false), 2);
        // Dragging tab 2 left: moves once its left edge passes tab 1's middle.
        assert_eq!(drag_index(&tabs, 2, 80.0, 130.0, false), 2);
        assert_eq!(drag_index(&tabs, 2, 78.0, 128.0, false), 1);
    }

    #[test]
    fn slide_eases_and_snaps() {
        assert!((slide_step(0.0, 100.0) - 30.0).abs() < 1e-4);
        assert_eq!(slide_step(99.5, 100.0), 100.0);
        assert_eq!(slide_step(100.0, 100.0), 100.0);
    }

    #[test]
    fn moving_a_tab_keeps_the_shown_one() {
        let mut v = vec!['a', 'b', 'c', 'd'];
        move_in(&mut v, 0, 2);
        assert_eq!(v, vec!['b', 'c', 'a', 'd']);
        for (from, to) in [(0usize, 2usize), (3, 1), (1, 2), (2, 0)] {
            for cur in 0..4 {
                let mut idx: Vec<usize> = (0..4).collect();
                move_in(&mut idx, from, to);
                assert_eq!(idx[moved_index(cur, from, to)], cur, "from {from} to {to} cur {cur}");
            }
        }
    }
}
