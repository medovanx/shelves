//! Shelves drawing the desktop itself (`Settings.draw_desktop`): one `DesktopLayer` per
//! monitor shows the icons, and Explorer's desktop list is hidden but kept as the store of items and positions. Moves
//! go straight into that list, so they stick when Shelves exits, and Explorer never handles a drop on the desktop,
//! which is what used to shuffle icons.

use crate::common::{CiSet, Pt, ci_set, eq_ignore_case};
use crate::desktop::{DesktopItem, DesktopView, IconKeeper, ItemGroup, ShellOps};
use crate::forms::{Keys, Screen, Timer};
use crate::gfx::{Bitmap, Point, Rect, Size};
use crate::interop::native::Native;
use crate::localization::L;
use crate::shelves_app::ShelvesApp;
use crate::ui::desk::desktop_layer::{DesktopLayer, LayerIcon};
use crate::ui::shelf::IconCache;
use shelves_core::compat::CiMap;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Ole::DROPEFFECT;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;

/// The state of the desktop Shelves draws (the app struct embeds it as `layers`).
pub struct LayersState {
    /// C# `Layers`.
    pub(crate) layers: RefCell<Vec<Rc<DesktopLayer>>>,
    pub(crate) layer_positions: RefCell<Vec<Pt>>,
    /// Cache for `is_drop_target` (case-insensitive names).
    pub(crate) drop_targets: RefCell<CiMap<bool>>,
    /// Cache for `link_overlay` by pixel size.
    pub(crate) link_overlays: RefCell<HashMap<i32, Option<Rc<Bitmap>>>>,
    /// Icons cut to the clipboard, drawn faded until they are pasted.
    pub(crate) cut_names: RefCell<CiSet>,
    pub(crate) last_desktop_point: Cell<Option<Point>>,
    /// From an item's list-view position to its icon box top-left (default -11, 3).
    pub(crate) box_offset: Cell<Point>,
    /// The icon box (icon + label area), default 75 x 90.
    pub(crate) box_size: Cell<Size>,
    pub(crate) icon_area_height: Cell<i32>,
    pub(crate) desktop_icon_px: Cell<i32>,
    pub(crate) cut_at: Cell<u64>,
    /// The desktop's items when a drag began (read once, not on every mouse move).
    pub(crate) drag_items: RefCell<Option<Rc<Vec<DesktopItem>>>>,
    /// The cells to highlight, in screen coordinates.
    pub(crate) drop_cells: RefCell<Vec<Rect>>,
    pub(crate) tip_key: RefCell<Option<String>>,
    pub(crate) tip_text: RefCell<(Option<String>, Option<String>)>,
    /// Where each visible (not shelved) desktop icon is now, by name. Positions being kept after a desktop-menu command
    /// (see `keep_positions`), or None. Compared by identity (`Rc::ptr_eq`), as the C# compared references.
    pub(crate) kept: RefCell<Option<Rc<CiMap<Pt>>>>,
    pub(crate) bin_empty: Cell<Option<bool>>,
    pub(crate) moving_icons: Cell<bool>,
}

impl LayersState {
    pub fn new() -> LayersState {
        LayersState {
            layers: RefCell::new(Vec::new()),
            layer_positions: RefCell::new(Vec::new()),
            drop_targets: RefCell::new(CiMap::new()),
            link_overlays: RefCell::new(HashMap::new()),
            cut_names: RefCell::new(CiSet::new()),
            last_desktop_point: Cell::new(None),
            // Explorer's icon box, measured from its own list: where the box starts from an item's position, its
            // size, and the height of the part that holds the icon (the label goes below it).
            box_offset: Cell::new(Point::new(-11, 3)),
            box_size: Cell::new(Size::new(75, 90)),
            icon_area_height: Cell::new(57),
            desktop_icon_px: Cell::new(48),
            cut_at: Cell::new(0),
            drag_items: RefCell::new(None),
            drop_cells: RefCell::new(Vec::new()),
            tip_key: RefCell::new(None),
            tip_text: RefCell::new((None, None)),
            kept: RefCell::new(None),
            bin_empty: Cell::new(None),
            moving_icons: Cell::new(false),
        }
    }
}

impl Default for LayersState {
    fn default() -> Self {
        LayersState::new()
    }
}

/// Resets a re-entrancy flag when dropped (a panic in the guarded body included).
struct Busy<'a>(&'a Cell<bool>);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// Enters a guarded section, or None when it is already running (a COM call inside it pumped a nested tick).
fn enter(flag: &Cell<bool>) -> Option<Busy<'_>> {
    if flag.replace(true) { None } else { Some(Busy(flag)) }
}

/// The OLE key state of a drag with these modifier keys and the left button down (MK_LBUTTON 1, MK_CONTROL 8,
/// MK_SHIFT 4, MK_ALT 32).
pub(crate) fn drop_keys(mods: Keys) -> u32 {
    1 | if (mods & Keys::Control) != Keys::None { 8 } else { 0 }
        | if (mods & Keys::Shift) != Keys::None { 4 } else { 0 }
        | if (mods & Keys::Alt) != Keys::None { 32 } else { 0 }
}

/// The text key (`DropMove`, `DropCopy`, `DropOpen`, `DropLink`) for what a drop target said it would do. A copy onto
/// something that is not a folder is an "open with" (a program).
pub(crate) fn drop_format(effect: u32, folder: bool) -> Option<&'static str> {
    if effect & 2 != 0 {
        Some("DropMove")
    } else if effect & 1 != 0 {
        Some(if folder { "DropCopy" } else { "DropOpen" })
    } else if effect & 4 != 0 {
        Some("DropLink")
    } else {
        None
    }
}

/// Where `PlaceAt` puts the k-th icon: without the grid, the rest go below the first, a column at a time (six to a
/// column), a cell apart.
pub(crate) fn place_at_targets(first: Pt, count: usize, spacing: Size) -> Vec<Pt> {
    (0..count as i32).map(|k| Pt::new(first.x + k / 6 * spacing.width, first.y + k % 6 * spacing.height)).collect()
}

/// The range a moved icon's list-view position may take so its box stays inside the work area: (min x, max x, min y,
/// max y), the maxima never below the minima.
pub(crate) fn landing_bounds(work: Rect, origin: Point, box_offset: Point, box_size: Size) -> (i32, i32, i32, i32) {
    let min_x = work.left() - origin.x - box_offset.x;
    let max_x = work.right() - origin.x - box_offset.x - box_size.width;
    let min_y = work.top() - origin.y - box_offset.y;
    let max_y = work.bottom() - origin.y - box_offset.y - box_size.height;
    (min_x, min_x.max(max_x), min_y, min_y.max(max_y))
}

/// Every grid cell on a work area, as icon boxes in screen coordinates (column by column): Explorer's grid starts 11
/// px in and 2 px down, cells a spacing apart.
pub(crate) fn grid_slot_rects(origin: Point, spacing: Size, area: Rect, box_offset: Point, box_size: Size) -> Vec<Rect> {
    let w = spacing.width.max(1);
    let h = spacing.height.max(1);
    let x0 = area.left() - origin.x + 11;
    let y0 = area.top() - origin.y + 2;
    let cols = ((area.width - 11) / w).max(1);
    let rows = ((area.height - 2) / h).max(1);
    let mut res = Vec::with_capacity((cols * rows).max(0) as usize);
    for c in 0..cols {
        for r in 0..rows {
            res.push(Rect::new(
                origin.x + x0 + c * w + box_offset.x,
                origin.y + y0 + r * h + box_offset.y,
                box_size.width,
                box_size.height,
            ));
        }
    }
    res
}

/// The icon box of an item at a list-view position, in screen coordinates.
pub(crate) fn icon_box(origin: Point, pos: Pt, box_offset: Point, box_size: Size) -> Rect {
    Rect::new(origin.x + pos.x + box_offset.x, origin.y + pos.y + box_offset.y, box_size.width, box_size.height)
}

/// Which of the monitors (bounds) an icon box belongs to: the one holding its centre, else the first it overlaps.
pub(crate) fn layer_index_for(screens: &[Rect], r#box: Rect) -> Option<usize> {
    let center = r#box.center();
    screens.iter().position(|b| b.contains(center)).or_else(|| screens.iter().position(|b| b.intersects_with(r#box)))
}

impl ShelvesApp {
    /// C# `Layers` (a copy of the list: iterate it without holding the borrow).
    pub fn layers(&self) -> Vec<Rc<DesktopLayer>> {
        self.layers.layers.borrow().clone()
    }
    /// C# `CutNames`: icons cut to the clipboard, drawn faded until they are pasted.
    pub fn cut_names(&self) -> CiSet {
        self.layers.cut_names.borrow().clone()
    }
    /// C# `LastDesktopPoint`.
    pub fn last_desktop_point(&self) -> Option<Point> {
        self.layers.last_desktop_point.get()
    }
    /// C# `IconAreaHeight` (Explorer's LVIR_ICON height).
    pub fn icon_area_height(&self) -> i32 {
        self.layers.icon_area_height.get()
    }
    /// C# `DesktopIconPx` (Explorer's icon size).
    pub fn desktop_icon_px(&self) -> i32 {
        self.layers.desktop_icon_px.get()
    }
    /// C# `DropCells` (screen rectangles to highlight while dragging).
    pub fn drop_cells(&self) -> Vec<Rect> {
        self.layers.drop_cells.borrow().clone()
    }
    /// Every shelved item's name (C# `new HashSet<string>(Layout.AllShelved(), OrdinalIgnoreCase)`).
    fn shelved_set(&self) -> CiSet {
        ci_set(self.layout.borrow().all_shelved())
    }
    /// C# `LayerMode`: Shelves draws the desktop (setting on, not --shots, attached).
    pub fn layer_mode(&self) -> bool {
        let on = self.settings.borrow().draw_desktop;
        on && !self.shot_mode && self.view.attached()
    }
    /// Creates, keeps or removes the layers to match the setting and the monitors, and hides Explorer's list under
    /// them.
    pub(crate) fn ensure_layers(&self) {
        // The session is ending and Explorer's desktop was given back: no new layers over it.
        if self.keeper.ending() {
            return;
        }
        if !self.layer_mode() {
            let old = self.layers();
            if old.is_empty() {
                return;
            }
            for l in &old {
                l.base.close();
                l.base.dispose();
            }
            self.layers.layers.borrow_mut().clear();
            if self.view.attached() && !self.hidden_all.get() {
                self.show_explorer_list(true);
            }
            return;
        }
        let screens = Screen::all_screens();
        let gone: Vec<Rc<DesktopLayer>> = self
            .layers()
            .into_iter()
            .filter(|l| {
                let name = l.screen().device_name;
                !screens.iter().any(|s| s.device_name == name)
            })
            .collect();
        for l in gone {
            l.base.close();
            l.base.dispose();
            self.layers.layers.borrow_mut().retain(|x| !Rc::ptr_eq(x, &l));
        }
        for s in &screens {
            let existing = self.layers().into_iter().find(|x| x.screen().device_name == s.device_name);
            match existing {
                None => {
                    let l = DesktopLayer::new(&self.rc(), s.clone());
                    self.layers.layers.borrow_mut().push(l.clone());
                    if !self.hidden_all.get() && !self.no_icons() {
                        l.base.show();
                    }
                }
                Some(l) => {
                    if l.screen().bounds != s.bounds {
                        l.set_screen(s.clone());
                    }
                }
            }
        }
        self.hide_explorer_icons();
        self.reload_layers(true);
        self.place_all();
    }
    /// Windows' "Show desktop icons" is off (from the desktop's View menu).
    pub(crate) fn no_icons(&self) -> bool {
        (self.view.folder_flags() & DesktopView::FWF_NOICONS) != 0
    }
    /// Keeps Explorer's list hidden (and its DefView, which draws the wallpaper, visible).
    pub(crate) fn hide_explorer_icons(&self) {
        if self.view.attached() && Native::is_window_visible(self.view.list_view()) {
            self.show_explorer_list(false);
        }
        // The view around the list draws the wallpaper, so it always stays shown (a crash of an older build may have
        // left it hidden).
        let dv = self.view.def_view();
        if self.view.attached() && !dv.is_invalid() && !Native::is_window_visible(dv) {
            Native::show_window(dv, 5);
        }
    }
    /// `ShowWindow(list view, show ? 5 /* SW_SHOW, though the C# comment said SW_SHOWNA */ : 0)`.
    pub(crate) fn show_explorer_list(&self, show: bool) {
        Native::show_window(self.view.list_view(), if show { 5 } else { 0 });
    }
    /// Has Explorer's desktop view paint itself again. With its icon list hidden, a game that changes the display mode
    /// can leave its last picture in the view until something repaints it.
    pub(crate) fn repaint_desktop(&self) {
        let dv = self.view.def_view();
        if self.view.attached() && !dv.is_invalid() {
            // RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW
            Native::redraw_window(dv, 0x1 | 0x4 | 0x80 | 0x100);
        }
    }
    /// The layer mode part of the one-second tick: keep Explorer's list hidden and follow its changes.
    pub(crate) fn tick_layers(&self) {
        if !self.layer_mode() {
            if !self.layers.layers.borrow().is_empty() {
                self.ensure_layers();
            }
            return;
        }
        let count = self.layers.layers.borrow().len();
        if count == 0 || count != Screen::all_screens().len() {
            self.ensure_layers();
            return;
        }
        self.hide_explorer_icons();
        let show = !self.hidden_all.get() && !self.no_icons();
        for l in self.layers() {
            let visible = l.base.visible();
            if show && !visible {
                l.base.show();
                l.place_above_desktop();
            } else if !show && visible {
                l.base.hide();
            }
        }
        let now = self.view.positions();
        let same = *self.layers.layer_positions.borrow() == now;
        if !same {
            self.reload_layers(false);
        }
    }
    /// Reads Explorer's list and gives each layer the icons on its monitor (`full` also re-syncs and drops caches).
    pub fn reload_layers(&self, full: bool) {
        if !self.layer_mode() || self.layers.layers.borrow().is_empty() {
            return;
        }
        if full {
            self.keeper.sync();
            self.layers.drop_targets.borrow_mut().clear();
        }
        let items = self.view.items();
        // Icons Explorer just bumped and that are about to go back (KeepPositions): keep showing the old picture rather
        // than flash them at the wrong spots.
        let kept = self.layers.kept.borrow().clone();
        if let Some(k) = kept
            && items.iter().any(|i| k.get(&i.name).is_some_and(|want| i.pos != *want && !DesktopView::is_parked(i.pos)))
        {
            return;
        }
        let positions = self.view.positions();
        *self.layers.layer_positions.borrow_mut() = positions;
        let shelved = self.shelved_set();
        let visible: Vec<DesktopItem> =
            items.into_iter().filter(|i| !DesktopView::is_parked(i.pos) && !shelved.contains_key(&i.name)).collect();
        if full || !visible.is_empty() {
            self.measure(&visible);
        }
        let origin = self.view.origin();
        let box_offset = self.layers.box_offset.get();
        let box_size = self.layers.box_size.get();
        let layers = self.layers();
        let screens: Vec<Rect> = layers.iter().map(|l| l.screen().bounds).collect();
        let mut per_layer: Vec<Vec<LayerIcon>> = vec![Vec::new(); layers.len()];
        for it in &visible {
            let r#box = icon_box(origin, it.pos, box_offset, box_size);
            let Some(k) = layer_index_for(&screens, r#box) else { continue };
            let b = screens[k];
            let label = match self.view.label(it.index) {
                Some(t) if !t.is_empty() => t,
                _ => IconCache::label(&it.name),
            };
            per_layer[k].push(LayerIcon { name: it.name.clone(), index: it.index, pos: it.pos, label, r#box: r#box.offset(-b.x, -b.y) });
        }
        for (l, list) in layers.iter().zip(per_layer) {
            l.set_icons(list);
        }
    }
    /// Takes Explorer's icon size and icon box from its own list, so the icons sit where Explorer keeps them.
    pub(crate) fn measure(&self, visible: &[DesktopItem]) {
        let px = self.view.icon_size();
        if px > 0 && px != self.layers.desktop_icon_px.get() {
            self.layers.desktop_icon_px.set(px);
        }
        let Some(sample) = visible.first() else { return };
        // LVIR_ICON
        let Some(icon) = self.view.item_rect(sample.index, 1) else { return };
        if icon.width <= 0 {
            return;
        }
        self.layers.box_offset.set(Point::new(icon.x - sample.pos.x, icon.y - sample.pos.y));
        self.layers.icon_area_height.set(icon.height);
        let spacing = self.view.spacing();
        self.layers.box_size.set(Size::new(icon.width, icon.height.max(spacing.height - 13)));
    }
    /// The layer whose window is under a screen point.
    pub fn layer_at(&self, screen: Point) -> Option<Rc<DesktopLayer>> {
        let h = Native::window_from_point(screen);
        self.layers().into_iter().find(|l| l.base.is_handle_created() && l.base.handle() == h)
    }
    /// The highest of the layers (each sits right above Progman): shelves go right above it. Walks up from Progman,
    /// since a shelf placed before the layers can sit between them and Progman for a moment. (C# `ShelfWindow.Floor`.)
    pub fn desktop_floor(&self) -> HWND {
        let progman = Native::find_window("Progman");
        let layers = self.layers();
        if layers.is_empty() || progman.is_invalid() {
            return progman;
        }
        let handles: HashSet<isize> = layers.iter().filter(|l| l.base.is_handle_created()).map(|l| l.base.handle().0 as isize).collect();
        let mut h = progman;
        let mut floor = progman;
        let mut found = 0;
        let mut guard = 0;
        while guard < 200 && found < handles.len() {
            h = ShelvesApp::get_window_prev(h);
            if h.is_invalid() {
                break;
            }
            if handles.contains(&(h.0 as isize)) {
                floor = h;
                found += 1;
            }
            guard += 1;
        }
        floor
    }
    /// `GetWindow(h, GW_HWNDPREV)` (zero when none).
    pub(crate) fn get_window_prev(h: HWND) -> HWND {
        crate::interop::native::Native::get_window(h, 3)
    }
    /// A right-click or menu on the layer's desktop happened here (also where "New shelf" from the menu goes).
    pub fn note_desktop_point(&self, p: Point) {
        self.layers.last_desktop_point.set(Some(p));
        self.last_desktop_menu_at.set(Some(p));
    }
    /// True when the item takes drops (cached `ShellOps::is_drop_target`).
    pub fn is_drop_target(&self, name: &str) -> bool {
        let cached = self.layers.drop_targets.borrow().get(name).copied();
        if let Some(v) = cached {
            return v;
        }
        let v = ShellOps::is_drop_target(&self.view, name);
        self.layers.drop_targets.borrow_mut().insert(name, v);
        v
    }
    /// The shortcut arrow at a pixel size (cached `ShellOps::link_overlay`).
    pub fn link_overlay(&self, px: i32) -> Option<Rc<Bitmap>> {
        let cached = self.layers.link_overlays.borrow().get(&px).cloned();
        if let Some(b) = cached {
            return b;
        }
        let b = ShellOps::link_overlay(px).map(Rc::new);
        self.layers.link_overlays.borrow_mut().insert(px, b.clone());
        b
    }
    /// The clipboard changed: anything copied or cut after a cut replaces it, so the faded icons look normal again, as
    /// in Explorer. The cut's own clipboard change (right after it) is not one of those.
    pub fn clipboard_changed(&self) {
        let now = crate::sys::env::tick_count64();
        if self.layers.cut_names.borrow().is_empty() || now.saturating_sub(self.layers.cut_at.get()) < 1000 {
            return;
        }
        self.layers.cut_names.borrow_mut().clear();
        for l in self.layers() {
            l.render_all();
        }
    }
    /// These icons were cut: drawn faded from now on.
    pub fn mark_cut(&self, names: &[String]) {
        {
            let mut cut = self.layers.cut_names.borrow_mut();
            cut.clear();
            for n in names {
                cut.insert(n.as_str(), ());
            }
        }
        self.layers.cut_at.set(crate::sys::env::tick_count64());
        for l in self.layers() {
            l.render_all();
        }
    }
    /// Every desktop item's name now (shelved ones too).
    pub fn desktop_names(&self) -> CiSet {
        ci_set(self.view.items().into_iter().map(|i| i.name))
    }
    /// After a shell operation (they finish on their own time): read Explorer's list again, twice (300, 1500 ms).
    pub fn check_soon(&self) {
        for ms in [300u32, 1500] {
            let me = self.me.clone();
            Timer::once(ms, move || {
                if let Some(app) = me.upgrade() {
                    app.keeper.check();
                    app.reload_layers(false);
                }
            });
        }
    }
    /// Moves desktop icons by a drag's distance. With "Align icons to grid" each lands on the nearest free cell; icons
    /// are kept on the monitor they were dropped on.
    pub fn move_icons(&self, names: &[String], dx: i32, dy: i32, drop_at: Point) {
        if !self.view.attached() {
            return;
        }
        let items = self.view.items();
        let set = ci_set(names.iter().map(String::as_str));
        let moving: Vec<DesktopItem> =
            items.iter().filter(|i| set.contains_key(&i.name) && !DesktopView::is_parked(i.pos)).cloned().collect();
        let targets: Vec<Pt> = moving.iter().map(|i| Pt::new(i.pos.x + dx, i.pos.y + dy)).collect();
        self.place(&items, &moving, &targets, Screen::from_point(drop_at).working_area);
    }
    /// Puts icons at a screen point: the first one centred there, the others in the next free spots.
    pub fn place_at(&self, names: &[String], screen: Point) {
        if !self.view.attached() || names.is_empty() {
            return;
        }
        let items = self.view.items();
        let set = ci_set(names.iter().map(String::as_str));
        let moving: Vec<DesktopItem> = items.iter().filter(|i| set.contains_key(&i.name)).cloned().collect();
        let origin = self.view.origin();
        let sp = self.view.spacing();
        let bo = self.layers.box_offset.get();
        let bs = self.layers.box_size.get();
        let first = Pt::new(screen.x - origin.x - bo.x - bs.width / 2, screen.y - origin.y - bo.y - self.layers.icon_area_height.get() / 2);
        // Without the grid, the rest go below the first, a column at a time, a cell apart.
        let targets = place_at_targets(first, moving.len(), sp);
        self.place(&items, &moving, &targets, Screen::from_point(screen).working_area);
    }
    /// Moves the items to their landing spots, saves Explorer's state, reloads the layers.
    pub(crate) fn place(&self, items: &[DesktopItem], moving: &[DesktopItem], targets: &[Pt], work: Rect) {
        let fin = self.landing(items, moving, targets, work);
        for (m, p) in moving.iter().zip(&fin) {
            self.view.move_item(m.index, *p);
            self.layout.borrow_mut().home.remove(&m.name);
        }
        // Explorer keeps moves only once it saves them; a Refresh would otherwise put the icons back.
        self.view.save_state();
        self.reload_layers(false);
    }
    /// Where moved icons end up: kept inside the work area, and with grid alignment on, each on the nearest cell no
    /// other icon holds. Used for the drop itself and for its preview while dragging.
    pub(crate) fn landing(&self, items: &[DesktopItem], moving: &[DesktopItem], targets: &[Pt], work: Rect) -> Vec<Pt> {
        let mut res = Vec::with_capacity(moving.len());
        let origin = self.view.origin();
        let sp = self.view.spacing();
        let w = sp.width.max(1);
        let h = sp.height.max(1);
        let shelved = self.shelved_set();
        let moving_names = ci_set(moving.iter().map(|m| m.name.as_str()));
        let mut taken: HashSet<Pt> = items
            .iter()
            .filter(|i| !DesktopView::is_parked(i.pos) && !shelved.contains_key(&i.name) && !moving_names.contains_key(&i.name))
            .map(|i| IconKeeper::nearest_cell(i.pos, origin, w, h).0)
            .collect();
        // Keep each icon's box inside the work area it lands on.
        let (min_x, max_x, min_y, max_y) = landing_bounds(work, origin, self.layers.box_offset.get(), self.layers.box_size.get());
        let align = self.settings.borrow().align_to_grid;
        for t in targets.iter().take(moving.len()) {
            let mut p = Pt::new(t.x.clamp(min_x, max_x), t.y.clamp(min_y, max_y));
            if align {
                let (c, area) = IconKeeper::nearest_cell(p, origin, w, h);
                p = IconKeeper::free_cell_near(c, area, origin, w, h, &taken);
                taken.insert(p);
            }
            res.push(p);
        }
        res
    }
    /// While dragging icons over the desktop: highlights the cells they would land on if dropped now.
    pub fn preview_drop(&self, names: &[String], dx: i32, dy: i32, at: Point) {
        let align = self.settings.borrow().align_to_grid;
        if !align || !self.layer_mode() {
            self.clear_drop_preview();
            return;
        }
        let cached = self.layers.drag_items.borrow().clone();
        let drag_items = match cached {
            Some(d) => d,
            None => {
                let d = Rc::new(self.view.items());
                *self.layers.drag_items.borrow_mut() = Some(d.clone());
                d
            }
        };
        let set = ci_set(names.iter().map(String::as_str));
        let moving: Vec<DesktopItem> =
            drag_items.iter().filter(|i| set.contains_key(&i.name) && !DesktopView::is_parked(i.pos)).cloned().collect();
        let targets: Vec<Pt> = moving.iter().map(|i| Pt::new(i.pos.x + dx, i.pos.y + dy)).collect();
        let fin = self.landing(&drag_items, &moving, &targets, Screen::from_point(at).working_area);
        let origin = self.view.origin();
        let bo = self.layers.box_offset.get();
        let bs = self.layers.box_size.get();
        let cells: Vec<Rect> = fin.iter().map(|p| icon_box(origin, *p, bo, bs)).collect();
        if *self.layers.drop_cells.borrow() == cells {
            return;
        }
        let old = self.layers.drop_cells.replace(cells.clone());
        let all: Vec<Rect> = old.into_iter().chain(cells).collect();
        for l in self.layers() {
            l.redraw_screen_rects(&all);
        }
    }
    /// Removes the drop preview (and forgets the drag's items).
    pub fn clear_drop_preview(&self) {
        *self.layers.drag_items.borrow_mut() = None;
        if self.layers.drop_cells.borrow().is_empty() {
            return;
        }
        let old = self.layers.drop_cells.replace(Vec::new());
        for l in self.layers() {
            l.redraw_screen_rects(&old);
        }
    }
    /// The desktop icon that takes drops (a folder, the Recycle Bin, a program) under a screen point, other than the
    /// dragged ones, or None: from the icons Shelves draws, or from Explorer's own list when it draws them.
    pub fn drop_target_at(&self, screen: Point, dragged: &[String]) -> Option<String> {
        if let Some(layer) = self.layer_at(screen) {
            return layer.drop_target_at(layer.to_client(screen), dragged);
        }
        if !self.view.attached() || self.layer_mode() {
            return None;
        }
        let index = self.view.hit_test(screen);
        if index < 0 {
            return None;
        }
        let name = self.view.items().into_iter().find(|i| i.index == index)?.name;
        if dragged.iter().any(|d| eq_ignore_case(d, &name)) {
            return None;
        }
        if self.is_drop_target(&name) { Some(name) } else { None }
    }
    /// Lights up the drop-target icon under a shelf's drag (on the desktop Shelves draws), or nothing.
    pub fn show_drop_target_at(&self, screen: Point, dragged: &[String]) {
        let over = self.layer_at(screen);
        for l in self.layers() {
            let target = match &over {
                Some(o) if Rc::ptr_eq(o, &l) => l.drop_target_at(l.to_client(screen), dragged),
                _ => None,
            };
            l.show_drop_target(target.as_deref());
        }
    }
    /// Our icons dropped onto a folder, the Recycle Bin or a program: the shell does what Explorer would (DragEnter,
    /// DragOver, Drop on the target's IDropTarget; may show modal shell UI owned by `hwnd`).
    pub fn drop_on_item(&self, hwnd: HWND, names: &[String], target: &str, at: Point, mods: Keys) {
        let Some(group) = ItemGroup::from_desktop(&self.view, names) else { return };
        let data = ShellOps::data_object(hwnd, &group);
        let dt = ShellOps::drop_target(hwnd, target);
        let (Some(data), Some(dt)) = (data, dt) else { return };
        let keys = drop_keys(mods);
        let p = POINTL { x: at.x, y: at.y };
        // Copy, move, link: the target picks, as with a real drag.
        let mut effect = DROPEFFECT(7);
        // The C# declared these [PreserveSig] and ignored the HRESULTs: only `effect` matters.
        unsafe {
            let _ = dt.DragEnter(&data, MODIFIERKEYS_FLAGS(keys), p, &mut effect);
            if effect.0 == 0 {
                let _ = dt.DragLeave();
                return;
            }
            // A real drag reports a move over the target before the drop; some targets decide only then.
            effect = DROPEFFECT(7);
            let _ = dt.DragOver(MODIFIERKEYS_FLAGS(keys), p, &mut effect);
            if effect.0 == 0 {
                let _ = dt.DragLeave();
                return;
            }
            let _ = dt.Drop(&data, MODIFIERKEYS_FLAGS(keys & !1), p, &mut effect);
        }
        self.check_soon();
        drop(group);
    }
    /// What a drop of our icons on a target would do, worded as Windows words it beside a drag ("Move to Recycle Bin",
    /// "Copy to Photos", "Open with Paint"), or Nones when there is no target: (format with {0}, target name). The
    /// shell's own drop target is asked, so it matches what the drop will do; the answer is kept until the target or
    /// keys change.
    pub fn drop_tip(&self, hwnd: HWND, names: &[String], target: Option<&str>, mods: Keys) -> (Option<String>, Option<String>) {
        let Some(target) = target else {
            *self.layers.tip_key.borrow_mut() = None;
            return (None, None);
        };
        let mods = mods & (Keys::Control | Keys::Shift | Keys::Alt);
        let key = format!("{}|{}|{}", target, mods.0, names.join("|"));
        if self.layers.tip_key.borrow().as_deref() == Some(key.as_str()) {
            return self.layers.tip_text.borrow().clone();
        }
        *self.layers.tip_key.borrow_mut() = Some(key);
        *self.layers.tip_text.borrow_mut() = (None, None);
        let Some(group) = ItemGroup::from_desktop(&self.view, names) else { return (None, None) };
        let data = ShellOps::data_object(hwnd, &group);
        let dt = ShellOps::drop_target(hwnd, target);
        let (Some(data), Some(dt)) = (data, dt) else { return (None, None) };
        let keys = drop_keys(mods);
        let mut effect = DROPEFFECT(7);
        unsafe {
            let _ = dt.DragEnter(&data, MODIFIERKEYS_FLAGS(keys), POINTL::default(), &mut effect);
            let _ = dt.DragLeave();
        }
        drop(group);
        let folder = target.starts_with("::") || std::path::Path::new(target).is_dir();
        let text = match drop_format(effect.0, folder) {
            Some(format) => (Some(L::t(format)), Some(ShellOps::display_name(target))),
            None => (None, None),
        };
        *self.layers.tip_text.borrow_mut() = text.clone();
        text
    }
    /// New items (from New, Paste, or files dropped on the desktop) appear where it happened. The shell makes them on
    /// its own time, so this watches for them for a few seconds (`wait_ms`, C# default 4000). A new one Explorer wants
    /// a name for gets our name box, since Explorer's own one would open in its hidden list.
    pub fn place_new(&self, before: CiSet, screen: Point, rename: bool, wait_ms: u32) {
        self.layers.cut_names.borrow_mut().clear();
        let sw = Instant::now();
        let t = Timer::new(120);
        let me = self.me.clone();
        // A COM call inside the tick can run a nested tick; it must not place the same items twice.
        let busy = Cell::new(false);
        t.on_tick(move |t| {
            let Some(app) = me.upgrade() else {
                t.stop();
                return;
            };
            let Some(_busy) = enter(&busy) else { return };
            if sw.elapsed().as_millis() > wait_ms as u128 || !app.view.attached() {
                t.stop();
                app.reload_layers(false);
                return;
            }
            let added: Vec<String> = app.desktop_names().keys().filter(|n| !before.contains_key(n)).map(String::from).collect();
            if added.is_empty() {
                return;
            }
            t.stop();
            app.keeper.sync();
            app.place_at(&added, screen);
            if rename && added.len() == 1 && app.view.renaming() {
                app.view.cancel_edit();
                let layer = app.layers().into_iter().find(|l| l.icons().iter().any(|i| eq_ignore_case(&i.name, &added[0])));
                if let Some(layer) = layer {
                    layer.begin_rename(&added[0]);
                }
            }
        });
        t.start();
    }
    /// Shown after the mouse draws a box on the desktop with the right button.
    pub fn offer_new_shelf(&self, r: Rect, at: Point, closed: Box<dyn FnOnce()>) {
        self.on_box_drawn(r, at, Some(closed));
    }
    /// A copy is about to happen (Ctrl+C): cut icons look normal again at once, not when the copy lands.
    pub fn clear_cut(&self) {
        if self.layers.cut_names.borrow().is_empty() {
            return;
        }
        self.layers.cut_names.borrow_mut().clear();
        for l in self.layers() {
            l.render_all();
        }
    }
    /// The Recycle Bin's icon shows whether it is empty, but it is not a file, so no folder watcher sees it change.
    /// Asked each second; when it turns empty or full, its icon is read again and redrawn.
    pub(crate) fn check_recycle_bin(&self) {
        let Some(empty) = ShellOps::recycle_bin_empty() else { return };
        let was = self.layers.bin_empty.get();
        if was == Some(empty) {
            return;
        }
        self.layers.bin_empty.set(Some(empty));
        if was.is_none() {
            return;
        }
        IconCache::forget(Some(ShellOps::RECYCLE_BIN_NAME));
        for l in self.layers() {
            l.render_all();
        }
        let windows = self.windows.borrow().clone();
        for w in windows {
            w.repaint();
        }
    }
    /// Name to list-view position of the visible, unshelved icons (first wins on duplicate names).
    pub fn visible_positions(&self) -> CiMap<Pt> {
        let shelved = self.shelved_set();
        let mut res = CiMap::new();
        for i in self.view.items() {
            if !DesktopView::is_parked(i.pos) && !shelved.contains_key(&i.name) {
                res.try_add(i.name, i.pos);
            }
        }
        res
    }
    /// For a while (`ms`), puts back any of these icons that Explorer moves (it reloads its list on Refresh).
    pub fn keep_positions(&self, positions: Rc<CiMap<Pt>>, ms: u32) {
        let sw = Instant::now();
        let t = Timer::new(40);
        *self.layers.kept.borrow_mut() = Some(positions.clone());
        let me = self.me.clone();
        // A move waits on Explorer (and pumps messages): a nested tick must not run the same pass.
        let busy = Cell::new(false);
        t.on_tick(move |t| {
            let Some(app) = me.upgrade() else {
                t.stop();
                return;
            };
            let Some(_busy) = enter(&busy) else { return };
            if sw.elapsed().as_millis() > ms as u128 || !app.view.attached() {
                t.stop();
                let mine = app.layers.kept.borrow().as_ref().is_some_and(|k| Rc::ptr_eq(k, &positions));
                if mine {
                    *app.layers.kept.borrow_mut() = None;
                }
                app.reload_layers(false);
                return;
            }
            let mut moved = false;
            let shelved = app.shelved_set();
            for it in app.view.items() {
                // Not one of them, already in place, or shelved since (the shelf hides it).
                let Some(want) = positions.get(&it.name).copied() else { continue };
                if it.pos == want || shelved.contains_key(&it.name) {
                    continue;
                }
                app.view.move_item(it.index, want);
                moved = true;
            }
            if moved {
                app.view.save_state();
                app.reload_layers(false);
            }
        });
        t.start();
    }
    /// C# `SetShowGridSlots(on)`: saves the setting (no redraw).
    pub fn set_show_grid_slots(&self, on: bool) {
        self.settings.borrow_mut().show_grid_slots = on;
        self.save_settings();
    }
    /// Grid slots are drawn: icons are being moved, the option is on, and so is snapping to the grid.
    pub fn grid_slots_shown(&self) -> bool {
        let (slots, align) = {
            let s = self.settings.borrow();
            (s.show_grid_slots, s.align_to_grid)
        };
        self.layers.moving_icons.get() && slots && align && self.layer_mode()
    }
    /// Icons started or stopped moving (a drag on the desktop or out of a shelf): the slots come and go with it.
    pub fn set_moving_icons(&self, on: bool) {
        if self.layers.moving_icons.get() == on {
            return;
        }
        self.layers.moving_icons.set(on);
        if !on {
            self.clear_drop_preview();
        }
        let (slots, align) = {
            let s = self.settings.borrow();
            (s.show_grid_slots, s.align_to_grid)
        };
        if slots && align {
            for l in self.layers() {
                l.render_all();
            }
        }
    }
    /// Every grid cell on a monitor's work area, as icon boxes in screen coordinates: the same cells
    /// `IconKeeper::nearest_cell` snaps icons to.
    pub fn grid_slots(&self, screen: &Screen) -> Vec<Rect> {
        if !self.view.attached() {
            return Vec::new();
        }
        let origin = self.view.origin();
        let sp = self.view.spacing();
        grid_slot_rects(origin, sp, screen.working_area, self.layers.box_offset.get(), self.layers.box_size.get())
    }
    /// The setting changed (tray menu or settings).
    pub fn set_draw_desktop(&self, on: bool) {
        self.settings.borrow_mut().draw_desktop = on;
        self.save_settings();
        self.ensure_layers();
        if !on {
            self.refresh_icon_rects();
        }
    }
    /// A crash or a kill must never leave the desktop without icons: show Explorer's list again (no COM). Wired into
    /// the fatal panic path in `main` (the C# never called it).
    pub fn emergency_show_icons() {
        let _ = crate::forms::guard(|| {
            let show = |parent: HWND| {
                let dv = Native::find_window_ex(parent, HWND::default(), "SHELLDLL_DefView");
                if dv.is_invalid() {
                    return false;
                }
                let lv = Native::find_window_ex(dv, HWND::default(), "SysListView32");
                Native::show_window(dv, 5);
                if !lv.is_invalid() {
                    Native::show_window(lv, 5);
                }
                true
            };
            if !show(Native::find_window("Progman")) {
                // Older builds keep the desktop view under a WorkerW.
                let mut w = Native::find_window_ex(HWND::default(), HWND::default(), "WorkerW");
                while !w.is_invalid() && !show(w) {
                    w = Native::find_window_ex(HWND::default(), w, "WorkerW");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_keys_follow_the_modifiers() {
        assert_eq!(drop_keys(Keys::None), 1);
        assert_eq!(drop_keys(Keys::Control), 1 | 8);
        assert_eq!(drop_keys(Keys::Shift | Keys::Alt), 1 | 4 | 32);
        // A key code mixed in changes nothing.
        assert_eq!(drop_keys(Keys::Control | Keys::Enter), 9);
    }

    #[test]
    fn drop_format_prefers_move_then_copy_then_link() {
        assert_eq!(drop_format(7, true), Some("DropMove"));
        assert_eq!(drop_format(5, true), Some("DropCopy"));
        assert_eq!(drop_format(1, false), Some("DropOpen"));
        assert_eq!(drop_format(4, false), Some("DropLink"));
        assert_eq!(drop_format(0, true), None);
    }

    #[test]
    fn place_at_targets_fill_columns_of_six() {
        let t = place_at_targets(Pt::new(100, 50), 8, Size::new(76, 103));
        assert_eq!(t[0], Pt::new(100, 50));
        assert_eq!(t[5], Pt::new(100, 50 + 5 * 103));
        assert_eq!(t[6], Pt::new(176, 50));
        assert_eq!(t[7], Pt::new(176, 153));
        assert!(place_at_targets(Pt::new(0, 0), 0, Size::new(1, 1)).is_empty());
    }

    #[test]
    fn landing_bounds_keep_the_box_inside_the_work_area() {
        let work = Rect::new(0, 0, 1920, 1040);
        let (min_x, max_x, min_y, max_y) = landing_bounds(work, Point::new(0, 0), Point::new(-11, 3), Size::new(75, 90));
        assert_eq!((min_x, max_x, min_y, max_y), (11, 1920 + 11 - 75, -3, 1040 - 3 - 90));
        // A work area smaller than the box: the maximum never goes below the minimum.
        let (a, b, c, d) = landing_bounds(Rect::new(10, 10, 20, 20), Point::new(0, 0), Point::new(0, 0), Size::new(75, 90));
        assert_eq!((a, b, c, d), (10, 10, 10, 10));
    }

    #[test]
    fn grid_slots_go_column_by_column() {
        let slots = grid_slot_rects(
            Point::new(0, 0),
            Size::new(76, 103),
            Rect::new(0, 0, 11 + 76 * 2, 2 + 103 * 3),
            Point::new(-11, 3),
            Size::new(75, 90),
        );
        assert_eq!(slots.len(), 6);
        assert_eq!(slots[0], Rect::new(0, 5, 75, 90));
        assert_eq!(slots[1], Rect::new(0, 108, 75, 90));
        assert_eq!(slots[3], Rect::new(76, 5, 75, 90));
        // At least one cell, even on a tiny area.
        assert_eq!(grid_slot_rects(Point::new(0, 0), Size::new(0, 0), Rect::new(0, 0, 5, 1), Point::new(0, 0), Size::new(1, 1)).len(), 1);
    }

    #[test]
    fn icons_go_to_the_monitor_holding_their_centre() {
        let screens = [Rect::new(0, 0, 1920, 1080), Rect::new(1920, 0, 1920, 1080)];
        assert_eq!(layer_index_for(&screens, Rect::new(1900, 10, 75, 90)), Some(1));
        assert_eq!(layer_index_for(&screens, Rect::new(1800, 10, 75, 90)), Some(0));
        // Centre off every monitor: the first one it overlaps.
        assert_eq!(layer_index_for(&screens, Rect::new(-60, 10, 75, 90)), Some(0));
        assert_eq!(layer_index_for(&screens, Rect::new(5000, 10, 75, 90)), None);
        assert_eq!(icon_box(Point::new(-1920, 0), Pt::new(2000, 20), Point::new(-11, 3), Size::new(75, 90)), Rect::new(69, 23, 75, 90));
    }
}
