//! `DesktopInput` (the low-level mouse hook over Explorer's desktop) and its `RubberBand`.

use crate::forms::{Callback, Control, ControlBase, CreateParams, Event, guard, invoke};
use crate::gfx::{Bitmap, Color, DashStyle, Graphics, Pen, PixelFormat, Point, Rect, RectF, SmoothingMode, SolidBrush};
use crate::interop::native::Native;
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT, SendInput,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetSystemMetrics, HHOOK, MSLLHOOKSTRUCT, SM_CXDOUBLECLK, SM_CYDOUBLECLK, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

/// C# `enum State { None, Pending, Drawing }`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PressState {
    #[default]
    None,
    Pending,
    Drawing,
}

thread_local! {
    /// The input the WH_MOUSE_LL callback serves (hooks have no user-data pointer).
    pub(crate) static HOOK_TARGET: RefCell<Weak<DesktopInput>> = const { RefCell::new(Weak::new()) };
}

/// Watches the mouse over the empty desktop with a low-level hook, without touching Explorer: a right-drag draws a new
/// shelf, a double-click hides everything. A plain right-click is held back and then replayed, so Explorer's own
/// desktop menu still opens.
///
/// Every event is raised through `forms::invoke` (deferred, UI thread), never inside the hook: the hook must return
/// fast (LowLevelHooksTimeout) and must not borrow anything another handler may hold (use `try_borrow`, Cells only).
pub struct DesktopInput {
    pub(crate) me: Weak<DesktopInput>,
    /// C# `emptyDesktop`: true when a point is on Explorer's desktop and on no icon (called inside the hook).
    pub(crate) empty_desktop: Box<dyn Fn(Point) -> bool>,
    pub(crate) hook: Cell<HHOOK>,
    pub(crate) state: Cell<PressState>,
    pub(crate) start: Cell<Point>,
    pub(crate) last_down: Cell<Point>,
    pub(crate) last_down_ticks: Cell<u64>,
    pub(crate) band: Rc<RubberBand>,
    pub(crate) pressed_at: Cell<Point>,
    pub(crate) pressed_on_desktop: Cell<bool>,
    pub(crate) pressed_on_icon: Cell<bool>,
    /// A box was drawn on the desktop (screen rectangle, and where the button was released).
    pub box_drawn: Event<(Rect, Point)>,
    /// A double-click on the empty desktop.
    pub desktop_double_click: Event<()>,
    /// The left button went up after being pressed on the desktop (an icon may have been dropped): icon drag, frozen
    /// (LockWindowUpdate taken), press point, release point.
    pub desktop_release: Event<(bool, bool, Point, Point)>,
    /// The left button went down on a desktop icon (a drag may follow).
    pub icon_pressed: Event<Point>,
    /// A plain right-click on the empty desktop (Explorer's menu opens there).
    pub desktop_right_click: Event<Point>,
    /// Set by the app: the desktop list view, frozen for the moment a dragged icon is dropped.
    pub list_view: Callback<(), HWND>,
    /// Set by the app: true while icons are shelved (only then is there anything to hide).
    pub any_shelved: Callback<(), bool>,
    /// Set by the app: true when a point is on Explorer's desktop at all (icon or not).
    pub is_desktop: Callback<Point, bool>,
    /// Set by the app: the theme for the rubber band.
    pub theme: Callback<(), Theme>,
}

impl DesktopInput {
    /// Marks the clicks we replay ("SHEL"), so the hook lets them through.
    pub const MAGIC: usize = 0x5348_454C;

    /// C# `new DesktopInput(invoker, emptyDesktop, hook)`: installs WH_MOUSE_LL when `hook` (not for --shots). The C#
    /// invoker control is `forms::invoke` here.
    pub fn new(empty_desktop: impl Fn(Point) -> bool + 'static, hook: bool) -> Rc<DesktopInput> {
        let input = Rc::new_cyclic(|me: &Weak<DesktopInput>| DesktopInput {
            me: me.clone(),
            empty_desktop: Box::new(empty_desktop),
            hook: Cell::new(HHOOK::default()),
            state: Cell::new(PressState::None),
            start: Cell::new(Point::EMPTY),
            last_down: Cell::new(Point::EMPTY),
            last_down_ticks: Cell::new(0),
            band: RubberBand::new(),
            pressed_at: Cell::new(Point::EMPTY),
            pressed_on_desktop: Cell::new(false),
            pressed_on_icon: Cell::new(false),
            box_drawn: Event::new(),
            desktop_double_click: Event::new(),
            desktop_release: Event::new(),
            icon_pressed: Event::new(),
            desktop_right_click: Event::new(),
            list_view: Callback::new(|_| HWND::default()),
            any_shelved: Callback::new(|_| false),
            is_desktop: Callback::new(|_| false),
            theme: Callback::new(|_| Theme::current()),
        });
        if hook {
            HOOK_TARGET.with(|t| *t.borrow_mut() = Rc::downgrade(&input));
            // Global (thread 0). The C# did not check the result: without the hook the desktop gestures are just absent.
            let hmod = unsafe { GetModuleHandleW(None) }.ok().map(|m| m.into());
            if let Ok(h) = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), hmod, 0) } {
                input.hook.set(h);
            }
        }
        input
    }
    /// Unhooks and closes the rubber band.
    pub fn dispose(&self) {
        let h = self.hook.replace(HHOOK::default());
        if !h.is_invalid() {
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
        HOOK_TARGET.with(|t| {
            if let Ok(mut t) = t.try_borrow_mut()
                && t.ptr_eq(&self.me)
            {
                *t = Weak::new();
            }
        });
        self.band.base.dispose();
    }
    fn call_next(&self, code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        let h = self.hook.get();
        unsafe { CallNextHookEx(if h.is_invalid() { None } else { Some(h) }, code, w, l) }
    }
    /// The hook body (called by `ll_mouse_proc` inside `forms::guard`).
    pub(crate) fn hook_proc(&self, code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code < 0 || l.0 == 0 {
            return self.call_next(code, w, l);
        }
        let info = unsafe { *(l.0 as *const MSLLHOOKSTRUCT) };
        if info.dwExtraInfo == Self::MAGIC {
            return self.call_next(code, w, l);
        }
        let pt = Point::new(info.pt.x, info.pt.y);
        match w.0 as u32 {
            WM_RBUTTONDOWN => {
                if self.state.get() == PressState::None && (self.empty_desktop)(pt) {
                    self.state.set(PressState::Pending);
                    self.start.set(pt);
                    return LRESULT(1);
                }
            }
            WM_MOUSEMOVE => {
                let start = self.start.get();
                if self.state.get() == PressState::Pending && ((pt.x - start.x).abs() > 6 || (pt.y - start.y).abs() > 6) {
                    self.state.set(PressState::Drawing);
                }
                if self.state.get() == PressState::Drawing {
                    let r = Self::rect(start, pt);
                    let me = self.me.clone();
                    invoke(move || {
                        if let Some(me) = me.upgrade() {
                            let t = me.theme.call(());
                            me.band.show(r, t);
                        }
                    });
                }
            }
            WM_RBUTTONUP => {
                if self.state.get() == PressState::Pending {
                    self.state.set(PressState::None);
                    // Not a drag after all: give Explorer its right-click back.
                    let at = self.start.get();
                    let me = self.me.clone();
                    invoke(move || {
                        if let Some(me) = me.upgrade() {
                            me.desktop_right_click.raise(&at);
                        }
                        DesktopInput::replay_right_click();
                    });
                    return LRESULT(1);
                }
                if self.state.get() == PressState::Drawing {
                    self.state.set(PressState::None);
                    let r = Self::rect(self.start.get(), pt);
                    let me = self.me.clone();
                    invoke(move || {
                        if let Some(me) = me.upgrade() {
                            me.band.base.hide();
                            me.box_drawn.raise(&(r, pt));
                        }
                    });
                    return LRESULT(1);
                }
            }
            WM_LBUTTONUP => {
                if self.pressed_on_desktop.get() {
                    self.pressed_on_desktop.set(false);
                    let pressed_at = self.pressed_at.get();
                    let dragged = (pt.x - pressed_at.x).abs() > 4 || (pt.y - pressed_at.y).abs() > 4;
                    // A drop is about to make Explorer pull hidden icons back on screen. Lock the list view's drawing
                    // first, so they never show. WM_SETREDRAW does not hold: Explorer turns drawing back on while it
                    // handles the drop. LockWindowUpdate takes effect at once and only we lift it.
                    let frozen = dragged && self.pressed_on_icon.get() && self.any_shelved.call(()) && {
                        let lv = self.list_view.call(());
                        !lv.is_invalid() && Native::lock_window_update(lv)
                    };
                    let from = pressed_at;
                    let to = pt;
                    let icon_drag = dragged && self.pressed_on_icon.get();
                    let me = self.me.clone();
                    invoke(move || {
                        if let Some(me) = me.upgrade() {
                            me.desktop_release.raise(&(icon_drag, frozen, from, to));
                        }
                    });
                }
            }
            WM_LBUTTONDOWN => {
                let on_desktop = self.is_desktop.call(pt);
                self.pressed_on_desktop.set(on_desktop);
                // An icon, not empty desktop: only dragging an icon ends in a drop that moves hidden icons.
                let on_icon = on_desktop && !(self.empty_desktop)(pt);
                self.pressed_on_icon.set(on_icon);
                self.pressed_at.set(pt);
                if on_icon {
                    let me = self.me.clone();
                    invoke(move || {
                        if let Some(me) = me.upgrade() {
                            me.icon_pressed.raise(&pt);
                        }
                    });
                }
                let now = crate::sys::env::tick_count64();
                let empty = (self.empty_desktop)(pt);
                let (dx, dy) = unsafe { (GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK)) };
                let last = self.last_down.get();
                if empty
                    && now.saturating_sub(self.last_down_ticks.get()) <= unsafe { GetDoubleClickTime() } as u64
                    && (pt.x - last.x).abs() <= dx
                    && (pt.y - last.y).abs() <= dy
                {
                    self.last_down_ticks.set(0);
                    let me = self.me.clone();
                    invoke(move || {
                        if let Some(me) = me.upgrade() {
                            me.desktop_double_click.fire();
                        }
                    });
                } else if empty {
                    self.last_down_ticks.set(now);
                    self.last_down.set(pt);
                } else {
                    self.last_down_ticks.set(0);
                }
            }
            _ => {}
        }
        self.call_next(code, w, l)
    }
    /// The rectangle between two corners.
    pub(crate) fn rect(a: Point, b: Point) -> Rect {
        Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
    }
    /// Sends the held-back right click again (marked with `MAGIC`), so Explorer opens its menu.
    pub(crate) fn replay_right_click() {
        let mouse = |flags: MOUSE_EVENT_FLAGS| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: DesktopInput::MAGIC } },
        };
        let inputs = [mouse(MOUSEEVENTF_RIGHTDOWN), mouse(MOUSEEVENTF_RIGHTUP)];
        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    }
}

/// The WH_MOUSE_LL callback: forwards to `HOOK_TARGET` inside `forms::guard`, then `CallNextHookEx`.
pub(crate) unsafe extern "system" fn ll_mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let target = HOOK_TARGET.with(|t| t.try_borrow().ok().and_then(|t| t.upgrade()));
    if let Some(t) = target {
        match guard(|| t.hook_proc(code, w, l)) {
            Some(r) => return r,
            // C# `catch (Exception ex) { Log.Error(ex); state = State.None; }` (the panic hook logged it).
            None => t.state.set(PressState::None),
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// The box shown while drawing a new shelf: a click-through, top-most layered window.
pub struct RubberBand {
    pub(crate) base: ControlBase,
}

impl RubberBand {
    /// C# `CreateParams` adds WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE.
    pub fn new() -> Rc<RubberBand> {
        // FormBorderStyle.None, ShowInTaskbar = false (tool window), TopMost; WS_EX_TRANSPARENT: clicks pass through.
        let params =
            CreateParams::popup().with_ex_style(WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST);
        let band = Rc::new_cyclic(|me: &Weak<RubberBand>| RubberBand { base: ControlBase::new_form(me.clone(), params) });
        band.base.set_show_without_activation(true);
        band
    }
    /// Draws the box (accent outline over a faint fill, rounded) at a screen rectangle and shows it.
    pub fn show(&self, r: Rect, t: Theme) {
        if r.width < 2 || r.height < 2 {
            return;
        }
        if !self.base.visible() {
            self.base.set_bounds(r);
            self.base.show();
        }
        let Some(bmp) = Bitmap::try_new(r.width, r.height, PixelFormat::Format32bppPArgb) else { return };
        {
            let mut g = Graphics::from_image(&bmp);
            g.set_smoothing_mode(SmoothingMode::AntiAlias);
            let s = self.base.scale();
            let path = Art::round_rect(RectF::new(1.0, 1.0, (r.width - 2) as f32, (r.height - 2) as f32), 8.0 * s);
            let fill = SolidBrush::new(Color::with_alpha(60, t.accent()));
            let pen = Pen::new(Color::with_alpha(220, t.accent()), 2.0 * s);
            pen.set_dash_style(DashStyle::Dash);
            g.fill_path(&fill, &path);
            g.draw_path(&pen, &path);
        }
        Native::push_layered(self.base.handle(), &bmp, r.x, r.y, 255);
    }
}

impl Control for RubberBand {
    fn base(&self) -> &ControlBase {
        &self.base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_spans_two_corners_in_any_order() {
        assert_eq!(DesktopInput::rect(Point::new(10, 20), Point::new(4, 30)), Rect::new(4, 20, 6, 10));
        assert_eq!(DesktopInput::rect(Point::new(4, 30), Point::new(10, 20)), Rect::new(4, 20, 6, 10));
    }

    #[test]
    fn magic_spells_shel() {
        assert_eq!(&(DesktopInput::MAGIC as u32).to_be_bytes(), b"SHEL");
    }
}
