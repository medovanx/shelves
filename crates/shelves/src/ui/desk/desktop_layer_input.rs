//! The mouse, keys, drags, drops, menus and rename of `DesktopLayer`.

use crate::common::{CiSet, eq_ignore_case};
use crate::desktop::shell_com::{CLSID_DragDropHelper, IDataObject, IDropTargetHelper, IShellDropTarget};
use crate::desktop::shell_ops::{ItemGroup, ShellOps};
use crate::forms::dragdrop::{DROPEFFECT_MOVE, DROPEFFECT_NONE};
use crate::forms::{
    Control, CreateParams, DragEventArgs, DropTarget, FontSpec, Form, HorizontalAlignment, KeyEventArgs, KeyPressEventArgs, Keys,
    MouseButtons, MouseEventArgs, SystemInformation, TextBox, Timer, cursor_position, modifier_keys,
};
use crate::gfx::{Color, Font, FontStyle, Point, Rect, Size, TextFormatFlags, TextRenderer};
use crate::localization::L;
use crate::ui::desk::desktop_layer::{DesktopLayer, LayerIcon};
use crate::ui::shelf::drag_ghost::DragGhost;
use crate::ui::shelf::shelf_item::IconCache;
use std::cell::{Cell, OnceCell, RefCell};
use std::mem::ManuallyDrop;
use std::rc::Rc;
use windows::Win32::Foundation::{LPARAM, POINT, POINTL};
use windows::Win32::Globalization::{FIND_STARTSWITH, FindNLSStringEx, NORM_IGNORECASE, NORM_LINGUISTIC_CASING};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::DROPEFFECT;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::WindowsAndMessaging::{ES_AUTOHSCROLL, WINDOW_STYLE, WS_BORDER, WS_EX_TOOLWINDOW};
use windows::core::PCWSTR;

/// C# `enum Drag { None, ItemPending, ItemGhost, Marquee, RightPending, RightBox }`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LayerDrag {
    #[default]
    None,
    ItemPending,
    ItemGhost,
    Marquee,
    RightPending,
    RightBox,
}

/// A rename box's commit (true) or cancel (false).
type FinishFn = Rc<dyn Fn(bool)>;

/// A desktop layer's input state (the layer embeds it as `input`).
pub struct LayerInputState {
    pub(crate) drag: Cell<LayerDrag>,
    pub(crate) down_screen: Cell<Point>,
    pub(crate) marquee: Cell<Option<Rect>>,
    pub(crate) new_shelf_box: Cell<Option<Rect>>,
    pub(crate) marquee_base: RefCell<CiSet>,
    pub(crate) anchor: RefCell<Option<String>>,
    pub(crate) focus_shown: Cell<bool>,
    pub(crate) ghost: RefCell<Option<Rc<DragGhost>>>,
    pub(crate) drag_names: RefCell<Vec<String>>,
    pub(crate) rename_box: RefCell<Option<Rc<Form>>>,
    /// The open box's commit/cancel (runs once): a new rename commits the old one through it.
    pub(crate) rename_finish: RefCell<Option<FinishFn>>,
    /// The icon being renamed: its label is not drawn while the name box covers it.
    pub(crate) renaming_name: RefCell<Option<String>>,
    /// Type-to-find: 1000 ms reset timer and the letters typed so far.
    pub(crate) type_timer: Timer,
    pub(crate) typed: RefCell<String>,
    /// The shell drop target an outside drag is forwarded to (and its name and data).
    pub(crate) fwd: RefCell<Option<IShellDropTarget>>,
    pub(crate) fwd_name: RefCell<Option<String>>,
    pub(crate) fwd_data: RefCell<Option<IDataObject>>,
    /// The effect last answered to DragEnter/DragOver: WinForms handed it to OnDragDrop as `e.Effect`, which the C#
    /// passed to the drop helper.
    pub(crate) last_effect: Cell<u32>,
}

impl LayerInputState {
    pub fn new() -> LayerInputState {
        LayerInputState {
            drag: Cell::new(LayerDrag::None),
            down_screen: Cell::new(Point::default()),
            marquee: Cell::new(None),
            new_shelf_box: Cell::new(None),
            marquee_base: RefCell::new(CiSet::new()),
            anchor: RefCell::new(None),
            focus_shown: Cell::new(false),
            ghost: RefCell::new(None),
            drag_names: RefCell::new(Vec::new()),
            rename_box: RefCell::new(None),
            rename_finish: RefCell::new(None),
            renaming_name: RefCell::new(None),
            type_timer: Timer::new(1000),
            typed: RefCell::new(String::new()),
            fwd: RefCell::new(None),
            fwd_name: RefCell::new(None),
            fwd_data: RefCell::new(None),
            last_effect: Cell::new(DROPEFFECT_NONE),
        }
    }
}

impl Default for LayerInputState {
    fn default() -> Self {
        LayerInputState::new()
    }
}

thread_local! {
    /// Set while our own icons are in a shell drag (over another app); a drop back on the desktop is a move.
    pub(crate) static SHELL_DRAG_NAMES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    pub(crate) static SHELL_DRAG_FROM: Cell<Point> = const { Cell::new(Point { x: 0, y: 0 }) };
    /// The shelf's icons in a shell drag, so a drop on the Recycle Bin, a folder or a program knows what it got.
    pub(crate) static SHELF_DRAG_NAMES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    /// CLSID_DragDropHelper, made once (C# `static helper`). Kept for the life of the process and never released:
    /// a Release from the thread-local destructors at process exit would call into shell32 under the loader lock.
    pub(crate) static HELPER: OnceCell<Option<ManuallyDrop<IDropTargetHelper>>> = const { OnceCell::new() };
}

/// C# `string.Equals(a, b, StringComparison.OrdinalIgnoreCase)` with nulls (two nulls are equal).
fn same_name(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => eq_ignore_case(a, b),
        _ => false,
    }
}

/// Icons in the desktop's reading order: by column, then row (C# `OrderBy(Box.X).ThenBy(Box.Y)`, stable). The
/// desktop fills columns first.
fn reading_order(icons: &[LayerIcon]) -> Vec<LayerIcon> {
    let mut order = icons.to_vec();
    order.sort_by(|a, b| a.r#box.x.cmp(&b.r#box.x).then(a.r#box.y.cmp(&b.r#box.y)));
    order
}

/// The nearest box the arrow key points to from `from` (its centre within the 90-degree cone that way), by
/// squared distance between centres; the first of equals wins.
fn nearest_in_direction(boxes: &[Rect], from: usize, key: Keys) -> Option<usize> {
    let c = boxes[from].center();
    let mut best = None;
    let mut best_d = f64::MAX;
    for (i, b) in boxes.iter().enumerate() {
        if i == from {
            continue;
        }
        let p = b.center();
        let (dx, dy) = (p.x - c.x, p.y - c.y);
        let ok = match key {
            Keys::Left => dx < 0 && dy.abs() <= -dx,
            Keys::Right => dx > 0 && dy.abs() <= dx,
            Keys::Up => dy < 0 && dx.abs() <= -dy,
            _ => dy > 0 && dx.abs() <= dy,
        };
        if !ok {
            continue;
        }
        let d = dx as f64 * dx as f64 + dy as f64 * dy as f64;
        if d < best_d {
            best_d = d;
            best = Some(i);
        }
    }
    best
}

/// The rename box's height for a measured text height: at most six lines, plus the box's own margin.
fn rename_box_height(measured: i32, line_h: i32, s: f32) -> i32 {
    measured.min(line_h * 6) + (6.0 * s) as i32
}

/// The name text as committed: line breaks dropped, trimmed (C# `Replace("\r", "").Replace("\n", "").Trim()`).
fn clean_name(text: &str) -> String {
    text.replace(['\r', '\n'], "").trim().to_string()
}

/// The UTF-16 length of the part before the last dot, when there is one past the start (C# `LastIndexOf('.') > 0`).
fn stem_length(text: &str) -> Option<i32> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let dot = units.iter().rposition(|&c| c == '.' as u16)?;
    (dot > 0).then_some(dot as i32)
}

/// C# `label.StartsWith(typed, StringComparison.CurrentCultureIgnoreCase)`: the user's locale, linguistic casing, case
/// ignored (what .NET asks NLS for: `FindNLSStringEx` with FIND_STARTSWITH | NORM_IGNORECASE | NORM_LINGUISTIC_CASING).
fn starts_with_ignore_case(label: &str, typed: &str) -> bool {
    if typed.is_empty() {
        return true;
    }
    let src: Vec<u16> = label.encode_utf16().collect();
    let val: Vec<u16> = typed.encode_utf16().collect();
    if src.is_empty() {
        return false;
    }
    let flags = FIND_STARTSWITH | NORM_IGNORECASE.0 | NORM_LINGUISTIC_CASING.0;
    let found = unsafe { FindNLSStringEx(PCWSTR::null(), flags, &src, &val, None, None, None, LPARAM(0)) };
    found >= 0
}

/// Clears the shell-drag names when the drag ends, even by a panic (C# `finally`).
struct ShellDragReset;

impl Drop for ShellDragReset {
    fn drop(&mut self) {
        SHELL_DRAG_NAMES.with(|s| *s.borrow_mut() = None);
    }
}

impl DesktopLayer {
    /// Set while a shelf's desktop icons are in a shell drag: dropped here, the shelf takes them out itself.
    pub fn shelf_drag() -> bool {
        SHELF_DRAG_NAMES.with(|s| s.borrow().is_some())
    }
    /// C# `ShelfDragNames` (read).
    pub fn shelf_drag_names() -> Option<Vec<String>> {
        SHELF_DRAG_NAMES.with(|s| s.borrow().clone())
    }
    /// C# `ShelfDragNames = ...` (set by ShelfWindow around its shell drag).
    pub fn set_shelf_drag_names(names: Option<Vec<String>>) {
        SHELF_DRAG_NAMES.with(|s| *s.borrow_mut() = names);
    }
    fn shell_drag_names() -> Option<Vec<String>> {
        SHELL_DRAG_NAMES.with(|s| s.borrow().clone())
    }
    /// A screen point in this layer's client coordinates.
    pub fn to_client(&self, screen: Point) -> Point {
        let b = self.screen.borrow().bounds;
        Point::new(screen.x - b.x, screen.y - b.y)
    }
    fn screen_origin(&self) -> Point {
        self.screen.borrow().bounds.location()
    }
    fn is_selected(&self, name: &str) -> bool {
        self.selected.borrow().contains_key(name)
    }

    // ---- Mouse ---------------------------------------------------------------------------------------------------

    /// C# `OnMouseMove`: hover, drag starts (ghost, marquee, right box), drop preview and targets.
    pub(crate) fn mouse_move(&self, e: &MouseEventArgs) {
        let now = cursor_position();
        let down = self.input.down_screen.get();
        let ds = SystemInformation::drag_size();
        let moved = (now.x - down.x).abs() > ds.width || (now.y - down.y).abs() > ds.height;
        match self.input.drag.get() {
            LayerDrag::ItemPending if moved => {
                let names = self.selected_names();
                *self.input.drag_names.borrow_mut() = names.clone();
                if names.is_empty() {
                    self.input.drag.set(LayerDrag::None);
                    self.base.set_capture(false);
                    return;
                }
                self.input.drag.set(LayerDrag::ItemGhost);
                self.app().set_moving_icons(true);
                // Every dragged icon moves at its own spot, as on Windows' desktop, not piled under the mouse.
                let ghost = match self.ghost_of(&names, down) {
                    Some(g) => g,
                    None => DragGhost::from_names(&names, self.icon_px(), self.s()),
                };
                *self.input.ghost.borrow_mut() = Some(ghost.clone());
                ghost.move_to(now);
                return;
            }
            LayerDrag::ItemGhost => {
                let app = self.app();
                let ghost = self.input.ghost.borrow().clone();
                if let Some(g) = &ghost {
                    g.move_to(now);
                }
                let names = self.input.drag_names.borrow().clone();
                if let Some(over) = app.layer_at(now) {
                    let target = over.drop_target_at(over.to_client(now), &names);
                    over.show_drop_target(target.as_deref());
                    let tip = app.drop_tip(self.base.handle(), &names, target.as_deref(), modifier_keys());
                    if let Some(g) = &ghost {
                        g.set_tip(tip.0.as_deref(), tip.1.as_deref());
                    }
                    // Over plain desktop: light up the cells the icons would land on.
                    if target.is_none() {
                        app.preview_drop(&names, now.x - down.x, now.y - down.y, now);
                    } else {
                        app.clear_drop_preview();
                    }
                } else {
                    app.clear_drop_preview();
                    for l in app.layers() {
                        l.show_drop_target(None);
                    }
                    if let Some(g) = &ghost {
                        g.set_tip(None, None);
                    }
                    // Over another app (an Explorer window, a chat, a browser): hand over to the shell's own drag.
                    if app.shelf_at(now).is_none() {
                        self.end_ghost();
                        self.input.drag.set(LayerDrag::None);
                        self.base.set_capture(false);
                        self.shell_drag(&names);
                    }
                }
                return;
            }
            LayerDrag::Marquee => {
                let c = self.to_client(now);
                let d = self.to_client(down);
                let old = self.input.marquee.get();
                let m = Rect::from_ltrb(c.x.min(d.x), c.y.min(d.y), c.x.max(d.x) + 1, c.y.max(d.y) + 1);
                self.input.marquee.set(Some(m));
                if let Some(o) = old {
                    self.invalidate_rect(o.inflate(2, 2));
                }
                self.invalidate_rect(m.inflate(2, 2));
                let icons = self.icons();
                for it in icons.iter() {
                    let in_box = self.hit_box(it).intersects_with(m);
                    let was = self.input.marquee_base.borrow().contains_key(&it.name);
                    // Ctrl flips what the box covers; otherwise the box adds to what was selected before (Shift) or to
                    // nothing.
                    let want = if modifier_keys().has(Keys::Control) { in_box ^ was } else { in_box || was };
                    let changed = if want {
                        self.selected.borrow_mut().try_add(it.name.clone(), ())
                    } else {
                        self.selected.borrow_mut().remove(&it.name).is_some()
                    };
                    if changed {
                        self.invalidate_icon(Some(it));
                    }
                }
                self.render();
                return;
            }
            LayerDrag::RightPending if (now.x - down.x).abs() > 6 || (now.y - down.y).abs() > 6 => {
                self.input.drag.set(LayerDrag::RightBox);
                self.right_box_to(now, down);
                return;
            }
            LayerDrag::RightBox => {
                self.right_box_to(now, down);
                return;
            }
            _ => {}
        }
        let h = self.icon_at(e.location()).map(|i| i.name);
        let cur = self.hover_name.borrow().clone();
        if !same_name(h.as_deref(), cur.as_deref()) {
            self.invalidate_name(cur.as_deref());
            *self.hover_name.borrow_mut() = h.clone();
            self.invalidate_name(h.as_deref());
            self.render();
        }
    }
    /// C# `case Drag.RightBox`: the new-shelf box follows the mouse.
    fn right_box_to(&self, now: Point, down: Point) {
        let c = self.to_client(now);
        let d = self.to_client(down);
        if let Some(o) = self.input.new_shelf_box.get() {
            self.invalidate_rect(o.inflate(4, 4));
        }
        let nb = Rect::from_ltrb(c.x.min(d.x), c.y.min(d.y), c.x.max(d.x), c.y.max(d.y));
        self.input.new_shelf_box.set(Some(nb));
        self.invalidate_rect(nb.inflate(4, 4));
        self.render();
    }
    /// C# `OnMouseLeave`.
    pub(crate) fn mouse_leave(&self) {
        let cur = self.hover_name.borrow().clone();
        let Some(cur) = cur else { return };
        self.invalidate_name(Some(&cur));
        *self.hover_name.borrow_mut() = None;
        self.render();
    }
    /// C# `OnMouseDown`: selection, activation, drag pending, right press.
    pub(crate) fn mouse_down(&self, e: &MouseEventArgs) {
        let down = cursor_position();
        self.input.down_screen.set(down);
        let app = self.app();
        app.note_desktop_point(down);
        self.base.activate();
        for l in app.layers() {
            if !std::ptr::eq(Rc::as_ptr(&l), self) {
                l.clear_selection();
            }
        }
        let it = self.icon_at(e.location());
        if e.button == MouseButtons::RIGHT {
            match &it {
                None => {
                    self.input.drag.set(LayerDrag::RightPending);
                    self.base.set_capture(true);
                }
                Some(it) if !self.is_selected(&it.name) => self.select(&it.name, true),
                Some(_) => {}
            }
            return;
        }
        if e.button != MouseButtons::LEFT {
            return;
        }
        self.input.focus_shown.set(false);
        let before = self.selected.borrow().clone();
        let mods = modifier_keys();
        if let Some(it) = it {
            if mods.has(Keys::Control) {
                let removed = self.selected.borrow_mut().remove(&it.name).is_some();
                if !removed {
                    self.selected.borrow_mut().insert(it.name.clone(), ());
                }
                *self.input.anchor.borrow_mut() = Some(it.name.clone());
                self.set_focus_name(&it.name);
            } else if mods.has(Keys::Shift) && self.input.anchor.borrow().is_some() {
                let anchor = self.input.anchor.borrow().clone().unwrap_or_default();
                self.select_range(&anchor, &it.name);
            } else if !self.is_selected(&it.name) {
                self.select(&it.name, true);
            } else {
                self.set_focus_name(&it.name);
            }
            self.render_changed(&before);
            self.input.drag.set(LayerDrag::ItemPending);
            self.base.set_capture(true);
            return;
        }
        // Empty desktop: a selection box (Ctrl and Shift add to what is selected).
        let base = if (mods & (Keys::Control | Keys::Shift)).0 != 0 { self.selected.borrow().clone() } else { CiSet::new() };
        let base_empty = base.is_empty();
        *self.input.marquee_base.borrow_mut() = base;
        if base_empty && !self.selected.borrow().is_empty() {
            self.selected.borrow_mut().clear();
            self.render_changed(&before);
        }
        self.input.drag.set(LayerDrag::Marquee);
        self.base.set_capture(true);
    }
    /// C# `OnMouseUp`: drops, marquee end, menus, new-shelf box.
    pub(crate) fn mouse_up(&self, e: &MouseEventArgs) {
        self.base.set_capture(false);
        let was = self.input.drag.replace(LayerDrag::None);
        let at = cursor_position();
        let app = self.app();
        match was {
            LayerDrag::ItemPending => {
                // A plain click on one of several selected icons leaves just that one selected.
                if (modifier_keys() & (Keys::Control | Keys::Shift)).0 == 0
                    && let Some(one) = self.icon_at(e.location())
                    && self.selected.borrow().len() > 1
                {
                    self.select(&one.name, true);
                }
                return;
            }
            LayerDrag::ItemGhost => {
                let names = self.input.drag_names.borrow().clone();
                self.end_ghost();
                for l in app.layers() {
                    l.show_drop_target(None);
                }
                if let Some(shelf) = app.shelf_at(at) {
                    shelf.take_shelved(&names, at);
                    app.reload_layers(false);
                    return;
                }
                if let Some(layer) = app.layer_at(at) {
                    layer.drop_icons(&names, self.input.down_screen.get(), at, modifier_keys());
                }
                return;
            }
            LayerDrag::Marquee => {
                if let Some(mr) = self.input.marquee.get() {
                    self.invalidate_rect(mr.inflate(2, 2));
                }
                self.input.marquee.set(None);
                self.render();
                return;
            }
            LayerDrag::RightBox => {
                if let Some(nb) = self.input.new_shelf_box.get() {
                    // The box stays while its menu is open, and goes when the menu closes (made or cancelled).
                    let o = self.screen_origin();
                    let r = Rect::new(nb.x + o.x, nb.y + o.y, nb.width, nb.height);
                    let me = self.me.clone();
                    app.offer_new_shelf(
                        r,
                        at,
                        Box::new(move || {
                            let Some(l) = me.upgrade() else { return };
                            let Some(b) = l.input.new_shelf_box.get() else { return };
                            l.invalidate_rect(b.inflate(4, 4));
                            l.input.new_shelf_box.set(None);
                            l.render();
                        }),
                    );
                }
                return;
            }
            _ => {}
        }
        if e.button == MouseButtons::RIGHT {
            if let Some(it) = self.icon_at(e.location()) {
                if !self.is_selected(&it.name) {
                    self.select(&it.name, true);
                }
                self.item_menu(at);
            } else {
                self.clear_selection();
                self.background_menu(at);
            }
        }
    }
    /// C# `OnMouseDoubleClick`: opens an icon, or hides everything on empty desktop.
    pub(crate) fn mouse_double_click(&self, e: &MouseEventArgs) {
        if e.button != MouseButtons::LEFT {
            return;
        }
        if let Some(it) = self.icon_at(e.location()) {
            ShellOps::open(self.base.handle(), &it.name);
            return;
        }
        let app = self.app();
        let hides = app.settings.borrow().double_click_hides;
        if hides {
            app.toggle_hide_all();
        }
    }
    /// Removes the drag ghost.
    pub(crate) fn end_ghost(&self) {
        // Safe during teardown: the app may already be gone (WM_DESTROY at exit).
        if let Some(app) = self.app.upgrade() {
            app.set_moving_icons(false);
        }
        let ghost = self.input.ghost.borrow_mut().take();
        if let Some(g) = ghost {
            g.close();
        }
    }
    /// Selects an icon (alone, or added to the selection).
    pub(crate) fn select(&self, name: &str, only: bool) {
        let before = self.selected.borrow().clone();
        {
            let mut sel = self.selected.borrow_mut();
            if only {
                sel.clear();
            }
            sel.insert(name, ());
        }
        *self.input.anchor.borrow_mut() = Some(name.to_string());
        let old = self.focus_name.borrow().clone();
        self.invalidate_name(old.as_deref());
        *self.focus_name.borrow_mut() = Some(name.to_string());
        self.render_changed(&before);
    }
    /// Redraws the icons whose selection changed since `before` (and the focused one).
    pub(crate) fn render_changed(&self, before: &CiSet) {
        let icons = self.icons();
        let changed: Vec<&LayerIcon> = {
            let sel = self.selected.borrow();
            icons.iter().filter(|i| before.contains_key(&i.name) != sel.contains_key(&i.name)).collect()
        };
        for i in changed {
            self.invalidate_icon(Some(i));
        }
        let focus = self.focus_name.borrow().clone();
        self.invalidate_name(focus.as_deref());
        // One selected icon shows its whole name: the ones that just gained or lost that need redrawing too.
        for n in before.keys() {
            self.invalidate_name(Some(n));
        }
        self.render();
    }
    /// Moves the keyboard focus to an icon.
    pub(crate) fn set_focus_name(&self, name: &str) {
        let old = self.focus_name.borrow().clone();
        self.invalidate_name(old.as_deref());
        *self.focus_name.borrow_mut() = Some(name.to_string());
        self.invalidate_name(Some(name));
    }
    /// Icons between two, in reading order (by row, then column), as Shift+click on the desktop selects.
    pub(crate) fn select_range(&self, from: &str, to: &str) {
        let order = reading_order(&self.icons()); // the desktop fills columns first
        let a = order.iter().position(|i| eq_ignore_case(&i.name, from));
        let b = order.iter().position(|i| eq_ignore_case(&i.name, to));
        let mut sel = self.selected.borrow_mut();
        sel.clear();
        // `to` is the clicked icon, always there (the C# threw after clearing when it was not).
        let Some(b) = b else { return };
        let a = a.unwrap_or(b);
        for it in &order[a.min(b)..=a.max(b)] {
            sel.insert(it.name.clone(), ());
        }
        drop(sel);
        *self.focus_name.borrow_mut() = Some(to.to_string());
    }

    // ---- Moving icons on the desktop -----------------------------------------------------------------------------

    /// A drop target icon (folder, Recycle Bin, program) under a client point that is not one of `dragged`.
    pub fn drop_target_at(&self, client: Point, dragged: &[String]) -> Option<String> {
        let it = self.icon_at(client)?;
        if dragged.iter().any(|d| eq_ignore_case(d, &it.name)) {
            return None;
        }
        if self.app().is_drop_target(&it.name) { Some(it.name) } else { None }
    }
    /// Lights up the icon a drag would drop on (None: none).
    pub fn show_drop_target(&self, name: Option<&str>) {
        let cur = self.drop_name.borrow().clone();
        if same_name(name, cur.as_deref()) {
            return;
        }
        self.invalidate_name(cur.as_deref());
        *self.drop_name.borrow_mut() = name.map(String::from);
        self.invalidate_name(name);
        self.render();
    }
    /// Our own icons dropped on this monitor: onto a folder (or the Recycle Bin, or a program) they go through the
    /// shell, as Explorer would do it; anywhere else they move by the drag's distance.
    pub fn drop_icons(&self, names: &[String], from: Point, to: Point, mods: Keys) {
        let app = self.app();
        if let Some(target) = self.drop_target_at(self.to_client(to), names) {
            app.drop_on_item(self.base.handle(), names, &target, to, mods);
            return;
        }
        app.move_icons(names, to.x - from.x, to.y - from.y, to);
        let mut sel = self.selected.borrow_mut();
        for n in names {
            sel.try_add(n.clone(), ());
        }
    }
    /// Hands our icons to the shell's drag (over another app); a drop back on the desktop is still a move.
    pub(crate) fn shell_drag(&self, names: &[String]) {
        let app = self.app();
        let Some(group) = ItemGroup::from_desktop(&app.view, names) else { return };
        SHELL_DRAG_NAMES.with(|s| *s.borrow_mut() = Some(names.to_vec()));
        SHELL_DRAG_FROM.with(|f| f.set(self.input.down_screen.get()));
        {
            let _reset = ShellDragReset;
            // Modal: the drag loop runs every message (our own drop target included) until the drop.
            ShellOps::drag(self.base.handle(), &group);
        }
        app.check_soon();
        drop(group);
    }

    // ---- Menus ---------------------------------------------------------------------------------------------------

    /// The shell's menu for the selected icons.
    pub(crate) fn item_menu(&self, screen: Point) {
        let names = self.selected_names();
        if names.is_empty() {
            return;
        }
        let app = self.app();
        let Some(group) = ItemGroup::from_desktop(&app.view, &names) else { return };
        let verb = ShellOps::context_menu(self.base.handle(), &group, screen, modifier_keys().has(Keys::Shift));
        let verb = verb.as_deref();
        if verb == Some("rename") && names.len() == 1 {
            self.begin_rename(&names[0]);
        }
        if verb == Some("cut") {
            app.mark_cut(&names);
        } else if verb == Some("copy") {
            app.clear_cut();
        }
        app.check_soon();
        drop(group);
    }
    /// The desktop's background menu (keeping icon positions through Refresh and friends; new items placed here).
    pub(crate) fn background_menu(&self, screen: Point) {
        let app = self.app();
        app.note_desktop_point(screen);
        let before = app.desktop_names();
        let positions = app.visible_positions();
        let (_, top_level) = ShellOps::background_menu(self.base.handle(), &app.view, screen, modifier_keys().has(Keys::Shift));
        // Refresh (and the other plain commands) makes Explorer reload its list, and it brings every hidden shelved
        // icon back for a moment, bumping the others aside. Only Sort by and View (submenus) arrange icons on purpose;
        // after anything else every icon goes back where it was.
        if top_level {
            app.keep_positions(Rc::new(positions), 5000);
        }
        // New folder, New text document, Paste: the new items go where the menu was opened, and a new one Explorer
        // wants named gets our own name box (Explorer's would be in its hidden list). The menu stays open as long as
        // the user likes, so this watches for a while.
        app.place_new(before, screen, true, 30000);
    }

    // ---- Keys ----------------------------------------------------------------------------------------------------

    /// C# `OnKeyDown`: Enter, Delete, F2, F5, Ctrl+A/C/X/V, Ctrl+Shift+C, arrows, Apps.
    pub(crate) fn key_down(&self, e: &KeyEventArgs) {
        if self.input.rename_box.borrow().is_some() {
            return;
        }
        let names = self.selected_names();
        let app = self.app();
        let hwnd = self.base.handle();
        let k = e.key_code();
        match k {
            Keys::Enter => {
                for n in names.iter().take(15) {
                    ShellOps::open(hwnd, n);
                }
            }
            Keys::F2 => {
                if names.len() == 1 {
                    self.begin_rename(&names[0]);
                }
            }
            Keys::F5 => {
                IconCache::forget(None);
                app.reload_layers(true);
            }
            Keys::Delete => self.verb(&names, "delete", e.shift()),
            Keys::A if e.control() => {
                for l in app.layers() {
                    l.select_all();
                }
            }
            Keys::C if e.control() && e.shift() => {
                // Copy as path, as in Explorer: each full path in quotes, one per line.
                if !names.is_empty() {
                    app.clear_cut();
                    ShellOps::copy_as_path(&names);
                }
            }
            Keys::C if e.control() => {
                app.clear_cut();
                self.verb(&names, "copy", false);
            }
            Keys::X if e.control() => {
                // Faded at once; Windows' cut command takes a moment to come back.
                app.mark_cut(&names);
                self.verb(&names, "cut", false);
            }
            Keys::V if e.control() => {
                let before = app.desktop_names();
                ShellOps::background_verb(hwnd, &app.view, "paste");
                let at = app.last_desktop_point().unwrap_or_else(cursor_position);
                app.place_new(before, at, false, 4000);
            }
            Keys::Escape => self.clear_selection(),
            Keys::Apps => {
                let icons = self.icons();
                let first = names.first().and_then(|n| icons.iter().find(|i| i.name == *n));
                match first {
                    Some(fi) => {
                        let b = fi.r#box;
                        let at = self.base.point_to_screen(Point::new(b.x + b.width / 2, b.y + b.height / 2));
                        self.item_menu(at);
                    }
                    None => self.background_menu(cursor_position()),
                }
            }
            Keys::Left | Keys::Right | Keys::Up | Keys::Down => {
                self.move_focus(k, e.shift());
                e.set_handled();
            }
            _ => {}
        }
    }
    /// C# `OnKeyPress`: type-to-find.
    pub(crate) fn key_press(&self, e: &KeyPressEventArgs) {
        if self.input.rename_box.borrow().is_some() || e.key_char.is_control() {
            return;
        }
        // Type the start of a name to jump to it, as on the desktop.
        let timer = &self.input.type_timer;
        timer.stop();
        self.input.typed.borrow_mut().push(e.key_char);
        let me = self.me.clone();
        timer.on_tick(move |_| {
            if let Some(l) = me.upgrade() {
                l.type_reset();
            }
        });
        timer.start();
        let typed = self.input.typed.borrow().clone();
        let ordered = reading_order(&self.icons());
        let hit = ordered.iter().find(|i| starts_with_ignore_case(&i.label, &typed));
        if let Some(hit) = hit {
            self.input.focus_shown.set(true);
            self.select(&hit.name, true);
        }
    }
    /// The type-to-find timer ran out.
    pub(crate) fn type_reset(&self) {
        self.input.type_timer.stop();
        self.input.typed.borrow_mut().clear();
    }
    pub(crate) fn select_all(&self) {
        let icons = self.icons();
        {
            let mut sel = self.selected.borrow_mut();
            for i in icons.iter() {
                sel.insert(i.name.clone(), ());
            }
        }
        self.render_all();
    }
    /// Runs a shell verb on icons.
    pub(crate) fn verb(&self, names: &[String], verb: &str, shift: bool) {
        if names.is_empty() {
            return;
        }
        let app = self.app();
        if let Some(group) = ItemGroup::from_desktop(&app.view, names) {
            ShellOps::invoke(self.base.handle(), &group, verb, shift);
        }
        app.check_soon();
    }
    /// Arrow keys: to the nearest icon that way.
    pub(crate) fn move_focus(&self, key: Keys, extend: bool) {
        let icons = self.icons();
        if icons.is_empty() {
            return;
        }
        let focus = self.focus_name.borrow().clone();
        let from = focus.as_deref().and_then(|f| icons.iter().position(|i| eq_ignore_case(&i.name, f))).unwrap_or(0);
        let boxes: Vec<Rect> = icons.iter().map(|i| i.r#box).collect();
        let Some(best) = nearest_in_direction(&boxes, from, key) else { return };
        let name = icons[best].name.clone();
        self.input.focus_shown.set(true);
        if extend {
            self.selected.borrow_mut().insert(name.clone(), ());
            *self.focus_name.borrow_mut() = Some(name);
            self.render_all();
        } else {
            self.select(&name, true);
        }
    }

    // ---- Rename --------------------------------------------------------------------------------------------------

    /// Our name box over an icon (multi-line, grows with the text, Enter commits, Esc cancels).
    pub fn begin_rename(&self, name: &str) {
        let icons = self.icons();
        let Some(it) = icons.iter().find(|i| eq_ignore_case(&i.name, name)).cloned() else { return };
        self.select(name, true);
        // C# `renameBox?.Close()`: closing the open box takes its focus, which commits its rename. That commit is run
        // here first, so the box is not closed again from inside its own destruction.
        let old_finish = self.input.rename_finish.borrow_mut().take();
        if let Some(finish) = old_finish {
            finish(true);
        }
        let old = self.input.rename_box.borrow_mut().take();
        if let Some(old) = old {
            old.base().close();
        }
        let s = self.s();
        let lr = self.label_rect(&it, true);
        // The name without its extension is selected, as Explorer does, so typing keeps the type.
        let text = ShellOps::edit_name(name, &it.label);
        let tb = TextBox::new(true, HorizontalAlignment::Center);
        // C# BorderStyle.FixedSingle; Multiline with WordWrap (no horizontal scrolling) and no scroll bars. Long names
        // wrap onto more lines, as in Explorer's box; Enter still finishes (see the key handler).
        tb.base().set_create_params(|p| {
            p.style |= WS_BORDER;
            p.style &= !WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        });
        tb.base().set_text(&text);
        tb.set_font(FontSpec::pixels("Segoe UI", 12.0 * s));
        tb.base().set_right_to_left(Some(L::ar()));
        let font = Font::new("Segoe UI", 12.0 * s, FontStyle::REGULAR);
        // The label's width (a little more), as tall as the name needs.
        let w = it.r#box.width + (6.0 * s) as i32;
        let line_h = font.height();
        let measure_w = w - (8.0 * s) as i32;
        let height_for = Rc::new(move |t: &str| {
            let flags = TextFormatFlags(TextFormatFlags::WORD_BREAK.0 | TextFormatFlags::TEXT_BOX_CONTROL.0);
            let size = TextRenderer::measure_text_with(if t.is_empty() { " " } else { t }, &font, Size::new(measure_w, i32::MAX), flags);
            rename_box_height(size.height, line_h, s)
        });
        let h = height_for(&text);
        tb.base().set_bounds(Rect::new(0, 0, w, h));
        let o = self.screen_origin();
        let screen = Rect::new(o.x + it.r#box.x - (w - it.r#box.width) / 2, o.y + lr.y as i32 - (1.0 * s) as i32, w, h);
        let f = Form::new(CreateParams::popup().with_ex_style(WS_EX_TOOLWINDOW));
        f.base().set_back_color(Some(Color::WHITE));
        f.base().set_owner(self.base.handle());
        f.base().add_child(&tb.as_control());

        let done = Rc::new(Cell::new(false));
        let finish: Rc<dyn Fn(bool)> = {
            let me = self.me.clone();
            let (wf, wtb) = (Rc::downgrade(&f), Rc::downgrade(&tb));
            let (name, text) = (name.to_string(), text.clone());
            Rc::new(move |ok: bool| {
                if done.replace(true) {
                    return;
                }
                let Some(layer) = me.upgrade() else { return };
                let v = wtb.upgrade().map(|tb| clean_name(&tb.base().text())).unwrap_or_default();
                let f = wf.upgrade();
                // The layer's rename state is this box's unless a newer box has taken over (C# cleared it always,
                // but only ever ran this before the next box was set).
                let current = layer.input.rename_box.borrow().as_ref().map(Rc::as_ptr);
                if current.is_none() || current == f.as_ref().map(Rc::as_ptr) {
                    *layer.input.rename_box.borrow_mut() = None;
                    *layer.input.renaming_name.borrow_mut() = None;
                    *layer.input.rename_finish.borrow_mut() = None;
                }
                layer.invalidate_name(Some(&name));
                layer.render();
                if let Some(f) = f {
                    f.base().close();
                }
                if !ok || v.is_empty() || v == text {
                    return;
                }
                let app = layer.app();
                if let Some(g) = ItemGroup::from_desktop(&app.view, std::slice::from_ref(&name))
                    && ShellOps::rename(layer.base.handle(), &g, &v)
                {
                    IconCache::forget(Some(&name));
                    app.check_soon();
                }
            })
        };
        {
            let finish = finish.clone();
            tb.base().key_down.add(move |e| {
                if e.key_code() == Keys::Enter {
                    e.suppress();
                    finish(true);
                } else if e.key_code() == Keys::Escape {
                    e.suppress();
                    finish(false);
                }
            });
        }
        {
            let finish = finish.clone();
            tb.base().lost_focus.add(move |_| finish(true));
        }
        {
            let (wf, wtb) = (Rc::downgrade(&f), Rc::downgrade(&tb));
            tb.base().text_changed.add(move |_| {
                let (Some(f), Some(tb)) = (wf.upgrade(), wtb.upgrade()) else { return };
                let nh = height_for(&tb.base().text());
                if nh == f.base().height() {
                    return;
                }
                f.base().set_height(nh);
                tb.base().set_height(nh);
            });
        }
        *self.input.renaming_name.borrow_mut() = Some(name.to_string());
        self.invalidate_name(Some(name));
        self.render();
        *self.input.rename_box.borrow_mut() = Some(f.clone());
        *self.input.rename_finish.borrow_mut() = Some(finish.clone());
        f.base().set_bounds(screen);
        f.base().show();
        f.base().set_bounds(screen); // after Show: a form shown first takes a minimum height of its own
        f.base().activate();
        tb.base().focus();
        match stem_length(&text) {
            Some(dot) if !std::path::Path::new(name).is_dir() => tb.select(0, dot),
            _ => tb.select_all(),
        }
    }

    // ---- Drops from other apps -----------------------------------------------------------------------------------

    /// The shared CLSID_DragDropHelper (drag images over our window).
    pub(crate) fn helper() -> Option<IDropTargetHelper> {
        HELPER.with(|h| {
            h.get_or_init(|| {
                unsafe { CoCreateInstance::<_, IDropTargetHelper>(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }
                    .ok()
                    .map(ManuallyDrop::new)
            })
            .as_deref()
            .cloned()
        })
    }
    /// Where a drop at a screen point goes: an icon that takes drops, or the desktop folder itself (None name).
    pub(crate) fn drop_target_for(&self, screen: Point) -> Option<String> {
        let dragged = Self::shell_drag_names().or_else(Self::shelf_drag_names).unwrap_or_default();
        self.drop_target_at(self.to_client(screen), &dragged)
    }
    /// Forwards a drag to the shell drop target under it (enter or over).
    pub(crate) fn forward(&self, e: &DragEventArgs, enter: bool) {
        let pt = Point::new(e.x, e.y);
        let want = self.drop_target_for(pt);
        self.show_drop_target(want.as_deref());
        // Our own icons over plain desktop: a move, handled by us, never a file operation.
        let own = SHELL_DRAG_NAMES.with(|s| s.borrow().is_some()) || Self::shelf_drag();
        if own && want.is_none() {
            let fwd = self.input.fwd.borrow_mut().take();
            if let Some(f) = fwd {
                unsafe {
                    let _ = f.DragLeave();
                }
                *self.input.fwd_name.borrow_mut() = None;
            }
            e.effect.set(DROPEFFECT_MOVE);
            return;
        }
        let target = want.unwrap_or_else(|| self.app().desktop_dir.clone());
        let p = POINTL { x: pt.x, y: pt.y };
        let keys = MODIFIERKEYS_FLAGS(e.key_state);
        let mut effect = DROPEFFECT(e.allowed_effect);
        let cur = self.input.fwd.borrow().clone();
        let cur_name = self.input.fwd_name.borrow().clone();
        match cur {
            Some(f) if !enter && same_name(cur_name.as_deref(), Some(&target)) => unsafe {
                let _ = f.DragOver(keys, p, &mut effect);
            },
            cur => {
                if let Some(old) = cur {
                    unsafe {
                        let _ = old.DragLeave();
                    }
                }
                let next = ShellOps::drop_target(self.base.handle(), &target);
                *self.input.fwd.borrow_mut() = next.clone();
                *self.input.fwd_name.borrow_mut() = Some(target);
                *self.input.fwd_data.borrow_mut() = e.data.clone();
                let (Some(f), Some(d)) = (next, e.data.clone()) else {
                    e.effect.set(DROPEFFECT_NONE);
                    return;
                };
                unsafe {
                    let _ = f.DragEnter(&d, keys, p, &mut effect);
                }
            }
        }
        e.effect.set(effect.0);
    }
}

/// C# `OnDragEnter/Over/Leave/DragDrop` (registered with `forms::dragdrop::register` in `on_handle_created`).
impl DropTarget for DesktopLayer {
    fn on_drag_enter(&self, e: &DragEventArgs) {
        self.forward(e, true);
        self.input.last_effect.set(e.effect.get());
        let p = POINT { x: e.x, y: e.y };
        if let (Some(h), Some(d)) = (Self::helper(), e.data.as_ref()) {
            unsafe {
                let _ = h.DragEnter(self.base.handle(), d, &p, DROPEFFECT(e.effect.get()));
            }
        }
    }
    fn on_drag_over(&self, e: &DragEventArgs) {
        self.forward(e, false);
        self.input.last_effect.set(e.effect.get());
        let p = POINT { x: e.x, y: e.y };
        if let Some(h) = Self::helper() {
            unsafe {
                let _ = h.DragOver(&p, DROPEFFECT(e.effect.get()));
            }
        }
    }
    fn on_drag_leave(&self) {
        if let Some(h) = Self::helper() {
            unsafe {
                let _ = h.DragLeave();
            }
        }
        let fwd = self.input.fwd.borrow_mut().take();
        if let Some(f) = fwd {
            unsafe {
                let _ = f.DragLeave();
            }
        }
        *self.input.fwd_name.borrow_mut() = None;
        *self.input.fwd_data.borrow_mut() = None;
        self.show_drop_target(None);
    }
    fn on_drag_drop(&self, e: &DragEventArgs) {
        let pt = Point::new(e.x, e.y);
        let p = POINT { x: pt.x, y: pt.y };
        if let (Some(h), Some(d)) = (Self::helper(), e.data.as_ref()) {
            unsafe {
                let _ = h.Drop(d, &p, DROPEFFECT(self.input.last_effect.get()));
            }
        }
        self.show_drop_target(None);
        let no_fwd = self.input.fwd.borrow().is_none();
        if Self::shelf_drag() && no_fwd {
            e.effect.set(DROPEFFECT_NONE);
            return;
        }
        if let Some(own) = Self::shell_drag_names()
            && no_fwd
        {
            // Our icons came back to the desktop: just move them, and tell the source nothing happened to the
            // files. The move waits until the drag loop is over.
            let from = SHELL_DRAG_FROM.with(|f| f.get());
            e.effect.set(DROPEFFECT_NONE);
            let me = self.me.clone();
            crate::forms::invoke(move || {
                if let Some(l) = me.upgrade() {
                    l.app().move_icons(&own, pt.x - from.x, pt.y - from.y, pt);
                }
            });
            return;
        }
        let fwd = self.input.fwd.borrow().clone();
        let data = self.input.fwd_data.borrow().clone();
        let (Some(f), Some(d)) = (fwd, data) else {
            e.effect.set(DROPEFFECT_NONE);
            return;
        };
        let app = self.app();
        let fwd_name = self.input.fwd_name.borrow().clone();
        let to_desktop = same_name(fwd_name.as_deref(), Some(&app.desktop_dir));
        if let Some(mine) = Self::shell_drag_names().or_else(Self::shelf_drag_names)
            && !to_desktop
        {
            // Our own icons onto the Recycle Bin, a folder or a program: once the drag is over, the shell gets a
            // fresh drop of them, as Explorer's desktop does. Forwarding the drag's own data from inside the drag
            // loop left the files where they were.
            let onto = fwd_name.unwrap_or_default();
            let mods = modifier_keys();
            unsafe {
                let _ = f.DragLeave();
            }
            *self.input.fwd.borrow_mut() = None;
            *self.input.fwd_name.borrow_mut() = None;
            *self.input.fwd_data.borrow_mut() = None;
            e.effect.set(DROPEFFECT_NONE);
            let me = self.me.clone();
            crate::forms::invoke(move || {
                if let Some(l) = me.upgrade() {
                    l.app().drop_on_item(l.base.handle(), &mine, &onto, pt, mods);
                }
            });
            return;
        }
        let mut effect = DROPEFFECT(e.allowed_effect);
        let before = if to_desktop { Some(app.desktop_names()) } else { None };
        unsafe {
            let _ = f.Drop(&d, MODIFIERKEYS_FLAGS(e.key_state), POINTL { x: pt.x, y: pt.y }, &mut effect);
        }
        e.effect.set(effect.0);
        *self.input.fwd.borrow_mut() = None;
        *self.input.fwd_name.borrow_mut() = None;
        *self.input.fwd_data.borrow_mut() = None;
        // Files moved or copied onto the desktop appear where they were dropped (the shell copies in the background).
        if let Some(before) = before {
            app.place_new(before, pt, false, 4000);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Pt;

    fn icon(name: &str, x: i32, y: i32) -> LayerIcon {
        LayerIcon { name: name.into(), index: 0, pos: Pt::new(x, y), label: name.into(), r#box: Rect::new(x, y, 76, 90) }
    }

    #[test]
    fn reading_order_is_by_column_then_row() {
        let icons = [icon("c", 100, 0), icon("b", 0, 100), icon("a", 0, 0), icon("d", 100, 100)];
        let names: Vec<String> = reading_order(&icons).into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["a", "b", "c", "d"]);
    }

    #[test]
    fn arrows_go_to_the_nearest_icon_that_way() {
        // A 3 x 2 grid of 100 px cells.
        let boxes: Vec<Rect> =
            [(0, 0), (100, 0), (200, 0), (0, 100), (100, 100), (200, 100)].iter().map(|&(x, y)| Rect::new(x, y, 76, 90)).collect();
        assert_eq!(nearest_in_direction(&boxes, 0, Keys::Right), Some(1));
        assert_eq!(nearest_in_direction(&boxes, 0, Keys::Down), Some(3));
        assert_eq!(nearest_in_direction(&boxes, 0, Keys::Left), None);
        assert_eq!(nearest_in_direction(&boxes, 0, Keys::Up), None);
        assert_eq!(nearest_in_direction(&boxes, 5, Keys::Left), Some(4));
        assert_eq!(nearest_in_direction(&boxes, 5, Keys::Up), Some(2));
        // The diagonal is inside the cone (|dy| <= dx): from 0, Right also reaches 4 but 1 is nearer.
        let diag = vec![Rect::new(0, 0, 10, 10), Rect::new(100, 100, 10, 10)];
        assert_eq!(nearest_in_direction(&diag, 0, Keys::Right), Some(1));
        assert_eq!(nearest_in_direction(&diag, 0, Keys::Down), Some(1));
    }

    #[test]
    fn rename_box_grows_up_to_six_lines() {
        assert_eq!(rename_box_height(16, 16, 1.0), 22);
        assert_eq!(rename_box_height(200, 16, 1.0), 16 * 6 + 6);
        assert_eq!(rename_box_height(21, 21, 1.5), 21 + 9);
    }

    #[test]
    fn names_are_cleaned_and_stems_found() {
        assert_eq!(clean_name("  a\r\nb.txt \n"), "ab.txt");
        assert_eq!(stem_length("report.final.docx"), Some(12));
        assert_eq!(stem_length(".gitignore"), None);
        assert_eq!(stem_length("folder"), None);
        // UTF-16 units, as the edit box counts them.
        assert_eq!(stem_length("\u{1F600}x.txt"), Some(3));
    }

    #[test]
    fn same_name_treats_none_like_null() {
        assert!(same_name(None, None));
        assert!(same_name(Some("C:\\A"), Some("c:\\a")));
        assert!(!same_name(Some("a"), None));
        assert!(!same_name(None, Some("a")));
    }

    #[test]
    fn type_to_find_ignores_case() {
        assert!(starts_with_ignore_case("Recycle Bin", "rec"));
        assert!(starts_with_ignore_case("Recycle Bin", "RECYCLE B"));
        assert!(!starts_with_ignore_case("Recycle Bin", "bin"));
        assert!(!starts_with_ignore_case("", "a"));
        assert!(starts_with_ignore_case("abc", ""));
    }
}
