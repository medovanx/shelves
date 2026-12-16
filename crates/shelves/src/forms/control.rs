//! The WinForms `Control`/`Form` replacement: window creation, the shared window procedure, and the default handling
//! that turns raw messages into WinForms-style overrides (`on_paint`, `on_mouse_down`, `on_click`, `on_key_down`...).
//!
//! # Pattern
//! ```ignore
//! pub struct ToggleSwitch { me: Weak<ToggleSwitch>, base: ControlBase, on: Cell<bool>, pub checked_changed: Event<()> }
//! impl ToggleSwitch {
//!     pub fn new() -> Rc<ToggleSwitch> {
//!         Rc::new_cyclic(|me: &Weak<ToggleSwitch>| ToggleSwitch { me: me.clone(), base: ControlBase::new(me.clone()), .. })
//!     }
//! }
//! impl Control for ToggleSwitch {
//!     fn base(&self) -> &ControlBase { &self.base }
//!     fn on_paint(&self, e: &mut PaintEventArgs) { .. }
//! }
//! // parent.base().add_child(&(switch.clone() as Rc<dyn Control>));
//! ```
//! The window keeps its object alive (a strong `Rc` in a thread-local map) from `WM_NCCREATE` to `WM_NCDESTROY`; the
//! object keeps only a `Weak` to itself (`me`) for closures. Handlers run inside [`super::app::guard`].
//!
//! # Reentrancy
//! Never hold a `RefCell` borrow across a call that can run messages: any Win32 call that sends messages
//! (`SetWindowPos`, `ShowWindow`, `SetFocus`, `DestroyWindow`, `SendMessage`...), any COM call, any modal UI, any
//! `Event::raise`, and any method of another control. Copy what you need out, drop the borrow, then call.

use super::event::Event;
use super::keys::{Cursor, KeyEventArgs, KeyPressEventArgs, Keys, MouseButtons, MouseEventArgs, modifier_keys};
use super::screen;
use crate::gfx::{Color, Font, FontStyle, Graphics, Point, Rect, Size};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetCapture, GetFocus, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_SPACE,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// A raw message for [`Control::wnd_proc`] (C# `ref Message m`): set `result` and return true to stop default handling.
pub struct Message {
    pub hwnd: HWND,
    pub msg: u32,
    pub wparam: WPARAM,
    pub lparam: LPARAM,
    pub result: LRESULT,
}

/// C# `PaintEventArgs`.
pub struct PaintEventArgs<'a> {
    pub graphics: &'a mut Graphics,
}

/// The font a control asked for (C# `Font` property values): resolved to a [`Font`] at the control's DPI.
#[derive(Clone, Debug, PartialEq)]
pub struct FontSpec {
    pub family: String,
    pub size: f32,
    /// True for point sizes (`new Font(name, 9f)`), false for pixels (`GraphicsUnit.Pixel`).
    pub points: bool,
    pub style: FontStyle,
}

impl FontSpec {
    pub fn points(family: &str, size: f32) -> FontSpec {
        FontSpec { family: family.into(), size, points: true, style: FontStyle::REGULAR }
    }
    pub fn pixels(family: &str, size: f32) -> FontSpec {
        FontSpec { family: family.into(), size, points: false, style: FontStyle::REGULAR }
    }
    /// The font at a DPI.
    pub fn resolve(&self, dpi: u32) -> Font {
        if self.points {
            Font::from_points(&self.family, self.size, self.style, dpi)
        } else {
            Font::new(&self.family, self.size, self.style)
        }
    }
    /// WinForms' default control font (`SystemFonts.MessageBoxFont`): Segoe UI 9 pt.
    pub fn default_font() -> FontSpec {
        FontSpec::points("Segoe UI", 9.0)
    }
}

/// Which window class a control is made from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowClass {
    /// Our class (CS_DBLCLKS), messages go to the [`Control`].
    Standard,
    /// Our class with CS_DROPSHADOW (popups).
    DropShadow,
    /// A system class (e.g. "EDIT"), subclassed so the [`Control`] sees its messages first.
    Native(&'static str),
}

/// C# `CreateParams`: class, styles and extended styles used when the window is made.
#[derive(Clone, Debug)]
pub struct CreateParams {
    pub class: WindowClass,
    pub style: WINDOW_STYLE,
    pub ex_style: WINDOW_EX_STYLE,
}

impl CreateParams {
    /// A child control (WS_CHILD | WS_CLIPSIBLINGS).
    pub fn child() -> CreateParams {
        CreateParams { class: WindowClass::Standard, style: WS_CHILD | WS_CLIPSIBLINGS, ex_style: WINDOW_EX_STYLE(0) }
    }
    /// A borderless top-level window (C# `FormBorderStyle.None`, `ShowInTaskbar = false` adds WS_EX_TOOLWINDOW).
    pub fn popup() -> CreateParams {
        CreateParams { class: WindowClass::Standard, style: WS_POPUP | WS_CLIPCHILDREN, ex_style: WINDOW_EX_STYLE(0) }
    }
    /// A captioned top-level window (C# `FormBorderStyle.FixedSingle`, `MaximizeBox = false`).
    pub fn fixed_dialog() -> CreateParams {
        CreateParams {
            class: WindowClass::Standard,
            style: WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_BORDER | WS_CLIPCHILDREN,
            ex_style: WS_EX_APPWINDOW | WS_EX_CONTROLPARENT,
        }
    }
    /// The shelves', layers' and ghosts' window: borderless, layered, no taskbar button (WS_EX_TOOLWINDOW|WS_EX_LAYERED).
    pub fn layered_tool() -> CreateParams {
        CreateParams { class: WindowClass::Standard, style: WS_POPUP, ex_style: WS_EX_TOOLWINDOW | WS_EX_LAYERED }
    }
    /// A window that sits on the desktop (a shelf or a desktop layer): a [`layered_tool`](Self::layered_tool) that
    /// Windows never activates on its own (WS_EX_NOACTIVATE). Minimizing or closing an app would otherwise hand the
    /// focus to it, and the taskbar then takes the next click on that app's button as "activate", not "minimize".
    /// The window activates itself when clicked (see [`ControlBase::set_activate_on_press`]).
    pub fn desktop_tool() -> CreateParams {
        CreateParams::layered_tool().with_ex_style(WS_EX_NOACTIVATE)
    }
    pub fn with_style(mut self, s: WINDOW_STYLE) -> CreateParams {
        self.style |= s;
        self
    }
    pub fn with_ex_style(mut self, s: WINDOW_EX_STYLE) -> CreateParams {
        self.ex_style |= s;
        self
    }
    pub fn with_class(mut self, c: WindowClass) -> CreateParams {
        self.class = c;
        self
    }
    pub fn is_child(&self) -> bool {
        self.style.contains(WS_CHILD)
    }
}

/// Everything a WinForms `Control` keeps, behind cells so every method takes `&self`.
pub struct ControlBase {
    owner: Weak<dyn Control>,
    hwnd: Cell<HWND>,
    params: RefCell<CreateParams>,
    parent: Cell<HWND>,
    bounds: Cell<Rect>,
    text: RefCell<String>,
    font: RefCell<Option<FontSpec>>,
    /// The resolved font, keyed by DPI and the spec it came from (an inherited spec changes with the parent's).
    font_cache: RefCell<Option<(u32, FontSpec, Rc<Font>)>>,
    back_color: Cell<Option<Color>>,
    fore_color: Cell<Option<Color>>,
    cursor: Cell<Cursor>,
    rtl: Cell<Option<bool>>,
    visible: Cell<bool>,
    enabled: Cell<bool>,
    tab_stop: Cell<bool>,
    selectable: Cell<bool>,
    resize_redraw: Cell<bool>,
    double_buffered: Cell<bool>,
    show_without_activation: Cell<bool>,
    activate_on_press: Cell<bool>,
    no_activate_on_click: Cell<bool>,
    /// WinForms' `UICuesStates.FocusMask` is set: a WM_UPDATEUISTATE about focus cues reached this control, or
    /// `show_focus_cues` already decided them.
    focus_cues_known: Cell<bool>,
    is_button: Cell<bool>,
    is_default_button: Cell<bool>,
    dialog_keys: Cell<bool>,
    disposed: Cell<bool>,
    shown_once: Cell<bool>,
    dpi: Cell<u32>,
    id: Cell<u16>,
    icon: Cell<HICON>,
    tag: RefCell<String>,
    accept_button: RefCell<Option<Weak<dyn Control>>>,
    cancel_button: RefCell<Option<Weak<dyn Control>>>,
    pending_children: RefCell<Vec<Rc<dyn Control>>>,
    mouse_inside: Cell<bool>,
    mouse_pressed: Cell<bool>,
    double_click_fired: Cell<bool>,
    /// C# `Click` (mouse with any button, or keyboard on a button).
    pub click: Event<MouseEventArgs>,
    /// C# `DoubleClick`.
    pub double_click: Event<MouseEventArgs>,
    /// C# `MouseWheel` (set `handled` to keep it from the parent).
    pub mouse_wheel: Event<MouseEventArgs>,
    /// C# `KeyDown` (after `on_key_down`).
    pub key_down: Event<KeyEventArgs>,
    /// C# `KeyPress`.
    pub key_press: Event<KeyPressEventArgs>,
    /// C# `TextChanged`.
    pub text_changed: Event<()>,
    /// C# `GotFocus` / `Enter`.
    pub got_focus: Event<()>,
    /// C# `LostFocus` / `Leave`.
    pub lost_focus: Event<()>,
    /// C# `VisibleChanged`.
    pub visible_changed: Event<()>,
    /// C# `Form.Shown` (after the first `show`).
    pub shown: Event<()>,
    /// C# `Form.FormClosed` (after a `close` that was not cancelled).
    pub closed: Event<()>,
}

/// A WinForms control or form. Implement `base` and the overrides you need; everything else has WinForms' defaults.
pub trait Control: Any {
    fn base(&self) -> &ControlBase;

    /// C# `WndProc` override: sees every message first. Return true (with `m.result`) to skip default handling.
    fn wnd_proc(&self, _m: &mut Message) -> bool {
        false
    }
    fn on_handle_created(&self) {}
    fn on_handle_destroyed(&self) {}
    /// C# `OnPaintBackground`: by default fills with `BackColor`, or with the colour behind (see `ControlBase::backdrop`).
    fn on_paint_background(&self, e: &mut PaintEventArgs) {
        let b = self.base();
        let c = match b.back_color() {
            Some(c) if c.is_opaque() => c,
            _ => b.backdrop(Color::from_rgb(240, 240, 240)),
        };
        e.graphics.clear(c);
    }
    /// C# `OnPaint` (double-buffered; WM_ERASEBKGND is ignored).
    fn on_paint(&self, _e: &mut PaintEventArgs) {}
    fn on_mouse_enter(&self) {}
    fn on_mouse_leave(&self) {}
    fn on_mouse_move(&self, _e: &MouseEventArgs) {}
    fn on_mouse_down(&self, _e: &MouseEventArgs) {}
    fn on_mouse_up(&self, _e: &MouseEventArgs) {}
    /// C# `OnClick`: any mouse button released over the control (not the second click of a double-click), or the
    /// keyboard on a button (`button` NONE).
    fn on_click(&self, _e: &MouseEventArgs) {}
    /// C# `OnMouseClick` (mouse only, after `on_click`).
    fn on_mouse_click(&self, _e: &MouseEventArgs) {}
    fn on_double_click(&self, _e: &MouseEventArgs) {}
    fn on_mouse_double_click(&self, _e: &MouseEventArgs) {}
    /// C# `OnMouseWheel`; unless `e.handled` is set the message goes on to the parent (scrolling panels).
    fn on_mouse_wheel(&self, _e: &MouseEventArgs) {}
    /// C# `IsInputKey`: keys the control wants that dialog navigation would take (arrows, Enter, Tab, Esc).
    fn is_input_key(&self, _key: Keys) -> bool {
        false
    }
    fn on_key_down(&self, _e: &KeyEventArgs) {}
    fn on_key_up(&self, _e: &KeyEventArgs) {}
    fn on_key_press(&self, _e: &KeyPressEventArgs) {}
    fn on_got_focus(&self) {}
    fn on_lost_focus(&self) {}
    fn on_enabled_changed(&self) {}
    fn on_visible_changed(&self) {}
    fn on_size_changed(&self) {}
    /// C# `OnLayout` (after creation and on every resize).
    fn on_layout(&self) {}
    /// The window moved to a monitor with another DPI (top-level: before the default resize to Windows' suggestion;
    /// children: after the parent's).
    fn on_dpi_changed(&self, _old_dpi: u32, _new_dpi: u32) {}
    fn on_text_changed(&self) {}
    /// C# `OnFormClosing`: return false to cancel the close.
    fn on_closing(&self) -> bool {
        true
    }
    fn on_closed(&self) {}
    /// True for windows only the app itself may close (shelves, desktop layers): a WM_CLOSE from outside, such as
    /// `taskkill` without /F, is ignored, so the desktop is never left half drawn with icons hidden.
    fn only_closed_by_app(&self) -> bool {
        false
    }
    /// A notification reflected from the parent (C# `OCM_COMMAND`): EDIT's EN_CHANGE..., or BN_CLICKED (0) when the
    /// dialog manager clicks a button. Buttons ([`ControlBase::set_is_button`]) are clicked by default.
    fn on_command(&self, _code: u32) {}
    /// Reflected WM_CTLCOLOR* for native children (EDIT): set colours on `hdc` and return the background brush.
    fn on_ctl_color(&self, _hdc: HDC) -> Option<HBRUSH> {
        None
    }
}

impl dyn Control {
    /// Downcast (C# `is ThemedButton b`).
    pub fn downcast_ref<T: Control>(&self) -> Option<&T> {
        (self as &dyn Any).downcast_ref::<T>()
    }
}

thread_local! {
    static MAP: RefCell<HashMap<isize, Rc<dyn Control>>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<Vec<Rc<dyn Control>>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: Cell<u16> = const { Cell::new(100) };
    /// Set while [`ControlBase::close`] sends WM_CLOSE, telling an app-made close from one sent by another program.
    static CLOSING: Cell<bool> = const { Cell::new(false) };
}

const CLASS_STANDARD: PCWSTR = w!("ShelvesWindow");
const CLASS_SHADOW: PCWSTR = w!("ShelvesDropShadow");

/// Registers the window classes (from `app::init`).
pub(crate) fn register_classes() {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        for (name, style) in [(CLASS_STANDARD, CS_DBLCLKS), (CLASS_SHADOW, CS_DBLCLKS | CS_DROPSHADOW)] {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style,
                lpfnWndProc: Some(shared_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    }
}

/// The control that owns a window of ours, if any (C# `Control.FromHandle`).
pub fn control_from_hwnd(hwnd: HWND) -> Option<Rc<dyn Control>> {
    MAP.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned())
}

impl ControlBase {
    fn with(owner: Weak<dyn Control>, params: CreateParams) -> ControlBase {
        let top = !params.is_child();
        ControlBase {
            owner,
            hwnd: Cell::new(HWND::default()),
            params: RefCell::new(params),
            parent: Cell::new(HWND::default()),
            bounds: Cell::new(Rect::new(0, 0, 100, 100)),
            text: RefCell::new(String::new()),
            font: RefCell::new(None),
            font_cache: RefCell::new(None),
            back_color: Cell::new(None),
            fore_color: Cell::new(None),
            cursor: Cell::new(Cursor::Default),
            rtl: Cell::new(None),
            visible: Cell::new(!top),
            enabled: Cell::new(true),
            tab_stop: Cell::new(false),
            selectable: Cell::new(false),
            resize_redraw: Cell::new(false),
            double_buffered: Cell::new(true),
            show_without_activation: Cell::new(false),
            activate_on_press: Cell::new(false),
            no_activate_on_click: Cell::new(false),
            focus_cues_known: Cell::new(false),
            is_button: Cell::new(false),
            is_default_button: Cell::new(false),
            dialog_keys: Cell::new(false),
            disposed: Cell::new(false),
            shown_once: Cell::new(false),
            dpi: Cell::new(0),
            id: Cell::new(NEXT_ID.with(|n| {
                let v = n.get();
                n.set(v.wrapping_add(1).max(100));
                v
            })),
            icon: Cell::new(HICON::default()),
            tag: RefCell::new(String::new()),
            accept_button: RefCell::new(None),
            cancel_button: RefCell::new(None),
            pending_children: RefCell::new(Vec::new()),
            mouse_inside: Cell::new(false),
            mouse_pressed: Cell::new(false),
            double_click_fired: Cell::new(false),
            click: Event::new(),
            double_click: Event::new(),
            mouse_wheel: Event::new(),
            key_down: Event::new(),
            key_press: Event::new(),
            text_changed: Event::new(),
            got_focus: Event::new(),
            lost_focus: Event::new(),
            visible_changed: Event::new(),
            shown: Event::new(),
            closed: Event::new(),
        }
    }
    /// A child control of our own class (C# `new Control()`), made when added to a parent with a window.
    pub fn new(owner: Weak<dyn Control>) -> ControlBase {
        ControlBase::with(owner, CreateParams::child())
    }
    /// A top-level window (C# `new Form()`) with these create params; made on `show` or `create_handle`.
    pub fn new_form(owner: Weak<dyn Control>, params: CreateParams) -> ControlBase {
        ControlBase::with(owner, params)
    }
    /// A child made from a system class (e.g. `"EDIT"`), subclassed; `style` is added to WS_CHILD.
    pub fn new_native(owner: Weak<dyn Control>, class: &'static str, style: WINDOW_STYLE, ex_style: WINDOW_EX_STYLE) -> ControlBase {
        let p = CreateParams::child().with_class(WindowClass::Native(class)).with_style(style).with_ex_style(ex_style);
        ControlBase::with(owner, p)
    }

    // ---- Handle ------------------------------------------------------------------------------------------------

    /// C# `Handle` (zero until made).
    pub fn handle(&self) -> HWND {
        self.hwnd.get()
    }
    /// C# `IsHandleCreated`.
    pub fn is_handle_created(&self) -> bool {
        !self.hwnd.get().is_invalid()
    }
    /// C# `IsDisposed`.
    pub fn is_disposed(&self) -> bool {
        self.disposed.get()
    }
    /// C# `CreateControl()`: makes the window now (a child needs its parent's window first). False on failure.
    pub fn create_handle(&self) -> bool {
        if self.is_handle_created() {
            return true;
        }
        if self.disposed.get() {
            return false;
        }
        match self.owner.upgrade() {
            Some(rc) => create_window(&rc),
            None => false,
        }
    }
    /// C# `Dispose()`: destroys the window (no closing events) and marks the control disposed.
    pub fn dispose(&self) {
        self.disposed.set(true);
        let h = self.hwnd.get();
        if !h.is_invalid() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        self.pending_children.borrow_mut().clear();
    }
    /// Mutates the create params (before the window exists; later changes to styles need `SetWindowLongPtr`).
    pub fn set_create_params(&self, f: impl FnOnce(&mut CreateParams)) {
        f(&mut self.params.borrow_mut());
    }
    /// The parent's control, if it is one of ours.
    pub fn parent(&self) -> Option<Rc<dyn Control>> {
        let p = self.parent.get();
        if p.is_invalid() { None } else { control_from_hwnd(p) }
    }
    /// C# `parent.Controls.Add(child)`: the child's window is made now if this one exists, else when it is made.
    pub fn add_child(&self, child: &Rc<dyn Control>) {
        let cb = child.base();
        if self.is_handle_created() {
            cb.parent.set(self.handle());
            if cb.is_handle_created() {
                unsafe {
                    let _ = SetParent(cb.handle(), Some(self.handle()));
                }
            } else {
                create_window(child);
            }
        } else {
            self.pending_children.borrow_mut().push(child.clone());
        }
    }
    /// C# `Form.Owner = owner` / `Show(owner)` for a top-level window (set before it is made).
    pub fn set_owner(&self, owner: HWND) {
        self.parent.set(owner);
        if self.is_handle_created() {
            unsafe { SetWindowLongPtrW(self.handle(), GWLP_HWNDPARENT, owner.0 as isize) };
        }
    }
    /// C# `Tag` as the app used it (a string marker such as "dim" for Styler).
    pub fn tag(&self) -> String {
        self.tag.borrow().clone()
    }
    pub fn set_tag(&self, t: &str) {
        *self.tag.borrow_mut() = t.to_string();
    }

    // ---- Geometry ----------------------------------------------------------------------------------------------

    /// C# `Bounds`: parent client coordinates for children, screen coordinates for top-level windows.
    pub fn bounds(&self) -> Rect {
        self.bounds.get()
    }
    pub fn set_bounds(&self, r: Rect) {
        self.bounds.set(r);
        let h = self.handle();
        if !h.is_invalid() {
            unsafe {
                let _ = SetWindowPos(h, None, r.x, r.y, r.width, r.height, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
    pub fn set_location(&self, p: Point) {
        let b = self.bounds.get();
        self.set_bounds(Rect::new(p.x, p.y, b.width, b.height));
    }
    pub fn size(&self) -> Size {
        self.bounds.get().size()
    }
    pub fn set_size(&self, s: Size) {
        let b = self.bounds.get();
        self.set_bounds(Rect::new(b.x, b.y, s.width, s.height));
    }
    pub fn width(&self) -> i32 {
        self.bounds.get().width
    }
    pub fn height(&self) -> i32 {
        self.bounds.get().height
    }
    pub fn set_width(&self, w: i32) {
        let b = self.bounds.get();
        self.set_bounds(Rect::new(b.x, b.y, w, b.height));
    }
    pub fn set_height(&self, h: i32) {
        let b = self.bounds.get();
        self.set_bounds(Rect::new(b.x, b.y, b.width, h));
    }
    /// C# `ClientSize` (the window size for borderless windows).
    pub fn client_size(&self) -> Size {
        let h = self.handle();
        if h.is_invalid() {
            return self.size();
        }
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(h, &mut r);
        }
        Size::new(r.right - r.left, r.bottom - r.top)
    }
    /// C# `ClientSize = size` for a captioned window (the outer size is computed for the style and DPI).
    pub fn set_client_size(&self, s: Size) {
        let p = self.params.borrow().clone();
        let mut r = RECT { left: 0, top: 0, right: s.width, bottom: s.height };
        let dpi = self.device_dpi();
        unsafe {
            let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut r, p.style, false, p.ex_style, dpi);
        }
        self.set_size(Size::new(r.right - r.left, r.bottom - r.top));
    }
    /// C# `ClientRectangle`.
    pub fn client_rectangle(&self) -> Rect {
        let s = self.client_size();
        Rect::new(0, 0, s.width, s.height)
    }
    /// C# `PointToScreen`.
    pub fn point_to_screen(&self, p: Point) -> Point {
        let mut pt = p.to_win();
        unsafe {
            let _ = ClientToScreen(self.handle(), &mut pt);
        }
        Point::from_win(pt)
    }
    /// C# `PointToClient`.
    pub fn point_to_client(&self, p: Point) -> Point {
        let mut pt = p.to_win();
        unsafe {
            let _ = ScreenToClient(self.handle(), &mut pt);
        }
        Point::from_win(pt)
    }
    /// C# `RectangleToScreen`.
    pub fn rectangle_to_screen(&self, r: Rect) -> Rect {
        let p = self.point_to_screen(r.location());
        Rect::new(p.x, p.y, r.width, r.height)
    }

    // ---- Look --------------------------------------------------------------------------------------------------

    /// C# `Text`.
    pub fn text(&self) -> String {
        let h = self.handle();
        if !h.is_invalid() && matches!(self.params.borrow().class, WindowClass::Native(_)) {
            return window_text(h);
        }
        self.text.borrow().clone()
    }
    /// C# `Text = value`: stored, sent to the window (caption, EDIT text), repaints and raises `text_changed`.
    pub fn set_text(&self, s: &str) {
        let native = matches!(self.params.borrow().class, WindowClass::Native(_));
        if !native && *self.text.borrow() == s {
            return;
        }
        *self.text.borrow_mut() = s.to_string();
        let h = self.handle();
        if !h.is_invalid() {
            let w: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                let _ = SetWindowTextW(h, PCWSTR(w.as_ptr()));
            }
            if native {
                // The control's own change notification (EN_CHANGE) raises text_changed.
                return;
            }
            self.invalidate();
        }
        if let Some(o) = self.owner.upgrade() {
            o.on_text_changed();
        }
        self.text_changed.fire();
    }
    /// C# `Font = ...` (None = inherit the parent's).
    pub fn set_font(&self, f: Option<FontSpec>) {
        *self.font.borrow_mut() = f;
        *self.font_cache.borrow_mut() = None;
        self.apply_native_font();
        self.invalidate();
    }
    /// The font asked for: own, else the parent's, else Segoe UI 9 pt.
    pub fn font_spec(&self) -> FontSpec {
        if let Some(f) = self.font.borrow().clone() {
            return f;
        }
        match self.parent() {
            Some(p) => p.base().font_spec(),
            None => FontSpec::default_font(),
        }
    }
    /// C# `Font`, at this control's DPI (cached until the font, the inherited font or the DPI changes: WinForms
    /// re-reads an inherited font when the control gets a parent or the parent's font changes).
    pub fn font(&self) -> Rc<Font> {
        let dpi = self.device_dpi();
        let spec = self.font_spec();
        if let Some((d, s, f)) = self.font_cache.borrow().as_ref()
            && *d == dpi
            && *s == spec
        {
            return f.clone();
        }
        let f = Rc::new(spec.resolve(dpi));
        *self.font_cache.borrow_mut() = Some((dpi, spec, f.clone()));
        f
    }
    fn apply_native_font(&self) {
        let h = self.handle();
        if !h.is_invalid() && matches!(self.params.borrow().class, WindowClass::Native(_)) {
            let f = self.font();
            unsafe { SendMessageW(h, WM_SETFONT, Some(WPARAM(f.hfont().0 as usize)), Some(LPARAM(1))) };
        }
    }
    /// C# `BackColor` (None = transparent / inherit).
    pub fn back_color(&self) -> Option<Color> {
        self.back_color.get()
    }
    pub fn set_back_color(&self, c: Option<Color>) {
        self.back_color.set(c);
        self.invalidate();
    }
    /// C# `ForeColor` (None = inherit the parent's, else black).
    pub fn fore_color(&self) -> Color {
        if let Some(c) = self.fore_color.get() {
            return c;
        }
        match self.parent() {
            Some(p) => p.base().fore_color(),
            None => Color::BLACK,
        }
    }
    pub fn set_fore_color(&self, c: Option<Color>) {
        self.fore_color.set(c);
        self.invalidate();
    }
    /// C# `Styler.Backdrop(c, fallback)`'s walk: the first opaque `BackColor` among the ancestors, else `fallback`.
    pub fn backdrop(&self, fallback: Color) -> Color {
        let mut p = self.parent();
        while let Some(c) = p {
            if let Some(col) = c.base().back_color()
                && col.is_opaque()
            {
                return col;
            }
            p = c.base().parent();
        }
        fallback
    }
    pub fn set_cursor(&self, c: Cursor) {
        let changed = self.cursor.replace(c) != c;
        // Like WinForms, a cursor change under the mouse shows at once.
        if changed && self.mouse_inside.get() {
            c.set_current();
        }
    }
    /// C# `RightToLeft == Yes` (inherited from the parent when not set).
    pub fn right_to_left(&self) -> bool {
        if let Some(v) = self.rtl.get() {
            return v;
        }
        self.parent().map(|p| p.base().right_to_left()).unwrap_or(false)
    }
    pub fn set_right_to_left(&self, rtl: Option<bool>) {
        self.rtl.set(rtl);
        self.invalidate();
    }

    // ---- State -------------------------------------------------------------------------------------------------

    /// C# `Visible`: really on screen (this window and its parents) once made; the requested value before.
    pub fn visible(&self) -> bool {
        let h = self.handle();
        if h.is_invalid() { self.visible.get() } else { unsafe { IsWindowVisible(h).as_bool() } }
    }
    /// C# `Visible = value`. A top-level window is made on first show.
    pub fn set_visible(&self, v: bool) {
        if v {
            self.show();
        } else {
            self.hide();
        }
    }
    /// C# `Show()`: makes the window if needed and shows it (without activating it if `show_without_activation`).
    pub fn show(&self) {
        self.visible.set(true);
        if !self.is_handle_created() {
            let top = !self.params.borrow().is_child();
            if top || !self.parent.get().is_invalid() {
                self.create_handle();
            }
        }
        let h = self.handle();
        if h.is_invalid() {
            return;
        }
        let cmd = if self.show_without_activation.get() { SW_SHOWNOACTIVATE } else { SW_SHOW };
        let was = unsafe { IsWindowVisible(h).as_bool() };
        unsafe {
            let _ = ShowWindow(h, cmd);
        }
        if !was {
            self.notify_visible_changed();
        }
        if !self.shown_once.replace(true) && !self.params.borrow().is_child() {
            self.shown.fire();
        }
    }
    /// C# `Hide()`.
    pub fn hide(&self) {
        self.visible.set(false);
        let h = self.handle();
        if h.is_invalid() {
            return;
        }
        let was = unsafe { IsWindowVisible(h).as_bool() };
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
        if was {
            self.notify_visible_changed();
        }
    }
    fn notify_visible_changed(&self) {
        if let Some(o) = self.owner.upgrade() {
            o.on_visible_changed();
            o.base().visible_changed.fire();
        }
        // WinForms tells children too (OnParentVisibleChanged).
        for child in child_controls(self.handle()) {
            child.on_visible_changed();
            child.base().visible_changed.fire();
        }
    }
    /// C# `Enabled`.
    pub fn enabled(&self) -> bool {
        let h = self.handle();
        if h.is_invalid() { self.enabled.get() } else { unsafe { IsWindowEnabled(h).as_bool() } }
    }
    pub fn set_enabled(&self, on: bool) {
        let was = self.enabled.replace(on);
        let h = self.handle();
        if !h.is_invalid() {
            unsafe {
                let _ = EnableWindow(h, on);
            }
        } else if was != on
            && let Some(o) = self.owner.upgrade()
        {
            o.on_enabled_changed();
        }
    }
    /// C# `Focused`.
    pub fn focused(&self) -> bool {
        let h = self.handle();
        !h.is_invalid() && unsafe { GetFocus() } == h
    }
    /// C# `ContainsFocus`.
    pub fn contains_focus(&self) -> bool {
        let h = self.handle();
        let f = unsafe { GetFocus() };
        !h.is_invalid() && !f.is_invalid() && (f == h || unsafe { IsChild(h, f).as_bool() })
    }
    /// C# `Focus()`.
    pub fn focus(&self) -> bool {
        let h = self.handle();
        !h.is_invalid() && unsafe { SetFocus(Some(h)) }.is_ok()
    }
    pub fn set_capture(&self, on: bool) {
        let h = self.handle();
        if h.is_invalid() {
            return;
        }
        unsafe {
            if on {
                SetCapture(h);
            } else if GetCapture() == h {
                let _ = ReleaseCapture();
            }
        }
    }
    /// C# `TabStop` (WS_TABSTOP: Tab reaches the control in a dialog window).
    pub fn set_tab_stop(&self, on: bool) {
        self.tab_stop.set(on);
        self.update_style(WS_TABSTOP, on);
    }
    /// C# `ControlStyles.Selectable`: a left click focuses the control.
    pub fn set_selectable(&self, on: bool) {
        self.selectable.set(on);
    }
    /// C# `ControlStyles.ResizeRedraw`.
    pub fn set_resize_redraw(&self, on: bool) {
        self.resize_redraw.set(on);
    }
    /// C# `ShowWithoutActivation => true`.
    pub fn set_show_without_activation(&self, on: bool) {
        self.show_without_activation.set(on);
    }
    /// A mouse button pressed on the window makes it the foreground window, as a click on any normal window does
    /// (needed with WS_EX_NOACTIVATE, which turns that off along with the activation Windows does on its own).
    pub fn set_activate_on_press(&self, on: bool) {
        self.activate_on_press.set(on);
    }
    /// Clicking the window does not activate it (WM_MOUSEACTIVATE answers MA_NOACTIVATE).
    pub fn set_no_activate_on_click(&self, on: bool) {
        self.no_activate_on_click.set(on);
    }
    /// Button semantics: Space clicks, the dialog manager's Enter clicks, focus cues as a push button.
    pub fn set_is_button(&self, on: bool) {
        self.is_button.set(on);
    }
    /// Marks the form's default button (C# `AcceptButton` draws as the default push button).
    pub fn set_is_default_button(&self, on: bool) {
        self.is_default_button.set(on);
    }
    /// C# `ShowFocusCues`: the window shows focus rectangles (after keyboard use, WM_UPDATEUISTATE).
    /// Until the window has heard about focus cues, WinForms decides them on first use: hidden, unless Windows is set
    /// to always underline access keys, and it tells the whole window so (WM_CHANGEUISTATE UIS_SET to the top level).
    /// Keyboard use (Tab, arrows in a dialog) clears the flag again through IsDialogMessage.
    pub fn show_focus_cues(&self) -> bool {
        let h = self.handle();
        if h.is_invalid() {
            return false;
        }
        if !self.focus_cues_known.replace(true) {
            let mut always: windows::core::BOOL = false.into();
            let got = unsafe {
                SystemParametersInfoW(SPI_GETKEYBOARDCUES, 0, Some(&mut always as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
            };
            if got.is_err() || !always.as_bool() {
                let root = unsafe { GetAncestor(h, GA_ROOT) };
                let wp = (((UISF_HIDEACCEL | UISF_HIDEFOCUS) << 16) | UIS_SET) as usize;
                unsafe { SendMessageW(if root.is_invalid() { h } else { root }, WM_CHANGEUISTATE, Some(WPARAM(wp)), None) };
            }
        }
        let state = unsafe { SendMessageW(h, WM_QUERYUISTATE, None, None) }.0 as u32;
        state & UISF_HIDEFOCUS == 0
    }
    fn update_style(&self, s: WINDOW_STYLE, on: bool) {
        {
            let mut p = self.params.borrow_mut();
            if on {
                p.style |= s;
            } else {
                p.style &= !s;
            }
        }
        let h = self.handle();
        if !h.is_invalid() {
            unsafe {
                let cur = GetWindowLongPtrW(h, GWL_STYLE) as u32;
                let new = if on { cur | s.0 } else { cur & !s.0 };
                SetWindowLongPtrW(h, GWL_STYLE, new as isize);
            }
        }
    }

    // ---- Painting ----------------------------------------------------------------------------------------------

    /// C# `Invalidate()`.
    pub fn invalidate(&self) {
        let h = self.handle();
        if !h.is_invalid() {
            unsafe {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
    }
    /// C# `Update()`: paints now what is invalid.
    pub fn update(&self) {
        let h = self.handle();
        if !h.is_invalid() {
            unsafe {
                let _ = UpdateWindow(h);
            }
        }
    }
    /// C# `Refresh()`.
    pub fn refresh(&self) {
        self.invalidate();
        self.update();
    }

    // ---- DPI ---------------------------------------------------------------------------------------------------

    /// C# `DeviceDpi`: the window's DPI, or the system DPI before it exists.
    pub fn device_dpi(&self) -> u32 {
        let h = self.handle();
        if h.is_invalid() { screen::system_dpi() } else { screen::dpi_for_window(h) }
    }
    /// `DeviceDpi / 96f` (the C# `S`).
    pub fn scale(&self) -> f32 {
        self.device_dpi() as f32 / 96.0
    }

    // ---- Forms -------------------------------------------------------------------------------------------------

    /// C# `Form.Activate()` (foreground rules apply, as in WinForms).
    pub fn activate(&self) {
        let h = self.handle();
        if !h.is_invalid() {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
        }
    }
    /// C# `Form.Close()`: `on_closing` may cancel; then `closed` fires and the window is destroyed.
    pub fn close(&self) {
        let h = self.handle();
        if h.is_invalid() {
            if !self.disposed.replace(true) {
                if let Some(o) = self.owner.upgrade() {
                    o.on_closed();
                }
                self.closed.fire();
            }
            return;
        }
        let was = CLOSING.replace(true);
        unsafe { SendMessageW(h, WM_CLOSE, None, None) };
        CLOSING.set(was);
    }
    /// C# `TopMost`.
    pub fn set_top_most(&self, on: bool) {
        {
            let mut p = self.params.borrow_mut();
            if on {
                p.ex_style |= WS_EX_TOPMOST;
            } else {
                p.ex_style &= !WS_EX_TOPMOST;
            }
        }
        let h = self.handle();
        if !h.is_invalid() {
            unsafe {
                let _ = SetWindowPos(
                    h,
                    Some(if on { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
    /// C# `Form.AcceptButton` (Enter in a dialog window clicks it).
    pub fn set_accept_button(&self, b: Option<&Rc<dyn Control>>) {
        if let Some(b) = b {
            b.base().set_is_default_button(true);
        }
        *self.accept_button.borrow_mut() = b.map(Rc::downgrade);
    }
    /// C# `Form.CancelButton` (Esc clicks it).
    pub fn set_cancel_button(&self, b: Option<&Rc<dyn Control>>) {
        *self.cancel_button.borrow_mut() = b.map(Rc::downgrade);
    }
    /// Keyboard messages go through `IsDialogMessageW` (Tab order, Enter, Esc), as WinForms' dialog-key processing.
    pub fn set_dialog_keys(&self, on: bool) {
        self.dialog_keys.set(on);
        let h = self.handle();
        if !h.is_invalid() {
            if on { super::app::register_dialog(h) } else { super::app::unregister_dialog(h) }
        }
    }
    /// C# `Form.Icon` (WM_SETICON, both sizes). The icon must outlive the window.
    pub fn set_icon(&self, icon: HICON) {
        self.icon.set(icon);
        let h = self.handle();
        if !h.is_invalid() {
            unsafe {
                SendMessageW(h, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon.0 as isize)));
                SendMessageW(h, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
    }
}

/// Our child controls of a window (direct children only), in z-order.
pub fn child_controls(hwnd: HWND) -> Vec<Rc<dyn Control>> {
    let mut out = Vec::new();
    if hwnd.is_invalid() {
        return out;
    }
    unsafe {
        let mut c = GetWindow(hwnd, GW_CHILD).unwrap_or_default();
        while !c.is_invalid() {
            if let Some(ctrl) = control_from_hwnd(c) {
                out.push(ctrl);
            }
            c = GetWindow(c, GW_HWNDNEXT).unwrap_or_default();
        }
    }
    out
}

/// A window's text (`GetWindowTextW`).
pub fn window_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h);
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..got.max(0) as usize])
    }
}

/// C# `PerformClick()`: what a click does, from code or the keyboard.
pub fn perform_click(ctrl: &dyn Control) {
    if !ctrl.base().enabled() {
        return;
    }
    let e = MouseEventArgs::new(MouseButtons::NONE, 0, 0, 0);
    ctrl.on_click(&e);
    ctrl.base().click.raise(&e);
}

fn create_window(ctrl: &Rc<dyn Control>) -> bool {
    let b = ctrl.base();
    let p = b.params.borrow().clone();
    let r = b.bounds.get();
    let parent = b.parent.get();
    let child = p.is_child();
    if child && parent.is_invalid() {
        return false;
    }
    let mut style = p.style;
    let mut ex = p.ex_style;
    if child {
        if b.visible.get() {
            style |= WS_VISIBLE;
        }
        if b.tab_stop.get() {
            style |= WS_TABSTOP;
        }
    } else {
        style &= !WS_VISIBLE;
    }
    if !b.enabled.get() {
        style |= WS_DISABLED;
    }
    let native = matches!(p.class, WindowClass::Native(_));
    if native && b.right_to_left() {
        ex |= WS_EX_RTLREADING | WS_EX_RIGHT | WS_EX_LEFTSCROLLBAR;
    }
    let text: Vec<u16> = b.text.borrow().encode_utf16().chain(std::iter::once(0)).collect();
    let class_w: Vec<u16>;
    let class = match p.class {
        WindowClass::Standard => CLASS_STANDARD,
        WindowClass::DropShadow => CLASS_SHADOW,
        WindowClass::Native(name) => {
            class_w = name.encode_utf16().chain(std::iter::once(0)).collect();
            PCWSTR(class_w.as_ptr())
        }
    };
    let menu = if child { Some(HMENU(b.id.get() as usize as *mut _)) } else { None };
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    if !native {
        PENDING.with(|q| q.borrow_mut().push(ctrl.clone()));
    }
    let depth = PENDING.with(|q| q.borrow().len());
    let made = unsafe {
        CreateWindowExW(
            ex,
            class,
            PCWSTR(text.as_ptr()),
            style,
            r.x,
            r.y,
            r.width,
            r.height,
            if parent.is_invalid() { None } else { Some(parent) },
            menu,
            Some(hinst.into()),
            None,
        )
    };
    if !native {
        // WM_NCCREATE took it; if the window failed before that, drop the leftover.
        PENDING.with(|q| {
            let mut q = q.borrow_mut();
            if q.len() == depth {
                q.pop();
            }
        });
    }
    let Ok(hwnd) = made else { return false };
    if native {
        b.hwnd.set(hwnd);
        MAP.with(|m| m.borrow_mut().insert(hwnd.0 as isize, ctrl.clone()));
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(subclass_proc), 1, 0);
        }
        b.apply_native_font();
    }
    b.dpi.set(screen::dpi_for_window(hwnd));
    if child {
        // Creation order is the tab order: keep each new child below its older siblings.
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    let icon = b.icon.get();
    if !icon.is_invalid() {
        b.set_icon(icon);
    }
    if b.dialog_keys.get() {
        super::app::register_dialog(hwnd);
    }
    // Children added before the window existed.
    let pending: Vec<Rc<dyn Control>> = std::mem::take(&mut *b.pending_children.borrow_mut());
    for c in pending {
        c.base().parent.set(hwnd);
        create_window(&c);
    }
    ctrl.on_handle_created();
    ctrl.on_layout();
    true
}

#[derive(Clone, Copy)]
enum DefProc {
    Window,
    Subclass,
}

fn def(kind: DefProc, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match kind {
            DefProc::Window => DefWindowProcW(hwnd, msg, wp, lp),
            DefProc::Subclass => DefSubclassProc(hwnd, msg, wp, lp),
        }
    }
}

unsafe extern "system" fn shared_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE
        && let Some(c) = PENDING.with(|q| q.borrow_mut().pop())
    {
        c.base().hwnd.set(hwnd);
        MAP.with(|m| m.borrow_mut().insert(hwnd.0 as isize, c));
    }
    let Some(ctrl) = control_from_hwnd(hwnd) else { return unsafe { DefWindowProcW(hwnd, msg, wp, lp) } };
    let r = super::app::guard(|| dispatch(&ctrl, hwnd, msg, wp, lp, DefProc::Window))
        .unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) });
    if msg == WM_NCDESTROY {
        finish_destroy(&ctrl, hwnd);
    }
    r
}

unsafe extern "system" fn subclass_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    let Some(ctrl) = control_from_hwnd(hwnd) else { return unsafe { DefSubclassProc(hwnd, msg, wp, lp) } };
    let r = super::app::guard(|| dispatch(&ctrl, hwnd, msg, wp, lp, DefProc::Subclass))
        .unwrap_or_else(|| unsafe { DefSubclassProc(hwnd, msg, wp, lp) });
    if msg == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), 1);
        }
        finish_destroy(&ctrl, hwnd);
    }
    r
}

fn finish_destroy(ctrl: &Rc<dyn Control>, hwnd: HWND) {
    let b = ctrl.base();
    b.hwnd.set(HWND::default());
    b.disposed.set(true);
    b.mouse_inside.set(false);
    super::app::unregister_dialog(hwnd);
    let removed = MAP.with(|m| m.borrow_mut().remove(&(hwnd.0 as isize)));
    drop(removed);
}

fn mouse_args(button: MouseButtons, lp: LPARAM) -> MouseEventArgs {
    let p = Point::from_lparam(lp.0);
    MouseEventArgs::new(button, p.x, p.y, 0)
}

/// The buttons held, from a mouse message's MK_* flags (as WinForms' MouseMove/MouseWheel `Button`).
fn buttons_of_wparam(wp: WPARAM) -> MouseButtons {
    let k = wp.0 as u32 & 0xFFFF;
    let mut b = MouseButtons::NONE;
    for (bit, mb) in [
        (0x1, MouseButtons::LEFT),
        (0x2, MouseButtons::RIGHT),
        (0x10, MouseButtons::MIDDLE),
        (0x20, MouseButtons::XBUTTON1),
        (0x40, MouseButtons::XBUTTON2),
    ] {
        if k & bit != 0 {
            b = b | mb;
        }
    }
    b
}

fn button_of(msg: u32, wp: WPARAM) -> MouseButtons {
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => MouseButtons::LEFT,
        WM_RBUTTONDOWN | WM_RBUTTONUP | WM_RBUTTONDBLCLK => MouseButtons::RIGHT,
        WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK => MouseButtons::MIDDLE,
        _ => {
            if (wp.0 >> 16) & 0xFFFF == 1 {
                MouseButtons::XBUTTON1
            } else {
                MouseButtons::XBUTTON2
            }
        }
    }
}

/// The default message handling (WinForms' `Control.WndProc`), after the control's own `wnd_proc`.
fn dispatch(ctrl: &Rc<dyn Control>, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, kind: DefProc) -> LRESULT {
    let b = ctrl.base();
    let mut m = Message { hwnd, msg, wparam: wp, lparam: lp, result: LRESULT(0) };
    if b.activate_on_press.get()
        && matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK)
        && unsafe { GetForegroundWindow() } != hwnd
    {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
    if ctrl.wnd_proc(&mut m) {
        return m.result;
    }
    let native = matches!(kind, DefProc::Subclass);
    match msg {
        WM_DESTROY => {
            ctrl.on_handle_destroyed();
            def(kind, hwnd, msg, wp, lp)
        }
        WM_CLOSE if !native => {
            if ctrl.only_closed_by_app() && !CLOSING.get() {
                return LRESULT(0);
            }
            if ctrl.on_closing() {
                ctrl.on_closed();
                b.closed.fire();
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND if !native => LRESULT(1),
        WM_PAINT if !native => {
            paint(ctrl, hwnd);
            LRESULT(0)
        }
        WM_PRINTCLIENT if !native => {
            paint_to(ctrl, HDC(wp.0 as *mut _), b.client_rectangle());
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGED => {
            let mut wr = RECT::default();
            unsafe {
                let _ = GetWindowRect(hwnd, &mut wr);
            }
            let mut r = Rect::from_win(wr);
            let parent = unsafe { GetParent(hwnd) }.unwrap_or_default();
            if b.params.borrow().is_child() && !parent.is_invalid() {
                let mut pt = POINT { x: r.x, y: r.y };
                unsafe {
                    let _ = ScreenToClient(parent, &mut pt);
                }
                r = Rect::new(pt.x, pt.y, r.width, r.height);
            }
            b.bounds.set(r);
            def(kind, hwnd, msg, wp, lp)
        }
        WM_SIZE => {
            if !native && b.resize_redraw.get() {
                b.invalidate();
            }
            ctrl.on_size_changed();
            ctrl.on_layout();
            def(kind, hwnd, msg, wp, lp)
        }
        WM_MOUSEMOVE => {
            if !b.mouse_inside.get() {
                b.mouse_inside.set(true);
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                ctrl.on_mouse_enter();
            }
            let e = mouse_args(buttons_of_wparam(wp), lp);
            ctrl.on_mouse_move(&e);
            if native { def(kind, hwnd, msg, wp, lp) } else { LRESULT(0) }
        }
        WM_MOUSELEAVE => {
            b.mouse_inside.set(false);
            ctrl.on_mouse_leave();
            def(kind, hwnd, msg, wp, lp)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK | WM_MBUTTONDBLCLK
        | WM_XBUTTONDBLCLK
            if !native =>
        {
            let dbl = matches!(msg, WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK | WM_MBUTTONDBLCLK | WM_XBUTTONDBLCLK);
            let button = button_of(msg, wp);
            b.mouse_pressed.set(true);
            if button == MouseButtons::LEFT && b.selectable.get() && !b.focused() {
                b.focus();
            }
            unsafe {
                if GetCapture() != hwnd {
                    SetCapture(hwnd);
                }
            }
            if b.enabled() {
                ctrl.on_mouse_down(&mouse_args(button, lp));
            }
            if dbl {
                b.double_click_fired.set(true);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP if !native => {
            let button = button_of(msg, wp);
            let e = mouse_args(button, lp);
            let screen_pt = b.point_to_screen(e.location());
            let over = unsafe { WindowFromPoint(screen_pt.to_win()) } == hwnd;
            if b.mouse_pressed.get() && over {
                if !b.double_click_fired.get() {
                    ctrl.on_click(&e);
                    b.click.raise(&e);
                    ctrl.on_mouse_click(&e);
                } else {
                    let e2 = mouse_args(button, lp);
                    ctrl.on_double_click(&e2);
                    b.double_click.raise(&e2);
                    ctrl.on_mouse_double_click(&e2);
                }
            }
            ctrl.on_mouse_up(&e);
            b.double_click_fired.set(false);
            b.mouse_pressed.set(false);
            unsafe {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let screen_pt = Point::from_lparam(lp.0);
            let p = b.point_to_client(screen_pt);
            let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            let e = MouseEventArgs::new(buttons_of_wparam(wp), p.x, p.y, delta);
            ctrl.on_mouse_wheel(&e);
            b.mouse_wheel.raise(&e);
            if e.handled.get() { LRESULT(0) } else { def(kind, hwnd, msg, wp, lp) }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let e = KeyEventArgs::new(Keys(wp.0 as u32 & 0xFFFF) | modifier_keys());
            ctrl.on_key_down(&e);
            b.key_down.raise(&e);
            if e.suppress_key_press.get() {
                let mut m = MSG::default();
                unsafe {
                    while PeekMessageW(&mut m, Some(hwnd), WM_CHAR, WM_CHAR, PM_REMOVE).as_bool() {}
                    while PeekMessageW(&mut m, Some(hwnd), WM_SYSCHAR, WM_SYSCHAR, PM_REMOVE).as_bool() {}
                }
            }
            if e.handled.get() { LRESULT(0) } else { def(kind, hwnd, msg, wp, lp) }
        }
        WM_KEYUP | WM_SYSKEYUP => {
            let e = KeyEventArgs::new(Keys(wp.0 as u32 & 0xFFFF) | modifier_keys());
            ctrl.on_key_up(&e);
            if !native && b.is_button.get() && wp.0 as u16 == VK_SPACE.0 && !e.handled.get() {
                perform_click(&**ctrl);
                return LRESULT(0);
            }
            if e.handled.get() { LRESULT(0) } else { def(kind, hwnd, msg, wp, lp) }
        }
        WM_CHAR => {
            let c = char::from_u32(wp.0 as u32).unwrap_or('\0');
            let e = KeyPressEventArgs::new(c);
            ctrl.on_key_press(&e);
            b.key_press.raise(&e);
            if e.handled.get() { LRESULT(0) } else { def(kind, hwnd, msg, wp, lp) }
        }
        WM_GETDLGCODE if !native => {
            let mut code = 0u32;
            if lp.0 != 0 {
                let m = unsafe { &*(lp.0 as *const MSG) };
                if m.message == WM_KEYDOWN || m.message == WM_SYSKEYDOWN {
                    let key = Keys(m.wParam.0 as u32 & 0xFFFF) | modifier_keys();
                    if ctrl.is_input_key(key) {
                        code |= DLGC_WANTMESSAGE;
                    }
                }
            }
            if b.is_button.get() {
                code |= DLGC_BUTTON | if b.is_default_button.get() { DLGC_DEFPUSHBUTTON } else { DLGC_UNDEFPUSHBUTTON };
            }
            LRESULT(code as isize)
        }
        WM_UPDATEUISTATE => {
            if ((wp.0 >> 16) as u32) & UISF_HIDEFOCUS != 0 {
                b.focus_cues_known.set(true);
            }
            def(kind, hwnd, msg, wp, lp)
        }
        WM_SETFOCUS => {
            ctrl.on_got_focus();
            b.got_focus.fire();
            def(kind, hwnd, msg, wp, lp)
        }
        WM_KILLFOCUS => {
            ctrl.on_lost_focus();
            b.lost_focus.fire();
            def(kind, hwnd, msg, wp, lp)
        }
        WM_ENABLE => {
            b.enabled.set(wp.0 != 0);
            ctrl.on_enabled_changed();
            def(kind, hwnd, msg, wp, lp)
        }
        WM_SETCURSOR if !native => {
            let hit = (lp.0 & 0xFFFF) as u32;
            if hit == HTCLIENT && wp.0 as isize == hwnd.0 as isize {
                b.cursor.get().set_current();
                return LRESULT(1);
            }
            def(kind, hwnd, msg, wp, lp)
        }
        WM_MOUSEACTIVATE if b.no_activate_on_click.get() => LRESULT(MA_NOACTIVATE as isize),
        WM_COMMAND if !native => {
            let code = ((wp.0 >> 16) & 0xFFFF) as u32;
            let id = (wp.0 & 0xFFFF) as i32;
            if lp.0 != 0
                && let Some(child) = control_from_hwnd(HWND(lp.0 as *mut _))
            {
                if child.base().is_button.get() && code == BN_CLICKED {
                    perform_click(&*child);
                } else {
                    child.on_command(code);
                }
                return LRESULT(0);
            }
            let target = if id == IDOK.0 {
                b.accept_button.borrow().as_ref().and_then(|w| w.upgrade())
            } else if id == IDCANCEL.0 {
                b.cancel_button.borrow().as_ref().and_then(|w| w.upgrade())
            } else {
                None
            };
            if let Some(t) = target {
                perform_click(&*t);
                return LRESULT(0);
            }
            def(kind, hwnd, msg, wp, lp)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC if !native => {
            if let Some(child) = control_from_hwnd(HWND(lp.0 as *mut _))
                && let Some(br) = child.on_ctl_color(HDC(wp.0 as *mut _))
            {
                return LRESULT(br.0 as isize);
            }
            def(kind, hwnd, msg, wp, lp)
        }
        WM_DPICHANGED => {
            let new = (wp.0 & 0xFFFF) as u32;
            let old = b.dpi.replace(new);
            *b.font_cache.borrow_mut() = None;
            ctrl.on_dpi_changed(old, new);
            let r = unsafe { &*(lp.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            b.apply_native_font();
            b.invalidate();
            LRESULT(0)
        }
        WM_DPICHANGED_AFTERPARENT => {
            let new = screen::dpi_for_window(hwnd);
            let old = b.dpi.replace(new);
            *b.font_cache.borrow_mut() = None;
            b.apply_native_font();
            ctrl.on_dpi_changed(old, new);
            b.invalidate();
            def(kind, hwnd, msg, wp, lp)
        }
        _ => def(kind, hwnd, msg, wp, lp),
    }
}

/// `BeginPaint` .. `EndPaint`, ended on drop, so a panicking paint handler still ends the paint (C# `WmPaint` ran
/// `OnPaint` in try/finally).
struct PaintScope {
    hwnd: HWND,
    ps: PAINTSTRUCT,
    hdc: HDC,
}

impl PaintScope {
    fn begin(hwnd: HWND) -> PaintScope {
        let mut ps = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
        PaintScope { hwnd, ps, hdc }
    }
}

impl Drop for PaintScope {
    fn drop(&mut self) {
        unsafe {
            let _ = EndPaint(self.hwnd, &self.ps);
        }
    }
}

/// A memory DC with a compatible bitmap selected into it (the paint buffer); restored and freed on drop, so a
/// panicking paint handler does not leak them (C# disposed its BufferedGraphics in a finally).
struct BufferDc {
    mem: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
}

impl BufferDc {
    fn new(hdc: HDC, width: i32, height: i32) -> BufferDc {
        unsafe {
            let mem = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, width, height);
            let old = SelectObject(mem, HGDIOBJ(bmp.0));
            BufferDc { mem, bmp, old }
        }
    }
}

impl Drop for BufferDc {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.mem);
        }
    }
}

fn paint(ctrl: &Rc<dyn Control>, hwnd: HWND) {
    let scope = PaintScope::begin(hwnd);
    let clip = Rect::from_win(scope.ps.rcPaint);
    paint_to(ctrl, scope.hdc, clip);
}

/// Paints the control into `hdc` through a buffer (C# OptimizedDoubleBuffer): background, then `on_paint`.
fn paint_to(ctrl: &Rc<dyn Control>, hdc: HDC, clip: Rect) {
    let b = ctrl.base();
    let size = b.client_size();
    if size.width <= 0 || size.height <= 0 {
        return;
    }
    unsafe {
        if b.double_buffered.get() {
            let buffer = BufferDc::new(hdc, size.width, size.height);
            {
                let mut g = Graphics::from_hdc(buffer.mem);
                g.set_clip_rect(clip);
                let mut e = PaintEventArgs { graphics: &mut g };
                ctrl.on_paint_background(&mut e);
                ctrl.on_paint(&mut e);
            }
            let _ = BitBlt(hdc, clip.x, clip.y, clip.width, clip.height, Some(buffer.mem), clip.x, clip.y, SRCCOPY);
        } else {
            let mut g = Graphics::from_hdc(hdc);
            let mut e = PaintEventArgs { graphics: &mut g };
            ctrl.on_paint_background(&mut e);
            ctrl.on_paint(&mut e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::{GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources};

    #[test]
    fn paint_buffer_is_freed_when_the_paint_handler_panics() {
        let gdi_objects = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let screen = unsafe { GetDC(None) };
        let before = gdi_objects();
        // A leak would add two objects (memory DC and bitmap) per round; other tests running alongside add a few.
        for _ in 0..200 {
            let r = std::panic::catch_unwind(|| {
                let buffer = BufferDc::new(screen, 16, 16);
                assert!(!buffer.mem.is_invalid() && !buffer.bmp.is_invalid());
                std::panic::resume_unwind(Box::new("paint handler failed"));
            });
            assert!(r.is_err());
        }
        let after = gdi_objects();
        unsafe { ReleaseDC(None, screen) };
        assert!(after < before + 100, "GDI objects {before} -> {after}");
    }
}
