//! Moving, resizing, docking, the drags out of a shelf and the drops into it.

use crate::common::{CoreBox, Pt, eq_ignore_case};
use crate::desktop::ShellOps;
use crate::desktop::shell_com::{CLSID_DragDropHelper, IDropTargetHelper};
use crate::forms::dragdrop::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, MK_CONTROL, MK_SHIFT};
use crate::forms::{
    Cursor, DragEventArgs, DropTarget, Keys, MouseButtons, MouseEventArgs, Screen, SystemInformation, cursor_position, modifier_keys,
};
use crate::gfx::{Point, Rect, Size};
use crate::localization::L;
use crate::services::Log;
use crate::shelves_app::ShelvesApp;
use crate::ui::desk::DesktopLayer;
use crate::ui::shelf::drag_ghost::DragGhost;
use crate::ui::shelf::shelf_item::DropNames;
use crate::ui::shelf::shelf_window::ShelfWindow;
use crate::ui::shelf::shelf_window_items::{
    get_directory_name, get_file_name, get_path_root, items_of, path_combine, path_exists, portal_of,
};
use shelves_core::geometry::{Edge, ShelfGeometry};
use shelves_core::model::SortBy;
use std::cell::{Cell, OnceCell, RefCell};
use std::mem::ManuallyDrop;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::DROPEFFECT;
use windows::Win32::UI::Shell::{
    FOF_NO_CONNECTED_ELEMENTS, FOF_NOCONFIRMMKDIR, FileOperation, IFileOperation, IFileOperationProgressSink, IShellItem,
    SHCreateItemFromParsingName,
};
use windows::core::{HSTRING, PCWSTR};

/// C# `enum DragKind`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DragKind {
    #[default]
    None,
    TitlePending,
    Move,
    Resize,
    ItemPending,
    Marquee,
    TabPending,
    TabMove,
    ItemOut,
}

/// C# `[Flags] enum Edges { None = 0, Left = 1, Top = 2, Right = 4, Bottom = 8 }`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Edges(pub u8);

impl Edges {
    pub const NONE: Edges = Edges(0);
    pub const LEFT: Edges = Edges(1);
    pub const TOP: Edges = Edges(2);
    pub const RIGHT: Edges = Edges(4);
    pub const BOTTOM: Edges = Edges(8);
    pub const fn has(self, e: Edges) -> bool {
        self.0 & e.0 != 0
    }
}

impl std::ops::BitOr for Edges {
    type Output = Edges;
    fn bitor(self, o: Edges) -> Edges {
        Edges(self.0 | o.0)
    }
}

/// A shelf window's input state (the window embeds it as `input`).
pub struct InputState {
    pub(crate) ghost: RefCell<Option<Rc<DragGhost>>>,
    pub(crate) out_names: RefCell<Vec<String>>,
    pub(crate) dragged_tab: Cell<i32>,
    pub(crate) drag: Cell<DragKind>,
    pub(crate) resize_edges: Cell<Edges>,
    pub(crate) down_screen: Cell<Point>,
    pub(crate) down_window: Cell<Point>,
    pub(crate) down_open: Cell<CoreBox>,
    /// Open coordinates, scroll included.
    pub(crate) marquee_from: Cell<Point>,
    pub(crate) marquee_to: Cell<Point>,
    pub(crate) menu_open: Cell<bool>,
    pub(crate) drop_hover: Cell<bool>,
    pub(crate) hot_portal: Cell<bool>,
    pub(crate) portal_button: Cell<Option<Rect>>,
    pub(crate) drop_names: RefCell<Vec<String>>,
}

impl InputState {
    pub fn new() -> InputState {
        InputState {
            ghost: RefCell::new(None),
            out_names: RefCell::new(Vec::new()),
            dragged_tab: Cell::new(-1),
            drag: Cell::new(DragKind::None),
            resize_edges: Cell::new(Edges::NONE),
            down_screen: Cell::new(Point::default()),
            down_window: Cell::new(Point::default()),
            down_open: Cell::new(CoreBox::default()),
            marquee_from: Cell::new(Point::default()),
            marquee_to: Cell::new(Point::default()),
            menu_open: Cell::new(false),
            drop_hover: Cell::new(false),
            hot_portal: Cell::new(false),
            portal_button: Cell::new(None),
            drop_names: RefCell::new(Vec::new()),
        }
    }
}

impl Default for InputState {
    fn default() -> Self {
        InputState::new()
    }
}

thread_local! {
    /// CLSID_DragDropHelper, made once (C# `static helper`). Never released, as in C#: a release from the thread-local
    /// destructor at exit could run after COM is shut down.
    pub(crate) static HELPER: OnceCell<Option<ManuallyDrop<IDropTargetHelper>>> = const { OnceCell::new() };
}

/// C# `w.Monitor == Monitor` in `FinishMove` / `DockTo`. `Screen` has no `==` operator, so that compared two fresh
/// `Screen` objects by reference, which is always false: the C# never found a neighbour and never unstacked a shelf
/// docked onto an edge another shelf already used. Reproduced; true would unstack shelves on the same monitor (by
/// HMONITOR, as `Screen.Equals`).
const UNSTACK_ON_SAME_MONITOR: bool = false;

/// C# `finally { DesktopLayer.ShelfDragNames = null; app.Keeper.Paused = false; app.Refresh(); }` of `DragOut`. While
/// unwinding from a panic only the flags are reset (a second panic in a destructor would abort the process).
struct DragOutCleanup<'a>(&'a ShelvesApp);

impl Drop for DragOutCleanup<'_> {
    fn drop(&mut self) {
        DesktopLayer::set_shelf_drag_names(None);
        self.0.keeper.set_paused(false);
        if !std::thread::panicking() {
            self.0.refresh();
        }
    }
}

/// C# `finally { app.Refresh(); }` of `DropOut` (skipped while unwinding from a panic).
struct RefreshAtEnd<'a>(&'a ShelvesApp);

impl Drop for RefreshAtEnd<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.0.refresh();
        }
    }
}

/// How a file move or copy with the shell's dialogs ended.
enum FileOpResult {
    Done,
    /// The user cancelled (C# `OperationCanceledException`), or Windows aborted it.
    Cancelled,
    /// It failed (C# `IOException` / `UnauthorizedAccessException`).
    Failed(windows::core::Error),
}

impl ShelfWindow {
    /// The marquee in open coordinates.
    pub(crate) fn marquee_rect(&self) -> Rect {
        let (a, b) = (self.input.marquee_from.get(), self.input.marquee_to.get());
        Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
    }
    /// The window's real size now (the layered window's size follows `target`, not the stored bounds).
    pub(crate) fn now(&self) -> Size {
        let t = self.target();
        Size::new(t.w, t.h)
    }
    pub(crate) fn in_title(&self, p: Point) -> bool {
        self.title_rect(self.now()).contains(p)
    }
    /// The resize edges under a window point (none while rolled up, unless peeking).
    pub(crate) fn edges_at(&self, p: Point) -> Edges {
        if !self.is_open() || (self.with_model(|m| m.rolled) && !self.peeking.get()) {
            return Edges::NONE;
        }
        edges_in(p, self.now(), (6.0 * self.s()) as i32)
    }
    /// The resize cursor for edges.
    pub(crate) fn cursor_for(e: Edges) -> Cursor {
        match e.0 {
            1 | 4 => Cursor::SizeWE,
            2 | 8 => Cursor::SizeNS,
            3 | 12 => Cursor::SizeNWSE,
            6 | 9 => Cursor::SizeNESW,
            _ => Cursor::Default,
        }
    }
    pub(crate) fn mouse_enter(&self) {
        self.paint.hot.set(true);
        self.hover_tick(); // start the hover delay now, not at the next timer tick
        if !self.anim.enabled() {
            self.apply();
        }
    }
    pub(crate) fn mouse_leave(&self) {
        self.paint.hot.set(false);
        *self.items.hover_item.borrow_mut() = None;
        self.input.hot_portal.set(false);
        self.tabs.hover_tab.set(-1);
        self.apply();
    }
    pub(crate) fn mouse_down(&self, e: &MouseEventArgs) {
        let loc = e.location();
        self.input.down_screen.set(cursor_position());
        self.input.down_window.set(loc);
        self.input.down_open.set(self.open.get());
        if e.button == MouseButtons::RIGHT {
            return;
        }
        if e.button != MouseButtons::LEFT {
            return;
        }

        if let Some(pb) = self.input.portal_button.get()
            && pb.contains(loc)
            && let Some(portal) = portal_of(self)
        {
            ShellOps::open(self.base.handle(), &portal);
            return;
        }
        let edges = self.edges_at(loc);
        if edges != Edges::NONE {
            self.input.drag.set(DragKind::Resize);
            self.input.resize_edges.set(edges);
            self.base.set_capture(true);
            return;
        }
        if self.in_title(loc) {
            self.input.drag.set(DragKind::TitlePending);
            self.base.set_capture(true);
            return;
        }
        let tab = self.tab_at(loc);
        if tab == -2 {
            self.add_tab();
            return;
        }
        if tab >= 0 {
            // Shown at once; dragging it sideways moves it along the strip.
            self.select_tab(tab);
            self.input.dragged_tab.set(tab);
            self.grab_tab(tab, loc);
            self.input.drag.set(DragKind::TabPending);
            self.base.set_capture(true);
            return;
        }

        let mods = modifier_keys();
        if let Some(it) = self.item_at(loc) {
            let anchor = self.items.anchor.borrow().clone();
            if mods.has(Keys::Control) {
                {
                    let mut sel = self.items.selected.borrow_mut();
                    if sel.remove(&it.name).is_none() {
                        sel.insert(it.name.clone(), ());
                    }
                }
                *self.items.anchor.borrow_mut() = Some(it.name.clone());
            } else if mods.has(Keys::Shift) && anchor.is_some() {
                let anchor = anchor.unwrap_or_default();
                let names = self.item_names();
                let b = names.iter().position(|n| *n == it.name).unwrap_or(0);
                let a = names.iter().position(|n| eq_ignore_case(n, &anchor)).unwrap_or(b);
                let mut sel = self.items.selected.borrow_mut();
                sel.clear();
                for n in &names[a.min(b)..=a.max(b)] {
                    sel.insert(n.clone(), ());
                }
            } else if !self.items.selected.borrow().contains_key(&it.name) {
                {
                    let mut sel = self.items.selected.borrow_mut();
                    sel.clear();
                    sel.insert(it.name.clone(), ());
                }
                *self.items.anchor.borrow_mut() = Some(it.name.clone());
            }
            self.input.drag.set(DragKind::ItemPending);
            self.apply();
            return;
        }

        // Empty space in the content: a selection box.
        if !mods.has(Keys::Control) && !mods.has(Keys::Shift) {
            self.items.selected.borrow_mut().clear();
        }
        let mut p = self.to_open(loc);
        p.y += self.items.scroll.get();
        self.input.marquee_from.set(p);
        self.input.marquee_to.set(p);
        self.input.drag.set(DragKind::Marquee);
        self.base.set_capture(true);
        self.apply();
    }
    pub(crate) fn mouse_move(&self, e: &MouseEventArgs) {
        let loc = e.location();
        let now = cursor_position();
        let ds = SystemInformation::drag_size();
        let down = self.input.down_screen.get();
        let moved = (now.x - down.x).abs() > ds.width || (now.y - down.y).abs() > ds.height;
        match self.input.drag.get() {
            DragKind::TabPending if moved => {
                self.input.drag.set(DragKind::TabMove);
                self.drag_tab_to(loc);
                return;
            }
            DragKind::TabMove => {
                self.drag_tab_to(loc);
                return;
            }
            DragKind::TitlePending if moved => {
                self.input.drag.set(DragKind::Move);
                self.move_to(now);
                return;
            }
            DragKind::Move => {
                self.move_to(now);
                return;
            }
            DragKind::Resize => {
                self.resize_to(now);
                return;
            }
            DragKind::ItemPending if moved => {
                // Desktop icons are dragged by Shelves itself while they stay over the desktop or a shelf, so
                // nothing is moved on disk; folder (portal) files are real files and get the shell's own drag.
                if portal_of(self).is_some() {
                    self.input.drag.set(DragKind::None);
                    self.base.set_capture(false);
                    self.drag_out();
                    return;
                }
                let names = self.selected_names();
                *self.input.out_names.borrow_mut() = names.clone();
                if names.is_empty() {
                    self.input.drag.set(DragKind::None);
                    self.base.set_capture(false);
                    return;
                }
                self.input.drag.set(DragKind::ItemOut);
                let app = self.app();
                app.keeper.set_paused(true);
                app.set_moving_icons(true);
                let ghost = DragGhost::from_names(&names, self.icon_px(), self.s());
                *self.input.ghost.borrow_mut() = Some(ghost.clone());
                ghost.move_to(now);
                return;
            }
            DragKind::ItemOut => {
                let app = self.app();
                let out = self.input.out_names.borrow().clone();
                app.show_drop_target_at(now, &out);
                let onto = if app.shelf_at(now).is_none() && app.is_desktop_at(now) { app.drop_target_at(now, &out) } else { None };
                let (format, name) = app.drop_tip(self.base.handle(), &out, onto.as_deref(), modifier_keys());
                let ghost = self.input.ghost.borrow().clone();
                if let Some(g) = &ghost {
                    g.set_tip(format.as_deref(), name.as_deref());
                    g.move_to(now);
                }
                // Over another app (an Explorer window, a chat): hand the drag to the shell, button still held.
                if !app.is_desktop_at(now) && app.shelf_at(now).is_none() {
                    self.end_ghost();
                    self.input.drag.set(DragKind::None);
                    self.base.set_capture(false);
                    self.drag_out();
                }
                return;
            }
            DragKind::Marquee => {
                let mut p = self.to_open(loc);
                p.y += self.items.scroll.get();
                self.input.marquee_to.set(p);
                let mr = self.marquee_rect();
                let mods = modifier_keys();
                let keep = mods.has(Keys::Control) || mods.has(Keys::Shift);
                {
                    let items = self.items.items.borrow();
                    let mut sel = self.items.selected.borrow_mut();
                    for it in items.iter() {
                        if it.cell.intersects_with(mr) {
                            sel.insert(it.name.clone(), ());
                        } else if !keep {
                            sel.remove(&it.name);
                        }
                    }
                }
                self.apply();
                return;
            }
            _ => {}
        }

        // Hover feedback.
        let edges = self.edges_at(loc);
        self.base.set_cursor(if edges != Edges::NONE { ShelfWindow::cursor_for(edges) } else { Cursor::Default });
        let h = self.item_at(loc).map(|i| i.name);
        let hp = self.input.portal_button.get().is_some_and(|pb| pb.contains(loc));
        let ht = self.tab_at(loc);
        let changed = *self.items.hover_item.borrow() != h || hp != self.input.hot_portal.get() || ht != self.tabs.hover_tab.get();
        if changed {
            *self.items.hover_item.borrow_mut() = h;
            self.input.hot_portal.set(hp);
            self.tabs.hover_tab.set(ht);
            self.apply();
        }
    }
    pub(crate) fn mouse_up(&self, e: &MouseEventArgs) {
        let loc = e.location();
        self.base.set_capture(false);
        let was = self.input.drag.replace(DragKind::None);
        match was {
            DragKind::Move => self.finish_move(),
            DragKind::Resize => {
                let edge = self.with_model(|m| m.edge);
                if edge != Edge::None {
                    self.open.set(ShelfGeometry::dock_to(self.open.get(), self.work(), edge));
                }
                self.to_model();
                self.layout_items();
                self.apply();
            }
            DragKind::ItemPending => {
                // A plain click on a selected item (no drag) leaves just that item selected.
                let mods = modifier_keys();
                if !mods.has(Keys::Control)
                    && !mods.has(Keys::Shift)
                    && let Some(it) = self.item_at(loc)
                {
                    {
                        let mut sel = self.items.selected.borrow_mut();
                        sel.clear();
                        sel.insert(it.name.clone(), ());
                    }
                    *self.items.anchor.borrow_mut() = Some(it.name);
                }
                self.apply();
            }
            DragKind::Marquee => self.apply(),
            DragKind::TabMove => self.drop_tab(),
            DragKind::TabPending => self.input.dragged_tab.set(-1),
            DragKind::ItemOut => {
                self.end_ghost();
                self.drop_out(cursor_position());
                return;
            }
            _ => {}
        }
        if e.button == MouseButtons::RIGHT {
            let rt = self.tab_at(loc);
            if rt >= 0 {
                self.show_tab_menu(rt, cursor_position());
                return;
            }
        }
        if e.button == MouseButtons::RIGHT {
            let it = if self.in_title(loc) { None } else { self.item_at(loc) };
            match it {
                None => {
                    self.items.selected.borrow_mut().clear();
                    self.apply();
                    self.show_shelf_menu(cursor_position());
                }
                Some(it) => {
                    if !self.items.selected.borrow().contains_key(&it.name) {
                        {
                            let mut sel = self.items.selected.borrow_mut();
                            sel.clear();
                            sel.insert(it.name.clone(), ());
                        }
                        *self.items.anchor.borrow_mut() = Some(it.name.clone());
                        self.apply();
                    }
                    self.shell_menu(cursor_position());
                }
            }
        }
    }
    pub(crate) fn mouse_double_click(&self, e: &MouseEventArgs) {
        if e.button != MouseButtons::LEFT {
            return;
        }
        let loc = e.location();
        if self.in_title(loc) {
            let rolled = self.with_model(|m| m.rolled);
            self.set_rolled(!rolled);
            return;
        }
        let t = self.tab_at(loc);
        if t >= 0 {
            self.begin_tab_rename(t);
            return;
        }
        if let Some(it) = self.item_at(loc) {
            self.open_item(&it);
        }
    }

    // ---- Moving and resizing -----------------------------------------------------------------------------------

    /// The other shown shelves' windows (C# `app.Windows.Where(w => w != this && w.Visible)`).
    fn other_windows(&self, app: &ShelvesApp) -> Vec<Rc<ShelfWindow>> {
        let all = app.windows.borrow().clone();
        all.into_iter().filter(|w| !std::ptr::eq(w.as_ref(), self)).collect()
    }
    /// Follows a title drag (snapping to edges and other shelves).
    pub(crate) fn move_to(&self, screen: Point) {
        let down = self.input.down_screen.get();
        let (dx, dy) = (screen.x - down.x, screen.y - down.y);
        let moved = self.input.down_open.get().offset(dx, dy);
        // Pulled off its edge: a floating shelf again, which rolls to its title bar.
        if self.with_model(|m| m.edge) != Edge::None {
            self.with_model(|m| m.edge = Edge::None);
        }
        let work = Screen::from_point(screen).working_area.to_box();
        let app = self.app();
        let others: Vec<CoreBox> = self.other_windows(&app).iter().filter(|w| w.visible()).map(|w| w.visible_box()).collect();
        let visible = ShelfGeometry::rolled(moved, Edge::None, self.title_h(), self.tab_w());
        let open = self.is_open();
        let snapped = ShelfGeometry::snap(if open { moved } else { visible }, work, &others, (10.0 * self.s()) as i32);
        let from = if open { moved } else { visible };
        self.open.set(moved.offset(snapped.x - from.x, snapped.y - from.y));
        self.apply();
    }
    /// The end of a move: dock to a near edge, unstack, save.
    pub(crate) fn finish_move(&self) {
        let work = self.work();
        let visible = self.visible_box();
        let edge = ShelfGeometry::near_edge(visible, work, (12.0 * self.s()) as i32);
        self.dock_at(edge, work);
    }
    /// Follows an edge drag (minimum size).
    pub(crate) fn resize_to(&self, screen: Point) {
        let down = self.input.down_screen.get();
        let (dx, dy) = (screen.x - down.x, screen.y - down.y);
        let min_w = (140.0 * self.s()) as i32;
        let min_h = self.title_h() + self.cell_h() / 2 + self.pad() * 2;
        self.open.set(resized(self.input.down_open.get(), self.input.resize_edges.get(), dx, dy, min_w, min_h));
        self.layout_items();
        self.apply();
    }
    /// C# `OpenBox`.
    pub fn open_box(&self) -> CoreBox {
        self.open.get()
    }
    /// C# `VisibleBox` (the window's box now).
    pub fn visible_box(&self) -> CoreBox {
        self.target()
    }
    /// C# `Monitor`: the screen the open box is on.
    pub fn monitor(&self) -> Screen {
        Screen::from_rectangle(Rect::from_box(self.open.get()))
    }
    /// Docks to a screen edge (or undocks).
    pub fn dock_to(&self, edge: Edge) {
        let work = self.work();
        self.dock_at(edge, work);
    }
    /// C# `FinishMove` / `DockTo` after the edge is known: flush to it, out of the way of other shelves on that edge of
    /// the same monitor, saved and redrawn.
    fn dock_at(&self, edge: Edge, work: CoreBox) {
        self.with_model(|m| m.edge = edge);
        if edge != Edge::None {
            self.open.set(ShelfGeometry::dock_to(self.open.get(), work, edge));
            let app = self.app();
            let monitor = self.monitor().handle;
            let same: Vec<CoreBox> = self
                .other_windows(&app)
                .iter()
                .filter(|w| UNSTACK_ON_SAME_MONITOR && w.read_model(|m| m.edge) == edge && w.monitor().handle == monitor)
                .map(|w| w.open_box())
                .collect();
            self.open.set(ShelfGeometry::unstack(self.open.get(), edge, work, &same, 0));
        }
        self.to_model();
        self.layout_items();
        self.apply();
    }

    // ---- Dragging icons out ------------------------------------------------------------------------------------

    /// The shell's drag of the selected items (portal files, or desktop icons leaving for another app).
    pub(crate) fn drag_out(&self) {
        let names = self.selected_names();
        if names.is_empty() {
            return;
        }
        let Some(group) = self.group(&names) else { return };
        let app = self.app();
        app.keeper.set_paused(true);
        // Desktop icons dropped back on the desktop Shelves draws: the drop only takes them out of the shelf.
        if portal_of(self).is_none() {
            DesktopLayer::set_shelf_drag_names(Some(names.clone()));
        }
        let _cleanup = DragOutCleanup(&app);
        ShellOps::drag(self.base.handle(), &group);
        if portal_of(self).is_some() {
            return;
        }
        // Dropped on the desktop: the icons leave the shelf and appear where they were dropped. Onto the Recycle
        // Bin, a folder or a program the desktop hands them to the shell instead, and they stay in the shelf.
        let pt = cursor_position();
        if !app.is_desktop_at(pt) {
            return;
        }
        if app.drop_target_at(pt, &names).is_some() {
            self.items.selected.borrow_mut().clear();
            return;
        }
        self.unshelve_at(&app, &names, pt);
        self.items.selected.borrow_mut().clear();
        app.save_soon();
    }
    /// Takes icons out of their shelf and shows them on the desktop around a screen point, six to a column.
    fn unshelve_at(&self, app: &ShelvesApp, names: &[String], at: Point) {
        let origin = app.view.origin();
        let sp = app.view.spacing();
        for (i, n) in names.iter().enumerate() {
            app.layout.borrow_mut().unshelve(n);
            app.keeper.unhide(n, Some(landing_spot(i as i32, at, origin, sp)));
        }
    }
    pub(crate) fn end_ghost(&self) {
        let ghost = self.input.ghost.borrow_mut().take();
        if let Some(g) = ghost {
            g.close();
        }
        let app = self.app();
        app.keeper.set_paused(false);
        app.set_moving_icons(false);
        app.show_drop_target_at(Point::default(), &[]);
    }
    /// The end of Shelves' own drag: onto the desktop (the icons come out there) or into a shelf.
    pub(crate) fn drop_out(&self, screen: Point) {
        let names = self.input.out_names.take();
        let app = self.app();
        let _refresh = RefreshAtEnd(&app);
        if let Some(target) = app.shelf_at(screen) {
            let is_me = std::ptr::eq(target.as_ref(), self);
            if is_me && !target.is_open_at(screen) {
                return;
            }
            target.take_shelved(&names, screen);
            if !is_me {
                self.items.selected.borrow_mut().clear();
            }
            return;
        }
        if !app.is_desktop_at(screen) {
            return;
        }
        // Onto a folder, the Recycle Bin or a program on the desktop: Windows moves, deletes or opens them, as
        // it would for icons dragged from the desktop. They stay in the shelf's list, hidden while gone, so one
        // restored from the Recycle Bin comes back to its shelf.
        if let Some(onto) = app.drop_target_at(screen, &names) {
            app.drop_on_item(self.base.handle(), &names, &onto, screen, modifier_keys());
            self.items.selected.borrow_mut().clear();
            return;
        }
        self.unshelve_at(&app, &names, screen);
        self.items.selected.borrow_mut().clear();
        app.save_soon();
        let align = app.settings.borrow().align_to_grid;
        if align {
            app.keeper.snap_visible();
        }
    }
    /// True when a screen point is over this shelf's open content (not just its title or tab).
    pub fn is_open_at(&self, screen: Point) -> bool {
        (self.is_open() || self.peeking.get()) && Rect::from_box(self.visible_box()).contains(screen)
    }
    /// Desktop icons dropped here by Shelves' own drag: into the shown tab (or the tab under the mouse), at the drop
    /// point.
    pub fn take_shelved(&self, names: &[String], screen: Point) {
        if portal_of(self).is_some() {
            return; // a folder shelf holds files, not desktop icons
        }
        let vb = self.visible_box();
        let client = Point::new(screen.x - vb.x, screen.y - vb.y);
        let on_tab = self.tab_at(client);
        if on_tab >= 0 && on_tab != self.with_model(|m| m.active) {
            self.select_tab(on_tab);
        }
        let mut index = if on_tab >= 0 { -1 } else { self.drop_index(client) };
        let app = self.app();
        for n in names {
            // Moving within the same shelf: take it out first so the index lands where it was dropped.
            let mut at = index;
            let was = items_of(self).iter().position(|x| eq_ignore_case(x, n)).map_or(-1, |i| i as i32);
            if was >= 0 && at > was {
                at -= 1;
            }
            self.shelve_here(&app, n, at);
            if index >= 0 {
                index = at + 1;
            }
        }
        app.keeper.sync();
        app.save_soon();
        app.refresh();
    }
    /// C# `app.Layout.Shelve(name, Model, index)` (-1 = at the end). A shelf no longer in the layout gets it in its
    /// stand-in model, as the C# added it to the detached model.
    fn shelve_here(&self, app: &ShelvesApp, name: &str, index: i32) {
        let at = usize::try_from(index).ok();
        let shelved = {
            let mut layout = app.layout.borrow_mut();
            match layout.index_of_id(&self.model_id).filter(|_| !self.is_detached()) {
                Some(target) => {
                    layout.shelve(name, target, at, None);
                    true
                }
                None => {
                    layout.unshelve(name);
                    false
                }
            }
        };
        if !shelved {
            self.with_model(|m| {
                let t = m.current();
                match at {
                    Some(i) if i <= t.items.len() => t.items.insert(i, name.to_string()),
                    _ => t.items.push(name.to_string()),
                }
            });
        }
    }

    // ---- Dropping onto the shelf -------------------------------------------------------------------------------

    /// The shared CLSID_DragDropHelper.
    pub(crate) fn helper() -> Option<IDropTargetHelper> {
        if let Some(made) = HELPER.with(|h| h.get().cloned()) {
            return made.map(ManuallyDrop::into_inner);
        }
        // Made outside the cell's initialiser, so nothing can run inside it.
        let made: Option<IDropTargetHelper> = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok() };
        HELPER.with(|h| h.get_or_init(|| made.map(ManuallyDrop::new)).clone()).map(ManuallyDrop::into_inner)
    }
    /// Desktop icons are only shelved (a link effect, so Explorer never treats it as a move and deletes anything).
    /// Other files are moved or copied onto the desktop, or into a portal's folder, like Explorer would.
    pub(crate) fn effect_for(&self, e: &DragEventArgs) -> u32 {
        let names = self.input.drop_names.borrow().clone();
        if names.is_empty() {
            return DROPEFFECT_NONE;
        }
        let portal = portal_of(self);
        let app = self.app();
        if portal.is_none() && names.iter().all(|n| app.is_desktop_item(n)) {
            let items = items_of(self);
            let all_here = names.iter().all(|n| items.iter().any(|x| eq_ignore_case(x, n)));
            return if all_here { DROPEFFECT_NONE } else { DROPEFFECT_LINK };
        }
        let dest_dir = portal.clone().unwrap_or_else(|| app.desktop_dir.clone());
        if names.iter().any(|n| n.starts_with("::") || !path_exists(n)) {
            return DROPEFFECT_NONE;
        }
        if names.iter().all(|n| get_directory_name(n).is_some_and(|d| eq_ignore_case(&d, &dest_dir))) {
            return if portal.is_some() { DROPEFFECT_NONE } else { DROPEFFECT_LINK };
        }
        let ctrl = e.key_state & MK_CONTROL != 0;
        let shift = e.key_state & MK_SHIFT != 0;
        let same_volume = eq_ignore_case(get_path_root(&names[0]), get_path_root(&dest_dir));
        file_effect(ctrl, shift, same_volume, e.allowed_effect)
    }
    /// The position in the shelf's order for a drop at a client point (only kept when not sorted).
    pub(crate) fn drop_index(&self, client: Point) -> i32 {
        if self.with_model(|m| m.sort) != SortBy::None {
            return -1;
        }
        let mut p = self.to_open(client);
        p.y += self.items.scroll.get();
        let (cells, names): (Vec<Rect>, Vec<String>) = self.items.items.borrow().iter().map(|i| (i.cell, i.name.clone())).unzip();
        match drop_slot(&cells, p, L::ar()) {
            Some(i) => items_of(self).iter().position(|n| eq_ignore_case(n, &names[i])).map_or(-1, |x| x as i32),
            None => -1,
        }
    }
    /// Takes dropped items: shelves desktop items, or moves/copies files onto the desktop or into the portal.
    pub(crate) fn receive(&self, names: &[String], effect: u32, index: i32) {
        let app = self.app();
        let mut index = index;
        if effect == DROPEFFECT_LINK && portal_of(self).is_none() {
            for n in names {
                self.shelve_here(&app, n, index);
                if index >= 0 {
                    index += 1;
                }
            }
            app.keeper.sync();
            app.save_soon();
            app.refresh();
            return;
        }
        let dest_dir = portal_of(self).unwrap_or_else(|| app.desktop_dir.clone());
        for n in names {
            let name = get_file_name(n.trim_end_matches('\\')).to_string();
            let dest = path_combine(&dest_dir, &name);
            if portal_of(self).is_none() {
                let at = if index >= 0 {
                    index += 1;
                    index - 1
                } else {
                    -1
                };
                self.shelve_here(&app, &dest, at);
            }
            match shell_file_op(self.base.handle(), n, &dest_dir, &name, effect == DROPEFFECT_MOVE) {
                FileOpResult::Done => {}
                FileOpResult::Cancelled => {
                    if portal_of(self).is_none() {
                        app.layout.borrow_mut().unshelve(&dest);
                    }
                }
                FileOpResult::Failed(err) => {
                    Log::error(&err);
                    if portal_of(self).is_none() {
                        app.layout.borrow_mut().unshelve(&dest);
                    }
                }
            }
        }
        app.save_soon();
        app.keeper.check();
        app.refresh();
    }
}

/// C# `OnDragEnter/Over/Leave/DragDrop` (registered with `forms::dragdrop::register` in `on_handle_created`).
impl DropTarget for ShelfWindow {
    fn on_drag_enter(&self, e: &DragEventArgs) {
        let names = e.data.as_ref().map(DropNames::from).unwrap_or_default();
        self.input.drop_hover.set(!names.is_empty());
        *self.input.drop_names.borrow_mut() = names;
        if self.with_model(|m| m.rolled) {
            self.peek(true);
        }
        let effect = self.effect_for(e);
        e.effect.set(effect);
        let p = POINT { x: e.x, y: e.y };
        if let (Some(h), Some(d)) = (ShelfWindow::helper(), e.data.as_ref()) {
            let _ = unsafe { h.DragEnter(self.base.handle(), d, &p, DROPEFFECT(effect)) };
        }
        self.apply();
    }
    fn on_drag_over(&self, e: &DragEventArgs) {
        self.drag_over_tabs(self.base.point_to_client(Point::new(e.x, e.y)));
        let effect = self.effect_for(e);
        e.effect.set(effect);
        let p = POINT { x: e.x, y: e.y };
        if let Some(h) = ShelfWindow::helper() {
            let _ = unsafe { h.DragOver(&p, DROPEFFECT(effect)) };
        }
    }
    fn on_drag_leave(&self) {
        if let Some(h) = ShelfWindow::helper() {
            let _ = unsafe { h.DragLeave() };
        }
        self.input.drop_hover.set(false);
        self.tabs.drag_tab.set(-1);
        self.apply();
    }
    fn on_drag_drop(&self, e: &DragEventArgs) {
        let effect = self.effect_for(e);
        let p = POINT { x: e.x, y: e.y };
        if let (Some(h), Some(d)) = (ShelfWindow::helper(), e.data.as_ref()) {
            let _ = unsafe { h.Drop(d, &p, DROPEFFECT(effect)) };
        }
        self.input.drop_hover.set(false);
        self.tabs.drag_tab.set(-1);
        let names = self.input.drop_names.borrow().clone();
        let client = self.base.point_to_client(Point::new(e.x, e.y));
        // Dropped on a tab: into that tab, at its end.
        let on_tab = self.tab_at(client);
        if on_tab >= 0 && on_tab != self.with_model(|m| m.active) {
            self.select_tab(on_tab);
        }
        let index = if on_tab >= 0 { -1 } else { self.drop_index(client) };
        // Shelving needs no file work; moving and copying files run after the drop returns, so the source
        // (often Explorer) is not held up, and report no effect so the source never deletes anything itself.
        e.effect.set(if effect == DROPEFFECT_LINK { DROPEFFECT_LINK } else { DROPEFFECT_NONE });
        if effect == DROPEFFECT_NONE {
            self.apply();
            return;
        }
        let me = self.me.clone();
        crate::forms::invoke(move || {
            if let Some(me) = me.upgrade() {
                me.receive(&names, effect, index);
            }
        });
    }
}

/// The resize edges under a window point of a `size` window, `g` pixels deep.
pub(crate) fn edges_in(p: Point, size: Size, g: i32) -> Edges {
    let mut e = Edges::NONE;
    if p.x < g {
        e = e | Edges::LEFT;
    }
    if p.x >= size.width - g {
        e = e | Edges::RIGHT;
    }
    if p.y < g {
        e = e | Edges::TOP;
    }
    if p.y >= size.height - g {
        e = e | Edges::BOTTOM;
    }
    e
}

/// The open box after an edge drag by (dx, dy) from `from`, never smaller than `min_w` x `min_h`.
pub(crate) fn resized(from: CoreBox, edges: Edges, dx: i32, dy: i32, min_w: i32, min_h: i32) -> CoreBox {
    let (mut l, mut t, mut r, mut b) = (from.x, from.y, from.right(), from.bottom());
    if edges.has(Edges::LEFT) {
        l = (l + dx).min(r - min_w);
    }
    if edges.has(Edges::RIGHT) {
        r = (r + dx).max(l + min_w);
    }
    if edges.has(Edges::TOP) {
        t = (t + dy).min(b - min_h);
    }
    if edges.has(Edges::BOTTOM) {
        b = (b + dy).max(t + min_h);
    }
    CoreBox::from_ltrb(l, t, r, b)
}

/// Where the `i`th icon dropped at a screen point lands, in list-view coordinates: six to a column, the first centred
/// under the mouse.
pub(crate) fn landing_spot(i: i32, at: Point, origin: Point, sp: Size) -> Pt {
    let (col, row) = (i / 6, i % 6);
    Pt::new(at.x - origin.x - sp.width / 2 + col * sp.width, at.y - origin.y - sp.height / 3 + row * sp.height)
}

/// The index (in shown order) of the cell a drop at `p` (open coordinates, scroll included) goes before: the first
/// cell whose row holds `p` (the first row also takes anything above it) and whose middle is right of `p` (left of it
/// in Arabic). None = at the end.
pub(crate) fn drop_slot(cells: &[Rect], p: Point, ar: bool) -> Option<usize> {
    cells.iter().enumerate().position(|(i, c)| {
        p.y < c.bottom() && (p.y >= c.top() || i == 0) && if ar { p.x > c.x + c.width / 2 } else { p.x < c.x + c.width / 2 }
    })
}

/// C# `EffectFor`'s choice for real files: Ctrl copies, Shift or the same volume moves, else copy; what the source
/// does not allow falls back to copy, then to nothing.
pub(crate) fn file_effect(ctrl: bool, shift: bool, same_volume: bool, allowed: u32) -> u32 {
    let want = if ctrl {
        DROPEFFECT_COPY
    } else if shift || same_volume {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };
    if allowed & want != 0 {
        want
    } else if allowed & DROPEFFECT_COPY != 0 {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

/// Moves or copies `src` into `dest_dir` as `name` with the shell's own progress, conflict and error dialogs (C#
/// `Microsoft.VisualBasic.FileIO.FileSystem.MoveFile/CopyFile/MoveDirectory/CopyDirectory` with
/// `UIOption.AllDialogs`, which ran `SHFileOperation`). An aborted operation counts as cancelled.
fn shell_file_op(owner: HWND, src: &str, dest_dir: &str, name: &str, mv: bool) -> FileOpResult {
    // HRESULT_FROM_WIN32(ERROR_CANCELLED) and COPYENGINE_E_USER_CANCELLED.
    const E_CANCELLED: i32 = 0x8007_04C7_u32 as i32;
    const COPYENGINE_CANCELLED: i32 = 0x8027_0000_u32 as i32;
    let run = || -> windows::core::Result<bool> {
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            op.SetOwnerWindow(owner)?;
            // VisualBasic's flags for its dialogs: nothing hidden, no connected files (a page's _files folder).
            op.SetOperationFlags(FOF_NO_CONNECTED_ELEMENTS | FOF_NOCONFIRMMKDIR)?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(src), None)?;
            let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(dest_dir), None)?;
            let new_name = HSTRING::from(name);
            let new_name = if name.is_empty() { PCWSTR::null() } else { PCWSTR(new_name.as_ptr()) };
            if mv {
                op.MoveItem(&item, &folder, new_name, None::<&IFileOperationProgressSink>)?;
            } else {
                op.CopyItem(&item, &folder, new_name, None::<&IFileOperationProgressSink>)?;
            }
            let done = op.PerformOperations();
            let aborted = op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false);
            done?;
            Ok(!aborted)
        }
    };
    match run() {
        Ok(true) => FileOpResult::Done,
        Ok(false) => FileOpResult::Cancelled,
        Err(e) if e.code().0 == E_CANCELLED || e.code().0 == COPYENGINE_CANCELLED => FileOpResult::Cancelled,
        Err(e) => FileOpResult::Failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_follow_the_border() {
        let s = Size::new(200, 100);
        assert_eq!(edges_in(Point::new(3, 50), s, 6), Edges::LEFT);
        assert_eq!(edges_in(Point::new(194, 50), s, 6), Edges::RIGHT);
        assert_eq!(edges_in(Point::new(193, 50), s, 6), Edges::NONE);
        assert_eq!(edges_in(Point::new(2, 2), s, 6), Edges::LEFT | Edges::TOP);
        assert_eq!(edges_in(Point::new(199, 99), s, 6), Edges::RIGHT | Edges::BOTTOM);
        assert_eq!(ShelfWindow::cursor_for(Edges::LEFT | Edges::TOP), Cursor::SizeNWSE);
        assert_eq!(ShelfWindow::cursor_for(Edges::RIGHT | Edges::TOP), Cursor::SizeNESW);
        assert_eq!(ShelfWindow::cursor_for(Edges::LEFT | Edges::BOTTOM), Cursor::SizeNESW);
        assert_eq!(ShelfWindow::cursor_for(Edges::BOTTOM), Cursor::SizeNS);
        assert_eq!(ShelfWindow::cursor_for(Edges::NONE), Cursor::Default);
    }

    #[test]
    fn resize_keeps_the_minimum() {
        let b = CoreBox::new(100, 100, 300, 200);
        assert_eq!(resized(b, Edges::RIGHT, 50, 0, 140, 80), CoreBox::new(100, 100, 350, 200));
        assert_eq!(resized(b, Edges::RIGHT, -250, 0, 140, 80), CoreBox::new(100, 100, 140, 200));
        assert_eq!(resized(b, Edges::LEFT | Edges::TOP, 500, 500, 140, 80), CoreBox::new(260, 220, 140, 80));
        assert_eq!(resized(b, Edges::BOTTOM, 0, 30, 140, 80), CoreBox::new(100, 100, 300, 230));
    }

    #[test]
    fn dropped_icons_land_six_to_a_column() {
        let sp = Size::new(76, 90);
        let o = Point::new(0, 0);
        assert_eq!(landing_spot(0, Point::new(500, 400), o, sp), Pt::new(462, 370));
        assert_eq!(landing_spot(5, Point::new(500, 400), o, sp), Pt::new(462, 820));
        assert_eq!(landing_spot(6, Point::new(500, 400), o, sp), Pt::new(538, 370));
        assert_eq!(landing_spot(0, Point::new(500, 400), Point::new(-1920, 0), sp), Pt::new(2382, 370));
    }

    #[test]
    fn drop_slot_finds_the_cell_after_the_point() {
        let cells = [Rect::new(0, 0, 90, 100), Rect::new(100, 0, 90, 100), Rect::new(0, 100, 90, 100)];
        assert_eq!(drop_slot(&cells, Point::new(10, 50), false), Some(0));
        assert_eq!(drop_slot(&cells, Point::new(60, 50), false), Some(1));
        assert_eq!(drop_slot(&cells, Point::new(170, 50), false), None);
        // Above the first row counts as the first row.
        assert_eq!(drop_slot(&cells, Point::new(10, -20), false), Some(0));
        assert_eq!(drop_slot(&cells, Point::new(10, 150), false), Some(2));
        assert_eq!(drop_slot(&cells, Point::new(60, 150), false), None);
        assert_eq!(drop_slot(&cells, Point::new(60, 50), true), Some(0));
    }

    #[test]
    fn file_effects_follow_explorer() {
        let all = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        assert_eq!(file_effect(false, false, true, all), DROPEFFECT_MOVE);
        assert_eq!(file_effect(false, false, false, all), DROPEFFECT_COPY);
        assert_eq!(file_effect(true, false, true, all), DROPEFFECT_COPY);
        assert_eq!(file_effect(false, true, false, all), DROPEFFECT_MOVE);
        assert_eq!(file_effect(false, false, true, DROPEFFECT_COPY), DROPEFFECT_COPY);
        assert_eq!(file_effect(false, false, true, DROPEFFECT_LINK), DROPEFFECT_NONE);
    }
}
