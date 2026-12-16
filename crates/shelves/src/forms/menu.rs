//! WinForms `ContextMenuStrip` replacement: our own popup windows, laid out like a `ToolStripDropDownMenu` and painted
//! by a [`MenuRenderer`] (the app's `ThemedMenuRenderer`), so menus keep the C# look: rounded corners without a
//! shadow, inset hover pills, glyphs in the image margin, RTL mirroring.
//!
//! Choice: custom windows instead of owner-drawn HMENUs. An owner-drawn HMENU cannot drop the system frame, border
//! and shadow (the look the C# renderer gave its ToolStrips), and its window is only reachable through undocumented
//! tricks. The shell's own context menus (ShellOps) stay real HMENUs, as in C#.
//!
//! [`ContextMenu::show`] is modal, like `TrackPopupMenu`: it returns after the menu closed. Order of events, as in
//! WinForms: the menu closes, `on_closed` runs, then the chosen item's click handler. C# code that disposed the menu
//! in `Closed` through `BeginInvoke` needs nothing here (the menu is gone when `show` returns); code that deferred
//! other work in `Closed` keeps deferring it with `app::invoke`, which still runs after the click.

use super::control::{Control, ControlBase, CreateParams, PaintEventArgs};
use super::screen::{self, Screen};
use crate::gfx::{Bitmap, Color, Font, Graphics, Point, Rect, Size, TextRenderer};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, VK_DOWN, VK_END, VK_ESCAPE, VK_F10, VK_HOME, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SPACE,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// C# `ThemedMenuRenderer.MenuGlyph`: an icon-font glyph drawn in the item's image margin, optionally coloured.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuGlyph {
    pub glyph: String,
    pub color: Option<Color>,
}

impl MenuGlyph {
    pub fn new(glyph: &str) -> MenuGlyph {
        MenuGlyph { glyph: glyph.into(), color: None }
    }
    pub fn colored(glyph: &str, c: Color) -> MenuGlyph {
        MenuGlyph { glyph: glyph.into(), color: Some(c) }
    }
}

/// C# `ToolStripMenuItem` / `ToolStripSeparator`.
#[derive(Clone)]
pub struct MenuItem {
    pub text: String,
    pub separator: bool,
    pub enabled: bool,
    pub checked: bool,
    /// C# `Tag = new MenuGlyph(...)`.
    pub glyph: Option<MenuGlyph>,
    /// C# `ForeColor` (the red delete item).
    pub fore_color: Option<Color>,
    /// C# `Image` (the tray header's app icon), drawn in full colour even when disabled.
    pub image: Option<Rc<Bitmap>>,
    /// C# `DropDownItems`.
    pub items: Vec<MenuItem>,
    /// C# `Click`.
    pub on_click: Option<Rc<dyn Fn()>>,
}

impl MenuItem {
    pub fn new(text: &str) -> MenuItem {
        MenuItem {
            text: text.into(),
            separator: false,
            enabled: true,
            checked: false,
            glyph: None,
            fore_color: None,
            image: None,
            items: Vec::new(),
            on_click: None,
        }
    }
    pub fn separator() -> MenuItem {
        MenuItem { separator: true, ..MenuItem::new("") }
    }
    pub fn glyph(mut self, g: &str) -> MenuItem {
        self.glyph = Some(MenuGlyph::new(g));
        self
    }
    pub fn glyph_colored(mut self, g: &str, c: Color) -> MenuItem {
        self.glyph = Some(MenuGlyph::colored(g, c));
        self
    }
    pub fn checked(mut self, on: bool) -> MenuItem {
        self.checked = on;
        self
    }
    pub fn enabled(mut self, on: bool) -> MenuItem {
        self.enabled = on;
        self
    }
    pub fn fore_color(mut self, c: Color) -> MenuItem {
        self.fore_color = Some(c);
        self
    }
    pub fn image(mut self, b: Rc<Bitmap>) -> MenuItem {
        self.image = Some(b);
        self
    }
    pub fn submenu(mut self, items: Vec<MenuItem>) -> MenuItem {
        self.items = items;
        self
    }
    pub fn on_click(mut self, f: impl Fn() + 'static) -> MenuItem {
        self.on_click = Some(Rc::new(f));
        self
    }
    pub fn has_submenu(&self) -> bool {
        !self.items.is_empty()
    }
    fn selectable(&self) -> bool {
        !self.separator && self.enabled
    }
}

/// Sizes a menu is laid out with, in pixels at the menu's DPI (WinForms' `ToolStripDropDownMenu` defaults, with the
/// paddings `ThemedMenuRenderer.Style` set).
#[derive(Clone, Copy, Debug)]
pub struct MenuMetrics {
    /// Space above the first and below the last item (C# menu `Padding` top/bottom).
    pub padding_top: i32,
    pub padding_bottom: i32,
    /// Extra height above and below each item's text (C# item `Padding` top/bottom).
    pub item_padding: i32,
    /// Height of a separator row.
    pub separator_height: i32,
    /// Width of the image margin (the glyph column).
    pub image_margin: i32,
    /// Size of item images (C# `ImageScalingSize`).
    pub image_size: i32,
    /// Gap between the image margin and the text, and after the text.
    pub text_left: i32,
    pub text_right: i32,
    /// Room for the submenu arrow.
    pub arrow_width: i32,
}

/// Where to paint one item.
#[derive(Clone, Copy, Debug)]
pub struct ItemLayout {
    /// The item's row, in menu client coordinates.
    pub bounds: Rect,
    /// The text's box (vertically centred in the row).
    pub text_rect: Rect,
    /// The image margin beside the item (left, or right in RTL).
    pub margin: Rect,
    /// Where an item image goes.
    pub image_rect: Rect,
    /// The submenu arrow's box.
    pub arrow_rect: Rect,
}

/// The state an item is painted in.
#[derive(Clone, Copy, Debug)]
pub struct ItemState {
    pub selected: bool,
    pub rtl: bool,
    pub dpi: u32,
}

/// C# `ToolStripRenderer` for menus: implemented by `ui::controls::themed_menu_renderer::ThemedMenuRenderer`.
pub trait MenuRenderer {
    fn metrics(&self, dpi: u32) -> MenuMetrics;
    /// The item font at a DPI.
    fn font(&self, dpi: u32) -> Font;
    /// The whole popup's background (C# `OnRenderToolStripBackground`).
    fn render_background(&self, g: &mut Graphics, r: Rect, dpi: u32);
    /// One item: hover background, image, glyph or check, text, submenu arrow.
    fn render_item(&self, g: &mut Graphics, item: &MenuItem, layout: &ItemLayout, state: ItemState, font: &Font);
    /// A separator row (C# `OnRenderSeparator`).
    fn render_separator(&self, g: &mut Graphics, bounds: Rect, dpi: u32);
    /// The popup window exists and is about to show (C# `Opened`: round the corners, drop the frame).
    fn on_popup_shown(&self, _hwnd: HWND, _dpi: u32) {}
}

/// C# `ContextMenuStrip`.
pub struct ContextMenu {
    pub items: Vec<MenuItem>,
    /// C# `RightToLeft = Yes`: mirrored, opens to the left of the point.
    pub right_to_left: bool,
    renderer: Rc<dyn MenuRenderer>,
    closed: RefCell<Vec<Box<dyn FnOnce()>>>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Weak<MenuRun>>> = const { RefCell::new(None) };
}

impl ContextMenu {
    pub fn new(renderer: Rc<dyn MenuRenderer>) -> ContextMenu {
        ContextMenu { items: Vec::new(), right_to_left: false, renderer, closed: RefCell::new(Vec::new()) }
    }
    pub fn add(&mut self, item: MenuItem) -> &mut ContextMenu {
        self.items.push(item);
        self
    }
    /// C# `Closed += ...` (runs once the menu is gone, before the chosen item's click).
    pub fn on_closed(&self, f: impl FnOnce() + 'static) {
        self.closed.borrow_mut().push(Box::new(f));
    }
    /// Closes the menu that is open now (e.g. from a timer: `--menu-shot`).
    pub fn close_active() {
        if let Some(run) = ACTIVE.with(|a| a.borrow().as_ref().and_then(|w| w.upgrade())) {
            run.done.set(true);
            run.wake();
        }
    }
    /// The screen rectangle of the open menu's top level (None when no menu is open).
    pub fn active_bounds() -> Option<Rect> {
        let run = ACTIVE.with(|a| a.borrow().as_ref().and_then(|w| w.upgrade()))?;

        run.levels.borrow().first().map(|p| p.base.bounds())
    }
    /// C# `menu.Show(screenPoint)`: modal until the menu closes; the clicked item's handler runs before this returns.
    pub fn show(self, at: Point) {
        if self.items.iter().all(|i| i.separator) {
            for f in self.closed.borrow_mut().drain(..) {
                f();
            }
            return;
        }
        let run = Rc::new(MenuRun {
            levels: RefCell::new(Vec::new()),
            foreground: Cell::new(unsafe { GetForegroundWindow() }),
            done: Cell::new(false),
            chosen: RefCell::new(None),
            renderer: self.renderer.clone(),
            rtl: self.right_to_left,
            dpi: screen::dpi_at(at),
        });
        ACTIVE.with(|a| *a.borrow_mut() = Some(Rc::downgrade(&run)));
        run.open_level(Rc::new(self.items.clone()), at, None);
        run.modal();
        run.close_all();
        ACTIVE.with(|a| *a.borrow_mut() = None);
        let chosen = run.chosen.borrow_mut().take();
        for f in self.closed.borrow_mut().drain(..) {
            f();
        }
        if let Some(f) = chosen {
            f();
        }
    }
}

/// One menu being shown: its open levels (the menu and its open submenus).
struct MenuRun {
    levels: RefCell<Vec<Rc<MenuPopup>>>,
    /// The foreground window when the menu opened: another program coming forward closes the menu.
    foreground: Cell<HWND>,
    done: Cell<bool>,
    chosen: RefCell<Option<Rc<dyn Fn()>>>,
    renderer: Rc<dyn MenuRenderer>,
    rtl: bool,
    dpi: u32,
}

const SUBMENU_TIMER: usize = 0x4D45;
/// Polls for another program coming forward (no message reaches the menu's loop when that happens).
const WATCH_TIMER: usize = 0x4D46;

impl MenuRun {
    fn wake(&self) {
        let top = self.levels.borrow().first().map(|p| p.base.handle());
        if let Some(h) = top {
            unsafe {
                let _ = PostMessageW(Some(h), WM_NULL, Default::default(), Default::default());
            }
        }
    }

    fn metrics(&self) -> MenuMetrics {
        self.renderer.metrics(self.dpi)
    }

    /// Lays out and shows a level. `anchor` is the screen point for the top menu, or the parent item's screen rect.
    fn open_level(self: &Rc<Self>, items: Rc<Vec<MenuItem>>, at: Point, parent_item: Option<Rect>) {
        let m = self.metrics();
        let font = self.renderer.font(self.dpi);
        let text_h = TextRenderer::measure_text("Ag", &font).height;
        let row_h = text_h + 2 * m.item_padding + 2;
        let mut width = 0;
        let mut rows = Vec::with_capacity(items.len());
        let mut y = m.padding_top;
        for it in items.iter() {
            let h = if it.separator { m.separator_height } else { row_h };
            if !it.separator {
                let tw = TextRenderer::measure_text(&it.text, &font).width;
                width = width.max(m.image_margin + m.text_left + tw + m.text_right + m.arrow_width);
            }
            rows.push((y, h));
            y += h;
        }
        let height = y + m.padding_bottom;
        let size = Size::new(width.max(m.image_margin + 60), height);
        let scr = Screen::from_point(match parent_item {
            Some(r) => r.location(),
            None => at,
        });
        let work = scr.working_area;
        let mut x;
        let mut top;
        match parent_item {
            None => {
                x = if self.rtl { at.x - size.width } else { at.x };
                top = at.y;
                if top + size.height > work.bottom() {
                    top = (at.y - size.height).max(work.y);
                }
            }
            Some(r) => {
                x = if self.rtl { r.x - size.width } else { r.right() };
                if !self.rtl && x + size.width > work.right() {
                    x = r.x - size.width;
                }
                if self.rtl && x < work.x {
                    x = r.right();
                }
                top = r.y - m.padding_top;
                if top + size.height > work.bottom() {
                    top = (work.bottom() - size.height).max(work.y);
                }
            }
        }
        x = x.clamp(work.x, (work.right() - size.width).max(work.x));
        let level = self.levels.borrow().len();
        let popup = MenuPopup::new(Rc::downgrade(self), level, items, rows, size, self.dpi);
        popup.base.set_bounds(Rect::new(x, top, size.width, size.height));
        popup.base.create_handle();
        self.renderer.on_popup_shown(popup.base.handle(), self.dpi);
        popup.base.show();
        self.levels.borrow_mut().push(popup.clone());
        unsafe {
            SetCapture(popup.base.handle());
            if level == 0 {
                SetTimer(Some(popup.base.handle()), WATCH_TIMER, 100, None);
            }
        }
    }

    /// True when a window of another process came to the foreground since the menu opened.
    fn lost_foreground(&self) -> bool {
        let fg = unsafe { GetForegroundWindow() };
        if fg == self.foreground.get() || fg.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
        pid != std::process::id()
    }

    fn close_from(&self, level: usize) {
        let closing: Vec<Rc<MenuPopup>> = {
            let mut l = self.levels.borrow_mut();
            if level >= l.len() {
                return;
            }
            l.split_off(level)
        };
        for p in closing.into_iter().rev() {
            p.base.dispose();
        }
        let top = self.levels.borrow().last().map(|p| p.base.handle());
        if let Some(h) = top {
            unsafe {
                SetCapture(h);
            }
        }
    }

    fn close_all(&self) {
        self.close_from(0);
        unsafe {
            let _ = ReleaseCapture();
        }
    }

    /// The level and item index under a screen point.
    fn hit(&self, p: Point) -> Option<(usize, Option<usize>)> {
        let levels = self.levels.borrow().clone();
        for (li, pop) in levels.iter().enumerate().rev() {
            let b = pop.base.bounds();
            if b.contains(p) {
                let local = Point::new(p.x - b.x, p.y - b.y);
                return Some((li, pop.item_at(local)));
            }
        }
        None
    }

    fn choose(&self, level: usize, index: usize) {
        let pop = self.levels.borrow().get(level).cloned();
        let Some(pop) = pop else { return };
        let item = pop.items[index].clone();
        if !item.enabled || item.separator {
            return;
        }
        if item.has_submenu() {
            self.open_submenu(level, index);
            return;
        }
        *self.chosen.borrow_mut() = item.on_click.clone();
        self.done.set(true);
    }

    fn open_submenu(&self, level: usize, index: usize) {
        let pop = self.levels.borrow().get(level).cloned();
        let Some(pop) = pop else { return };
        if pop.open_child.get() == Some(index) && self.levels.borrow().len() > level + 1 {
            return;
        }
        self.close_from(level + 1);
        let item = &pop.items[index];
        if !item.enabled || !item.has_submenu() {
            return;
        }
        let r = pop.item_screen_rect(index);
        pop.open_child.set(Some(index));
        let items = Rc::new(item.items.clone());
        // `open_level` needs the Rc: rebuild it from the popup's weak link.
        if let Some(run) = pop.run.upgrade() {
            run.open_level(items, r.location(), Some(r));
        }
    }

    fn select(&self, level: usize, index: Option<usize>) {
        let pop = self.levels.borrow().get(level).cloned();
        if let Some(pop) = pop
            && pop.selected.get() != index
        {
            pop.selected.set(index);
            pop.base.invalidate();
        }
    }

    fn move_selection(&self, level: usize, down: bool, wrap_to_end: Option<bool>) {
        let pop = self.levels.borrow().get(level).cloned();
        let Some(pop) = pop else { return };
        let n = pop.items.len();
        let candidates: Vec<usize> = (0..n).filter(|&i| pop.items[i].selectable()).collect();
        if candidates.is_empty() {
            return;
        }
        let next = match wrap_to_end {
            Some(true) => *candidates.last().unwrap(),
            Some(false) => candidates[0],
            None => match pop.selected.get() {
                None => {
                    if down {
                        candidates[0]
                    } else {
                        *candidates.last().unwrap()
                    }
                }
                Some(cur) => {
                    let pos = candidates.iter().position(|&c| c == cur).unwrap_or(0);
                    let len = candidates.len();
                    candidates[if down { (pos + 1) % len } else { (pos + len - 1) % len }]
                }
            },
        };
        self.select(level, Some(next));
    }

    fn key(&self, vk: u16) {
        let depth = self.levels.borrow().len();
        if depth == 0 {
            return;
        }
        let level = depth - 1;
        let (open_key, close_key) = if self.rtl { (VK_LEFT.0, VK_RIGHT.0) } else { (VK_RIGHT.0, VK_LEFT.0) };
        let selected = self.levels.borrow()[level].selected.get();
        match vk {
            v if v == VK_DOWN.0 => self.move_selection(level, true, None),
            v if v == VK_UP.0 => self.move_selection(level, false, None),
            v if v == VK_HOME.0 => self.move_selection(level, true, Some(false)),
            v if v == VK_END.0 => self.move_selection(level, true, Some(true)),
            v if v == open_key => {
                if let Some(i) = selected {
                    self.open_submenu(level, i);
                    if self.levels.borrow().len() > level + 1 {
                        self.move_selection(level + 1, true, None);
                    }
                }
            }
            v if v == close_key => {
                if level > 0 {
                    self.close_from(level);
                }
            }
            v if v == VK_RETURN.0 || v == VK_SPACE.0 => {
                if let Some(i) = selected {
                    self.choose(level, i);
                    if self.levels.borrow().len() > level + 1 {
                        self.move_selection(level + 1, true, None);
                    }
                }
            }
            v if v == VK_ESCAPE.0 => {
                if level > 0 {
                    self.close_from(level);
                } else {
                    self.done.set(true);
                }
            }
            v if v == VK_MENU.0 || v == VK_F10.0 => self.done.set(true),
            _ => {}
        }
    }

    fn mouse_move(&self, p: Point) {
        match self.hit(p) {
            Some((level, idx)) => {
                let idx = idx.filter(|&i| {
                    let pop = self.levels.borrow()[level].clone();
                    !pop.items[i].separator
                });
                self.select(level, idx);
                if let Some(i) = idx {
                    let pop = self.levels.borrow()[level].clone();
                    if pop.open_child.get() != Some(i) {
                        // Another item of this level: its submenu (if any) opens after the menu show delay.
                        let delay = menu_show_delay();
                        pop.pending_child.set(Some(i));
                        unsafe { SetTimer(Some(pop.base.handle()), SUBMENU_TIMER, delay, None) };
                    }
                }
            }
            None => {
                // Outside every menu: drop the hover of the deepest level only.
                let depth = self.levels.borrow().len();
                if depth > 0 {
                    let pop = self.levels.borrow()[depth - 1].clone();
                    if pop.open_child.get().is_none() {
                        self.select(depth - 1, None);
                    }
                }
            }
        }
    }

    fn submenu_timer(&self, hwnd: HWND) {
        let levels = self.levels.borrow().clone();
        for (li, pop) in levels.iter().enumerate() {
            if pop.base.handle() == hwnd {
                unsafe {
                    let _ = KillTimer(Some(hwnd), SUBMENU_TIMER);
                }
                if let Some(i) = pop.pending_child.take()
                    && pop.selected.get() == Some(i)
                {
                    if pop.items[i].has_submenu() {
                        self.open_submenu(li, i);
                    } else {
                        self.close_from(li + 1);
                        pop.open_child.set(None);
                    }
                }
            }
        }
    }

    fn is_ours(&self, h: HWND) -> bool {
        self.levels.borrow().iter().any(|p| p.base.handle() == h)
    }

    /// The menu's modal loop (TrackPopupMenu-like): mouse and keys go to the menu, everything else is dispatched.
    fn modal(self: &Rc<Self>) {
        let mut msg = MSG::default();
        while !self.done.get() {
            let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if r.0 == 0 {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                break;
            }
            if r.0 == -1 {
                break;
            }
            let pt = Point::new(msg.pt.x, msg.pt.y);
            match msg.message {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    super::app::guard(|| self.key(msg.wParam.0 as u16));
                }
                WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => {}
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN | WM_NCMBUTTONDOWN => {
                    if self.hit(pt).is_none() {
                        self.done.set(true);
                    }
                }
                WM_LBUTTONUP | WM_RBUTTONUP => {
                    if let Some((level, Some(i))) = self.hit(pt) {
                        super::app::guard(|| self.choose(level, i));
                    }
                }
                WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK | WM_MBUTTONUP => {}
                WM_MOUSEMOVE => {
                    super::app::guard(|| self.mouse_move(pt));
                }
                WM_TIMER if msg.wParam.0 == SUBMENU_TIMER && self.is_ours(msg.hwnd) => {
                    super::app::guard(|| self.submenu_timer(msg.hwnd));
                }
                WM_TIMER if msg.wParam.0 == WATCH_TIMER && self.is_ours(msg.hwnd) => {
                    if self.lost_foreground() {
                        self.done.set(true);
                    }
                }
                WM_CANCELMODE | WM_ACTIVATEAPP => self.done.set(true),
                _ => unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
            // Someone else took the mouse (a dialog, a drag): the menu goes, as Windows' menus do.
            let cap = unsafe { GetCapture() };
            if !self.done.get() && !cap.is_invalid() && !self.is_ours(cap) {
                self.done.set(true);
            }
            if !self.done.get() && cap.is_invalid() {
                let top = self.levels.borrow().last().map(|p| p.base.handle());
                if let Some(h) = top {
                    unsafe {
                        SetCapture(h);
                    }
                }
            }
        }
    }
}

fn menu_show_delay() -> u32 {
    let mut v = 400u32;
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETMENUSHOWDELAY, 0, Some(&mut v as *mut u32 as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    v.max(1)
}

/// One open level of a menu: a top-most, non-activating popup window.
struct MenuPopup {
    me: Weak<MenuPopup>,
    base: ControlBase,
    run: Weak<MenuRun>,
    level: usize,
    items: Rc<Vec<MenuItem>>,
    rows: Vec<(i32, i32)>,
    size: Size,
    dpi: u32,
    selected: Cell<Option<usize>>,
    open_child: Cell<Option<usize>>,
    pending_child: Cell<Option<usize>>,
}

impl MenuPopup {
    fn new(run: Weak<MenuRun>, level: usize, items: Rc<Vec<MenuItem>>, rows: Vec<(i32, i32)>, size: Size, dpi: u32) -> Rc<MenuPopup> {
        Rc::new_cyclic(|me: &Weak<MenuPopup>| {
            let params = CreateParams::popup().with_ex_style(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE);
            let base = ControlBase::new_form(me.clone(), params);
            base.set_show_without_activation(true);
            base.set_no_activate_on_click(true);
            MenuPopup {
                me: me.clone(),
                base,
                run,
                level,
                items,
                rows,
                size,
                dpi,
                selected: Cell::new(None),
                open_child: Cell::new(None),
                pending_child: Cell::new(None),
            }
        })
    }

    fn item_at(&self, p: Point) -> Option<usize> {
        if p.x < 0 || p.x >= self.size.width {
            return None;
        }
        self.rows.iter().position(|&(y, h)| p.y >= y && p.y < y + h)
    }

    fn layout(&self, i: usize, rtl: bool) -> ItemLayout {
        let run = self.run.upgrade();
        let m = run.as_ref().map(|r| r.metrics()).unwrap_or(MenuMetrics {
            padding_top: 4,
            padding_bottom: 4,
            item_padding: 4,
            separator_height: 6,
            image_margin: 24,
            image_size: 16,
            text_left: 8,
            text_right: 9,
            arrow_width: 20,
        });
        let (y, h) = self.rows[i];
        let w = self.size.width;
        let bounds = Rect::new(0, y, w, h);
        let margin = if rtl { Rect::new(w - m.image_margin, y, m.image_margin, h) } else { Rect::new(0, y, m.image_margin, h) };
        let text_w = w - m.image_margin - m.text_left - m.text_right - m.arrow_width;
        let text_x = if rtl { m.arrow_width + m.text_right } else { m.image_margin + m.text_left };
        let text_rect = Rect::new(text_x, y, text_w.max(0), h);
        let img = m.image_size;
        let image_rect = Rect::new(margin.x + (margin.width - img) / 2, y + (h - img) / 2, img, img);
        let arrow_rect = if rtl { Rect::new(0, y, m.arrow_width, h) } else { Rect::new(w - m.arrow_width, y, m.arrow_width, h) };
        ItemLayout { bounds, text_rect, margin, image_rect, arrow_rect }
    }

    fn item_screen_rect(&self, i: usize) -> Rect {
        let b = self.base.bounds();
        let (y, h) = self.rows[i];
        Rect::new(b.x, b.y + y, b.width, h)
    }
}

impl Control for MenuPopup {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_paint_background(&self, _e: &mut PaintEventArgs) {}
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let Some(run) = self.run.upgrade() else { return };
        let r = Rect::new(0, 0, self.size.width, self.size.height);
        run.renderer.render_background(e.graphics, r, self.dpi);
        let font = run.renderer.font(self.dpi);
        for (i, it) in self.items.iter().enumerate() {
            let l = self.layout(i, run.rtl);
            if it.separator {
                run.renderer.render_separator(e.graphics, l.bounds, self.dpi);
            } else {
                let state =
                    ItemState { selected: self.selected.get() == Some(i) || self.open_child.get() == Some(i), rtl: run.rtl, dpi: self.dpi };
                run.renderer.render_item(e.graphics, it, &l, state, &font);
            }
        }
        let _ = (self.level, &self.me);
    }
}
