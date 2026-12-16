//! The window, its geometry, rolling up and z-order. The painting, the icons, the tabs, the menus
//! and the input are in the other `shelf_window_*.rs` files, each with its own state struct embedded here.

use crate::common::CoreBox;
use crate::desktop::ShellOps;
use crate::forms::{Control, ControlBase, CreateParams, DropTarget, KeyEventArgs, Message, MouseEventArgs, Screen, Timer, cursor_position};
use crate::gfx::Rect;
use crate::interop::native::{Native, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER};
use crate::shelves_app::ShelvesApp;
use crate::ui::shelf::shelf_item::IconCache;
use crate::ui::shelf::shelf_window_input::{DragKind, InputState};
use crate::ui::shelf::shelf_window_items::ItemsState;
use crate::ui::shelf::shelf_window_menu::MenuState;
use crate::ui::shelf::shelf_window_paint::PaintState;
use crate::ui::shelf::shelf_window_tabs::TabsState;
use shelves_core::geometry::{Edge, ShelfGeometry};
use shelves_core::model::ShelfModel;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LRESULT};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BOTTOM, SET_WINDOW_POS_FLAGS, WINDOWPOS, WM_DPICHANGED, WM_WINDOWPOSCHANGING};

thread_local! {
    /// C# `ShelfWindow.Floor`: set by the app (`ShelvesApp::desktop_floor`): the window shelves sit right above
    /// (Progman, or the icons Shelves draws over it).
    pub(crate) static FLOOR: RefCell<Option<Rc<dyn Fn() -> HWND>>> = const { RefCell::new(None) };
}

/// The roll animation's length (C# 150 ms).
const ROLL_MS: f64 = 150.0;

/// One shelf on the desktop: a per-pixel-alpha window kept directly above the desktop (below every app window), that
/// rolls up to its title, or to a vertical tab on a side edge, and holds desktop icons or a folder's files.
///
/// The model lives in `app.layout` (found by `model_id`); read it with `model()` (a copy) or change it with
/// `with_model` (never call out from inside the closure).
pub struct ShelfWindow {
    pub(crate) me: Weak<ShelfWindow>,
    pub(crate) base: ControlBase,
    pub(crate) app: Weak<ShelvesApp>,
    /// The id of this shelf's `ShelfModel` in `app.layout` (C# held the model object).
    pub(crate) model_id: String,
    /// The model to work on once the shelf is gone from the layout (deleted, or never added): C# kept its own object.
    pub(crate) scratch: RefCell<Option<ShelfModel>>,
    /// Set once the app lets go of this window (deleted, or replaced by a restore or import): from then on it works on
    /// `scratch` only, never on a shelf that a restore put back under the same id (C#'s window kept its old object).
    pub(crate) detached: Cell<bool>,
    /// The shelf when open, in screen pixels. While rolled up the window is smaller (see `target`).
    pub(crate) open: Cell<CoreBox>,
    /// Roll state shown now: 0 rolled up, 1 open. Animates toward the model's state (or a peek).
    pub(crate) shown: Cell<f64>,
    pub(crate) peeking: Cell<bool>,
    /// 10 ms roll animation.
    pub(crate) anim: Timer,
    /// 30 ms hover-to-peek poll.
    pub(crate) hover: Timer,
    pub(crate) anim_start: Cell<Instant>,
    pub(crate) anim_from: Cell<f64>,
    pub(crate) anim_target: Cell<f64>,
    pub(crate) entered_at: Cell<Option<Instant>>,
    pub(crate) left_at: Cell<Option<Instant>>,
    /// Input state (`shelf_window_input`).
    pub(crate) input: InputState,
    /// Items state (`shelf_window_items`).
    pub(crate) items: ItemsState,
    /// Menu state (`shelf_window_menu`).
    pub(crate) menu: MenuState,
    /// Paint state (`shelf_window_paint`).
    pub(crate) paint: PaintState,
    /// Tabs state (`shelf_window_tabs`).
    pub(crate) tabs: TabsState,
}

impl ShelfWindow {
    /// C# `new ShelfWindow(app, model)`: borderless layered tool window (WS_EX_TOOLWINDOW | WS_EX_LAYERED), shown
    /// without activation, AllowDrop, KeyPreview; a pinned model is unrolled; bounds from the model; items loaded.
    pub fn new(app: &Rc<ShelvesApp>, model_id: &str) -> Rc<ShelfWindow> {
        // FormBorderStyle None, ShowInTaskbar false, StartPosition Manual; WS_EX_TOOLWINDOW: no taskbar, no Alt+Tab;
        // WS_EX_LAYERED: per-pixel alpha. Not owned by anything, so nothing holds it above the desktop. AllowDrop is
        // the drop target registered in `on_handle_created`; KeyPreview changes nothing here (a shelf has no child
        // controls, its keys come to it directly).
        let w = Rc::new_cyclic(|me: &Weak<ShelfWindow>| ShelfWindow {
            me: me.clone(),
            base: ControlBase::new_form(me.clone(), CreateParams::desktop_tool()),
            app: Rc::downgrade(app),
            model_id: model_id.to_string(),
            scratch: RefCell::new(None),
            detached: Cell::new(false),
            open: Cell::new(CoreBox::default()),
            shown: Cell::new(1.0),
            peeking: Cell::new(false),
            anim: Timer::new(10),
            hover: Timer::new(30),
            anim_start: Cell::new(Instant::now()),
            anim_from: Cell::new(0.0),
            anim_target: Cell::new(1.0),
            entered_at: Cell::new(None),
            left_at: Cell::new(None),
            input: InputState::new(),
            items: ItemsState::new(),
            menu: MenuState::new(),
            paint: PaintState::new(),
            tabs: TabsState::new(),
        });
        w.base.set_show_without_activation(true);
        w.base.set_activate_on_press(true);
        // Owned, as a WinForms form with no taskbar button is: see forms::app::taskbar_owner.
        w.base.set_owner(crate::forms::app::taskbar_owner());
        // The fallback copy for a shelf that leaves the layout (or was never in it).
        let found = app.layout.borrow().shelf_by_id(model_id).cloned();
        *w.scratch.borrow_mut() = Some(found.unwrap_or_else(|| ShelfModel { id: model_id.to_string(), ..ShelfModel::default() }));

        // A pinned shelf is open (not saved: the next save writes it).
        let rolled = w.with_model(|m| {
            if m.pinned {
                m.rolled = false;
            }
            m.rolled
        });
        w.shown.set(if rolled { 0.0 } else { 1.0 });

        let me = Rc::downgrade(&w);
        w.anim.on_tick(move |_| {
            if let Some(w) = me.upgrade() {
                w.animate();
            }
        });
        let me = Rc::downgrade(&w);
        w.hover.on_tick(move |_| {
            if let Some(w) = me.upgrade() {
                w.hover_tick();
            }
        });
        let me = Rc::downgrade(&w);
        w.tabs.tab_timer.on_tick(move |_| {
            if let Some(w) = me.upgrade() {
                w.tab_slide_tick();
            }
        });
        let me = Rc::downgrade(&w);
        w.items.portal_timer.on_tick(move |_| {
            if let Some(w) = me.upgrade() {
                w.portal_tick();
            }
        });

        w.open.set(w.box_from_model());
        let b = w.target();
        w.base.set_bounds(Rect::new(b.x, b.y, b.w, b.h));
        w.load_items();
        w
    }
    pub(crate) fn app(&self) -> Rc<ShelvesApp> {
        self.app.upgrade().expect("ShelvesApp alive")
    }
    /// The shelf's model id.
    pub fn model_id(&self) -> &str {
        &self.model_id
    }
    /// C# `Model` (read): a copy of this shelf's model (a default model if it was deleted).
    pub fn model(&self) -> ShelfModel {
        self.read_model(|m| m.clone())
    }
    /// Reads the model in place, without copying it (`f` must not call out: no Win32, no app or window methods).
    pub(crate) fn read_model<R>(&self, f: impl FnOnce(&ShelfModel) -> R) -> R {
        if !self.detached.get() {
            let app = self.app();
            let layout = app.layout.borrow();
            if let Some(m) = layout.shelf_by_id(&self.model_id) {
                return f(m);
            }
        }
        let mut scratch = self.scratch.borrow_mut();
        f(scratch.get_or_insert_with(|| ShelfModel { id: self.model_id.clone(), ..ShelfModel::default() }))
    }
    /// C# `Model.X = ...`: runs `f` on the live model in `app.layout` (on a scratch copy if the shelf was deleted).
    /// Keep `f` short: no Win32, no app or window methods inside.
    pub fn with_model<R>(&self, f: impl FnOnce(&mut ShelfModel) -> R) -> R {
        if !self.detached.get() {
            let app = self.app();
            let mut layout = app.layout.borrow_mut();
            if let Some(m) = layout.shelf_by_id_mut(&self.model_id) {
                return f(m);
            }
        }
        let mut scratch = self.scratch.borrow_mut();
        f(scratch.get_or_insert_with(|| ShelfModel { id: self.model_id.clone(), ..ShelfModel::default() }))
    }
    /// The app no longer holds this window: keep a copy of the model as it is now and work on that copy from here
    /// on (call before the shelf leaves `app.layout`). A dialog still open on this window then changes nothing in the
    /// layout, as in C#, where the window's model object was no longer in `Layout.Shelves`.
    pub(crate) fn detach(&self) {
        if self.detached.get() {
            return;
        }
        let live = self.app.upgrade().and_then(|app| app.layout.borrow().shelf_by_id(&self.model_id).cloned());
        if let Some(m) = live {
            *self.scratch.borrow_mut() = Some(m);
        }
        self.detached.set(true);
    }
    /// True once `detach` ran.
    pub(crate) fn is_detached(&self) -> bool {
        self.detached.get()
    }
    /// The model's edge.
    pub(crate) fn edge(&self) -> Edge {
        self.read_model(|m| m.edge)
    }
    /// Sets the z-order floor provider (the app does this once).
    pub fn set_floor(f: Option<Rc<dyn Fn() -> HWND>>) {
        FLOOR.with(|fl| *fl.borrow_mut() = f);
    }
    /// Windows 11 gives top-level windows its own shadow, rounded corners and accent border, drawn outside what the
    /// shelf paints. A shelf draws its own edge, so all three are turned off.
    pub(crate) fn no_windows_frame(hwnd: HWND) {
        // DWMNCRP_DISABLED: no non-client rendering, so no shadow.
        Native::dwm_set_int(hwnd, 2 /* DWMWA_NCRENDERING_POLICY */, 1);
        // DWMWCP_DONOTROUND.
        Native::dwm_set_int(hwnd, 33 /* DWMWA_WINDOW_CORNER_PREFERENCE */, 1);
        // DWMWA_COLOR_NONE.
        Native::dwm_set_int(hwnd, 34 /* DWMWA_BORDER_COLOR */, 0xFFFF_FFFEu32 as i32);
    }
    /// C# `S`: the window's DPI scale (system DPI before the window exists).
    pub fn s(&self) -> f32 {
        self.base.scale()
    }
    pub(crate) fn title_h(&self) -> i32 {
        (30.0 * self.s()) as i32
    }
    pub(crate) fn tab_w(&self) -> i32 {
        (30.0 * self.s()) as i32
    }
    pub(crate) fn pad(&self) -> i32 {
        (8.0 * self.s()) as i32
    }

    // ---- Geometry ---------------------------------------------------------------------------------------------

    /// The work area of the monitor the model names, or the main monitor while that one is unplugged.
    pub(crate) fn model_screen(&self) -> Screen {
        let monitor = self.read_model(|m| m.monitor.clone());
        Screen::all_screens().into_iter().find(|s| s.device_name == monitor).unwrap_or_else(Screen::primary_screen)
    }
    /// The work area of the monitor the open box is on.
    pub(crate) fn work(&self) -> CoreBox {
        Screen::from_rectangle(Rect::from_box(self.open.get())).working_area.to_box()
    }
    /// The open box from the model (relative spot on its monitor, docked to its edge).
    pub(crate) fn box_from_model(&self) -> CoreBox {
        let work = self.model_screen().working_area.to_box();
        let (rel, edge) = self.read_model(|m| (m.rel, m.edge));
        if rel.w <= 0.0 || rel.h <= 0.0 {
            return CoreBox::new(work.x + 100, work.y + 100, 320, 240).clamp_into(work);
        }
        let b = ShelfGeometry::from_rel(rel, work);
        if edge == Edge::None { b } else { ShelfGeometry::dock_to(b, work, edge) }
    }
    /// Saves the open bounds into the model, relative to the monitor they are on.
    pub(crate) fn to_model(&self) {
        let open = self.open.get();
        let scr = Screen::from_rectangle(Rect::from_box(open));
        let rel = ShelfGeometry::to_rel(open, scr.working_area.to_box());
        self.with_model(|m| {
            m.monitor = scr.device_name.clone();
            m.rel = rel;
        });
        self.app().save_soon();
    }
    /// Monitors, resolution or DPI changed: back to the same relative spot (or the main monitor).
    pub fn relayout(&self) {
        self.open.set(self.box_from_model());
        self.layout_items();
        self.apply();
    }
    /// The rolled-up box (title bar, or a side tab).
    pub(crate) fn rolled(&self) -> CoreBox {
        ShelfGeometry::rolled(self.open.get(), self.edge(), self.title_h(), self.tab_w())
    }
    /// The window's rectangle for the current roll state.
    pub(crate) fn target(&self) -> CoreBox {
        let shown = self.shown.get();
        if shown >= 1.0 { self.open.get() } else { ShelfGeometry::lerp(self.rolled(), self.open.get(), Self::ease(shown)) }
    }
    /// Cubic ease-out.
    pub(crate) fn ease(t: f64) -> f64 {
        1.0 - (1.0 - t).powi(3)
    }
    pub(crate) fn is_open(&self) -> bool {
        self.shown.get() >= 1.0
    }
    /// Rolled (at least half way) to a side tab.
    pub(crate) fn side_tab(&self) -> bool {
        ShelfGeometry::is_side(self.edge()) && self.shown.get() <= 0.5
    }
    /// Moves and repaints the window for the current state.
    pub(crate) fn apply(&self) {
        if !self.base.is_handle_created() {
            return;
        }
        self.render();
    }
    /// Redraws with the current theme, settings and wallpaper.
    pub fn repaint(&self) {
        self.layout_items();
        self.apply();
    }
    /// Opens the title for typing (a new shelf).
    pub fn start_title_rename(&self) {
        self.begin_title_rename();
    }

    // ---- Rolling up -------------------------------------------------------------------------------------------

    /// Rolls up or opens (a pinned shelf never rolls up); saved; animated.
    pub fn set_rolled(&self, rolled: bool) {
        if rolled && self.read_model(|m| m.pinned) {
            return; // pinned open
        }
        self.with_model(|m| m.rolled = rolled);
        self.peeking.set(false);
        self.app().save_soon();
        self.animate_to(if rolled { 0.0 } else { 1.0 });
    }
    /// Opens a rolled shelf for a look (hover), or rolls it back.
    pub(crate) fn peek(&self, on: bool) {
        if self.peeking.get() == on || !self.read_model(|m| m.rolled) {
            return;
        }
        self.peeking.set(on);
        self.animate_to(if on { 1.0 } else { 0.0 });
    }
    /// Starts the 150 ms roll animation toward `target` (or jumps when animations are off or hidden).
    pub(crate) fn animate_to(&self, target: f64) {
        self.anim_target.set(target);
        let animate = self.app().settings.borrow().animate_roll;
        if !animate || !self.visible() {
            self.shown.set(target);
            self.anim.stop();
            self.layout_items();
            self.apply();
            return;
        }
        self.anim_from.set(self.shown.get());
        self.anim_start.set(Instant::now());
        if !self.anim.enabled() {
            self.cache_open_frame();
        }
        self.anim.start();
    }
    /// One animation frame.
    pub(crate) fn animate(&self) {
        let t = roll_progress(elapsed_ms(self.anim_start.get()));
        let (from, to) = (self.anim_from.get(), self.anim_target.get());
        self.shown.set(from + (to - from) * t);
        if t >= 1.0 {
            self.shown.set(to);
            self.anim.stop();
            let old = self.paint.open_frame.replace(None);
            drop(old);
        }
        self.apply();
    }
    /// Hover to peek: opens a rolled-up shelf after the hover delay, rolls it back after the leave delay.
    pub(crate) fn hover_tick(&self) {
        let (hover_to_peek, hover_delay, leave_delay) = {
            let app = self.app();
            let s = app.settings.borrow();
            (s.hover_to_peek, s.hover_delay_ms, s.leave_delay_ms)
        };
        if !self.read_model(|m| m.rolled) || !hover_to_peek || !self.visible() {
            self.entered_at.set(None);
            self.left_at.set(None);
            return;
        }
        let now0 = self.target(); // the real size: the stored bounds do not follow UpdateLayeredWindow
        let inside = Rect::from_box(now0).contains(cursor_position());
        let now = Instant::now();
        if inside {
            self.left_at.set(None);
            let entered = self.entered_at.get().unwrap_or(now);
            self.entered_at.set(Some(entered));
            if !self.peeking.get() && ms_between(entered, now) >= hover_delay as f64 {
                self.peek(true);
            }
        } else {
            self.entered_at.set(None);
            if !self.peeking.get() || self.busy() {
                self.left_at.set(None);
                return;
            }
            let left = self.left_at.get().unwrap_or(now);
            self.left_at.set(Some(left));
            if ms_between(left, now) >= leave_delay as f64 {
                self.peek(false);
            }
        }
    }
    /// Something that must keep a peeking shelf open: a drag, a menu, a rename.
    pub(crate) fn busy(&self) -> bool {
        self.input.drag.get() != DragKind::None
            || self.input.menu_open.get()
            || self.menu.rename_box.borrow().is_some()
            || self.input.drop_hover.get()
    }

    // ---- Z-order: directly above the desktop -------------------------------------------------------------------

    /// Puts the shelf right above the desktop window. Normally that is the bottom of the z-order; after Show desktop
    /// (Win+D) the desktop is raised over everything, and the shelf must rise with it or it is covered.
    pub fn place_above_desktop(&self) {
        if !self.base.is_handle_created() {
            return;
        }
        let h = self.base.handle();
        let after = Self::above_desktop();
        if after == h {
            return;
        }
        Native::set_window_pos(h, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    /// The window to insert after so the shelf sits just above the desktop (Progman, and Shelves' icon layer).
    pub(crate) fn above_desktop() -> HWND {
        let floor = FLOOR.with(|f| f.borrow().clone());
        let progman = match floor {
            Some(f) => f(),
            None => Native::find_window("Progman"),
        };
        let prev = if progman.is_invalid() {
            HWND::default()
        } else {
            Native::get_window(progman, 3 /* GW_HWNDPREV */)
        };
        insert_after(progman, prev)
    }
    /// C# `Show()` / `Hide()` / `Close()` / `Visible` go through `base` (`ControlBase::show` etc.).
    pub fn visible(&self) -> bool {
        self.base.visible()
    }
}

/// `AboveDesktop`'s choice from the floor window and the window above it: no floor → HWND_BOTTOM; nothing above the
/// floor → HWND_TOP (0); else the window above it (inserting after it puts the shelf right above the floor).
fn insert_after(progman: HWND, prev: HWND) -> HWND {
    if progman.is_invalid() {
        return HWND_BOTTOM;
    }
    if prev.is_invalid() {
        HWND::default() /* HWND_TOP */
    } else {
        prev
    }
}

/// The roll's linear progress after `ms` milliseconds (0..1 over 150 ms).
fn roll_progress(ms: f64) -> f64 {
    (ms / ROLL_MS).min(1.0)
}

fn elapsed_ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

fn ms_between(a: Instant, b: Instant) -> f64 {
    b.saturating_duration_since(a).as_secs_f64() * 1000.0
}

impl Control for ShelfWindow {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn only_closed_by_app(&self) -> bool {
        true
    }
    /// C# `OnHandleCreated`: no Windows frame, drop target, render, z-order, hover timer.
    fn on_handle_created(&self) {
        let h = self.base.handle();
        // C# AllowDrop: WinForms registered its drop target in the base OnHandleCreated.
        let target: Weak<dyn DropTarget> = self.me.clone();
        let _ = crate::forms::dragdrop::register(h, target);
        Self::no_windows_frame(h);
        // The C# kept the cells laid out at the system DPI the constructor saw; lay them out again at the window's
        // own DPI now that it exists (the same on the main monitor).
        self.layout_items();
        self.render();
        self.place_above_desktop();
        self.hover.start();
    }
    /// C# `Dispose`: every timer stops, the portal watcher and the cached frame go, the drop target is revoked.
    fn on_handle_destroyed(&self) {
        self.tabs.tab_timer.stop();
        self.anim.stop();
        self.hover.stop();
        let frame = self.paint.open_frame.replace(None);
        drop(frame);
        let watcher = self.items.watcher.borrow_mut().take();
        drop(watcher);
        self.items.watched.replace(None);
        self.items.portal_timer.stop();
        crate::forms::dragdrop::revoke(self.base.handle());
    }
    /// WM_WINDOWPOSCHANGING (never come forward over app windows), WM_DPICHANGED (keep the bounds, re-layout at the new
    /// scale), then the shell menu messages (`ShellOps::handle_menu_message`).
    fn wnd_proc(&self, m: &mut Message) -> bool {
        match m.msg {
            WM_WINDOWPOSCHANGING => {
                if m.lparam.0 != 0 {
                    // SAFETY: WM_WINDOWPOSCHANGING carries a WINDOWPOS the system lets us change.
                    let wp = unsafe { &mut *(m.lparam.0 as *mut WINDOWPOS) };
                    if wp.flags.0 & SWP_NOZORDER == 0 {
                        // Never come forward over app windows (clicking a shelf would otherwise raise it).
                        let after = Self::above_desktop();
                        if after == m.hwnd {
                            wp.flags = SET_WINDOW_POS_FLAGS(wp.flags.0 | SWP_NOZORDER);
                        } else {
                            wp.hwndInsertAfter = after;
                        }
                    }
                }
            }
            WM_DPICHANGED => {
                // Keep our own bounds (the shelf's size is set in physical pixels); just redraw at the new scale.
                IconCache::forget(None);
                self.layout_items();
                self.apply();
                m.result = LRESULT(0);
                return true;
            }
            _ => {}
        }
        ShellOps::handle_menu_message(m)
    }
    fn on_mouse_enter(&self) {
        self.mouse_enter();
    }
    fn on_mouse_leave(&self) {
        self.mouse_leave();
    }
    fn on_mouse_down(&self, e: &MouseEventArgs) {
        self.mouse_down(e);
    }
    fn on_mouse_move(&self, e: &MouseEventArgs) {
        self.mouse_move(e);
    }
    fn on_mouse_up(&self, e: &MouseEventArgs) {
        self.mouse_up(e);
    }
    fn on_mouse_double_click(&self, e: &MouseEventArgs) {
        self.mouse_double_click(e);
    }
    fn on_mouse_wheel(&self, e: &MouseEventArgs) {
        self.mouse_wheel(e);
    }
    fn on_key_down(&self, e: &KeyEventArgs) {
        self.key_down(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_is_cubic_out() {
        assert_eq!(ShelfWindow::ease(0.0), 0.0);
        assert_eq!(ShelfWindow::ease(1.0), 1.0);
        assert!((ShelfWindow::ease(0.5) - 0.875).abs() < 1e-12);
    }

    #[test]
    fn roll_lasts_150_ms() {
        assert_eq!(roll_progress(0.0), 0.0);
        assert!((roll_progress(75.0) - 0.5).abs() < 1e-12);
        assert_eq!(roll_progress(150.0), 1.0);
        assert_eq!(roll_progress(400.0), 1.0);
    }

    #[test]
    fn inserts_right_above_the_floor() {
        let none = HWND::default();
        let progman = HWND(0x10 as _);
        let prev = HWND(0x20 as _);
        assert_eq!(insert_after(none, prev), HWND_BOTTOM);
        assert_eq!(insert_after(progman, none), HWND::default());
        assert_eq!(insert_after(progman, prev), prev);
    }
}
