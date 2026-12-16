//! `IconKeeper`: keeps Explorer's copies of shelved icons out of sight and puts them back when they leave a shelf.

use crate::common::{CiSet, Pt, ci_set, eq_ignore_case};
use crate::desktop::desktop_view::{DesktopItem, DesktopView};
use crate::forms::{Event, Screen};
use crate::gfx::{Point, Rect, Size};
use shelves_core::compat::CiMap;
use shelves_core::compat::text::ignore_case_key;
use shelves_core::model::Layout;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// C# nested `record Snapshot(Point Press, Dictionary<string, Pt> Pos)`: where the desktop's own icons were when the
/// button went down at `press`.
#[derive(Clone, Debug)]
pub struct VisibleSnapshot {
    pub press: Point,
    pub pos: CiMap<Pt>,
}

/// Keeps Explorer's copies of shelved icons out of sight and puts them back when they leave a shelf. Explorer reloads
/// its saved layout on F5 and after a restart, which brings parked icons back; `check` notices (cheaply, without COM)
/// and parks them again.
///
/// C# took `Func<Layout> layout` (always the app's current layout); here the app's `Rc<RefCell<Layout>>` is shared,
/// and `RestoreSnapshot` replaces its contents in place. Borrow it only to copy what you need.
///
/// Every `DesktopView` call sends messages to Explorer (and may run our own handlers meanwhile), so no `RefCell` of
/// this object or of the layout is borrowed across one.
pub struct IconKeeper {
    pub(crate) view: Rc<DesktopView>,
    pub(crate) layout: Rc<RefCell<Layout>>,
    /// Raised when the layout's saved home positions change, so it can be saved.
    pub homes_changed: Event<()>,
    /// Raised after a full sync with every desktop item, when the set of names changed, so shelves can refresh.
    pub synced: Event<Rc<Vec<DesktopItem>>>,
    pub(crate) last_count: Cell<i32>,
    pub(crate) last_parked: Cell<i32>,
    /// The shelved icons' list-view indices at the last full sync, with their off-screen spots (in the order the sync
    /// found them, as the C# Dictionary enumerated them).
    pub(crate) slot_by_index: RefCell<Vec<(i32, Pt)>>,
    /// The label at each of those indices at the last sync, to check an index still holds the same icon.
    pub(crate) label_by_index: RefCell<HashMap<i32, Option<String>>>,
    pub(crate) needs_confirm: Cell<bool>,
    pub(crate) last_names: RefCell<String>,
    pub(crate) paused: Cell<bool>,
    /// Set while the session ends, after every icon was put back: nothing may hide one again.
    pub(crate) ending: Cell<bool>,
    pub(crate) last: RefCell<Rc<Vec<DesktopItem>>>,
    pub(crate) visible_before: RefCell<Option<VisibleSnapshot>>,
}

impl IconKeeper {
    pub fn new(view: Rc<DesktopView>, layout: Rc<RefCell<Layout>>) -> IconKeeper {
        IconKeeper {
            view,
            layout,
            homes_changed: Event::new(),
            synced: Event::new(),
            last_count: Cell::new(-1),
            last_parked: Cell::new(-1),
            slot_by_index: RefCell::new(Vec::new()),
            label_by_index: RefCell::new(HashMap::new()),
            needs_confirm: Cell::new(false),
            last_names: RefCell::new(String::new()),
            paused: Cell::new(false),
            ending: Cell::new(false),
            last: RefCell::new(Rc::new(Vec::new())),
            visible_before: RefCell::new(None),
        }
    }
    /// Set when icons were re-hidden by index (fast path); a full sync confirms by name soon after.
    pub fn needs_confirm(&self) -> bool {
        self.needs_confirm.get()
    }
    /// While true (an icon drag is running), checks do nothing, so Explorer's drop is not undone mid-way.
    pub fn paused(&self) -> bool {
        self.paused.get()
    }
    pub fn set_paused(&self, on: bool) {
        self.paused.set(on);
    }
    /// While true (the session is ending and the icons were put back), `sync` and `check` hide nothing.
    pub fn ending(&self) -> bool {
        self.ending.get()
    }
    pub fn set_ending(&self, on: bool) {
        self.ending.set(on);
    }
    /// C# `Last`: every desktop item at the last full sync.
    pub fn last(&self) -> Rc<Vec<DesktopItem>> {
        self.last.borrow().clone()
    }

    /// A saved home position of an item, copied out of the layout.
    fn home_of(&self, name: &str) -> Option<Pt> {
        self.layout.borrow().home.get(name).copied()
    }

    /// C#: `l.Home.TryGetValue(name, out var h) && !Occupied(taken, h) && OnScreen(h) ? h : FreeSpot(taken)`.
    fn home_or_free(&self, name: &str, taken: &[Pt]) -> Pt {
        match self.home_of(name) {
            Some(h) if !self.occupied(taken, h) && self.on_screen(h) => h,
            _ => self.free_spot(taken),
        }
    }

    /// Full pass: parks every shelved icon that is showing, puts back any parked icon that is no longer shelved.
    pub fn sync(&self) -> Rc<Vec<DesktopItem>> {
        if !self.view.attached() || self.ending.get() {
            return self.last();
        }
        let shelved = self.shelved_names();
        let items = self.view.items();
        let mut homes = false;
        let mut parked = 0;
        let mut slot = 0;
        let mut slots: Vec<(i32, Pt)> = Vec::new();
        // Spots taken by icons that stay visible, so a returning icon never lands on top of one.
        let mut taken: Vec<Pt> =
            items.iter().filter(|i| !shelved.contains_key(&i.name) && !DesktopView::is_parked(i.pos)).map(|i| i.pos).collect();
        for it in &items {
            let is_parked = DesktopView::is_parked(it.pos);
            if shelved.contains_key(&it.name) {
                if !is_parked {
                    // Only a newly shelved icon gets its home saved. One that already has a home was hidden before
                    // and moved back by Explorer (F5, a drop), so where it is now is not where it belongs.
                    if self.layout.borrow_mut().home.try_add(it.name.clone(), it.pos) {
                        homes = true;
                    }
                    self.view.move_item(it.index, DesktopView::park_slot(slot, self.view.spacing()));
                }
                let spot = DesktopView::park_slot(slot, self.view.spacing());
                match slots.iter_mut().find(|(i, _)| *i == it.index) {
                    Some(e) => e.1 = spot,
                    None => slots.push((it.index, spot)),
                }
                slot += 1;
                parked += 1;
            } else if is_parked {
                // Out of every shelf but still hidden (a shelf was deleted while Explorer was busy, or Shelves
                // stopped mid-way): bring it home.
                let to = self.home_or_free(&it.name, &taken);
                self.view.move_item(it.index, to);
                taken.push(to);
                let removed = self.layout.borrow_mut().home.remove(&it.name).is_some();
                homes |= removed;
            }
        }
        self.last_count.set(self.view.count());
        self.last_parked.set(parked);
        // C# order: the slots are stored before the labels are read (each label is a call into Explorer).
        let indices: Vec<i32> = slots.iter().map(|&(i, _)| i).collect();
        *self.slot_by_index.borrow_mut() = slots;
        let labels: HashMap<i32, Option<String>> = indices.into_iter().map(|i| (i, self.view.label(i))).collect();
        *self.label_by_index.borrow_mut() = labels;
        self.needs_confirm.set(false);
        if homes {
            self.homes_changed.fire();
        }
        let last = Rc::new(self.view.items());
        *self.last.borrow_mut() = last.clone();
        // Shelves only need redrawing when the set of desktop items changed, not when icons merely moved.
        let names = sorted_names(&last);
        let changed = *self.last_names.borrow() != names;
        if changed {
            *self.last_names.borrow_mut() = names;
            self.synced.raise(&last);
        }
        last
    }

    /// Cheap check, run on a timer and on list-view events: the item count or the number of parked icons changed (F5,
    /// a new or deleted file, Explorer moving icons). Runs a full `sync` if so. True when something was re-hidden.
    pub fn check(&self) -> bool {
        if !self.view.attached() || self.paused.get() || self.ending.get() {
            return false;
        }
        let count = self.view.count();
        let positions = self.view.positions();
        let parked = positions.iter().filter(|p| DesktopView::is_parked(**p)).count() as i32;
        if count == self.last_count.get() && parked == self.last_parked.get() {
            return false;
        }
        // Explorer pulled hidden icons on screen (it does on every drop) but no file came or went, so the list-view
        // indices from the last sync still hold: queue the moves straight back without waiting on Explorer. A full
        // sync by name follows once things settle (needs_confirm), in case the indices were reordered (a sort).
        let slots = self.slot_by_index.borrow().clone();
        if count == self.last_count.get() && parked < self.last_parked.get() && !slots.is_empty() {
            // Explorer can reorder its list while it handles a drop (the dropped icons move), so an index may now
            // hold a different icon: check each one's label first, and fall back to the by-name sync on any doubt.
            let mut to_park: Vec<(i32, Pt)> = Vec::new();
            let mut sure = true;
            for (i, spot) in slots {
                if i < 0 || i as usize >= positions.len() || DesktopView::is_parked(positions[i as usize]) {
                    continue;
                }
                let label = self.view.label(i);
                let want = self.label_by_index.borrow().get(&i).cloned();
                let same = matches!((&label, &want), (Some(l), Some(Some(w))) if w == l);
                if !same {
                    sure = false;
                    break;
                }
                to_park.push((i, spot));
            }
            // Each label is a call into Explorer, during which WM_QUERYENDSESSION can arrive and put every icon back:
            // the spots read before it are stale then.
            if self.ending.get() {
                return false;
            }
            if sure {
                for (i, spot) in to_park {
                    self.view.post_move(i, spot);
                }
                self.needs_confirm.set(true);
                return true;
            }
        }
        // Files came or went: indices may have shifted, so find icons by name.
        self.sync();
        true
    }

    /// Names of every shelved icon: these belong off screen, whatever Explorer shows for a moment.
    pub(crate) fn shelved_names(&self) -> CiSet {
        let names: Vec<String> = self.layout.borrow().all_shelved().map(String::from).collect();
        ci_set(names)
    }
    /// The desktop's own (not shelved) icons that are on screen.
    pub(crate) fn desktop_icons(&self, items: &[DesktopItem]) -> Vec<DesktopItem> {
        let shelved = self.shelved_names();
        items.iter().filter(|i| !DesktopView::is_parked(i.pos) && !shelved.contains_key(&i.name)).cloned().collect()
    }
    /// Notes where every desktop icon is when the button goes down at `press` (see `restore_shoved`).
    pub fn remember_visible(&self, press: Point) {
        *self.visible_before.borrow_mut() = None;
        if !self.view.attached() {
            return;
        }
        let items = self.view.items();
        let mut pos: CiMap<Pt> = CiMap::new();
        for i in self.desktop_icons(&items) {
            // GroupBy(name, OrdinalIgnoreCase) + First(): the first icon of each name wins.
            pos.try_add(i.name, i.pos);
        }
        *self.visible_before.borrow_mut() = Some(VisibleSnapshot { press, pos });
    }
    /// Drops the snapshot: the drag it was taken for is over.
    pub fn forget_visible(&self) {
        *self.visible_before.borrow_mut() = None;
    }
    /// After a drop: while handling it, Explorer pulls every hidden icon on screen and pushes visible icons aside to
    /// make room. Puts each visible icon that was not dragged (not selected) back where it was before the drag, unless
    /// a dropped icon now sits there. Returns how many it moved back. (C# defaults: `Point.Empty` for both.)
    pub fn restore_shoved(&self, press: Point, release: Point) -> i32 {
        let snap = self.visible_before.borrow_mut().take();
        // Only the snapshot taken when this very drag began: one left from an earlier press would move icons by the
        // wrong amount.
        let Some(snap) = snap else { return 0 };
        if snap.press != press || !self.view.attached() || self.paused.get() {
            return 0;
        }
        let before = snap.pos;
        let shelved = self.shelved_names();
        let items: Vec<DesktopItem> = self.view.items().into_iter().filter(|i| !shelved.contains_key(&i.name)).collect();
        let selected = self.view.selected_indices();
        let sp = self.view.spacing();
        let dropped: Vec<Pt> = items.iter().filter(|i| selected.contains(&i.index)).map(|i| i.pos).collect();
        let mut moved = 0;
        // The dragged icons go where the mouse took them: their old spot moved by the drag, which is where Explorer
        // puts them too unless its shuffle pushed them elsewhere.
        let dx = release.x.wrapping_sub(press.x);
        let dy = release.y.wrapping_sub(press.y);
        if dx != 0 || dy != 0 {
            for it in items.iter().filter(|i| selected.contains(&i.index)) {
                let Some(&was) = before.get(&it.name) else { continue };
                let target = Pt::new(was.x.wrapping_add(dx), was.y.wrapping_add(dy));
                if target == it.pos || DesktopView::is_parked(target) {
                    continue;
                }
                // Explorer's shuffle nudges a dropped icon a cell or so at most. Anything further means the snapshot
                // does not fit what happened: leave the icon where Explorer dropped it.
                if (target.x - it.pos.x).abs() > 2 * sp.width || (target.y - it.pos.y).abs() > 2 * sp.height {
                    continue;
                }
                self.view.move_item(it.index, target);
                moved += 1;
            }
        }
        for it in &items {
            if selected.contains(&it.index) || DesktopView::is_parked(it.pos) {
                continue;
            }
            let Some(&was) = before.get(&it.name) else { continue };
            if was == it.pos {
                continue;
            }
            // The user dropped an icon onto this one's spot: leave it where Explorer moved it.
            if dropped.iter().any(|d| (d.x - was.x).abs() < sp.width / 2 && (d.y - was.y).abs() < sp.height / 2) {
                continue;
            }
            self.view.move_item(it.index, was);
            moved += 1;
        }
        moved
    }
    /// Where every icon left on the desktop sits now, by name (see `Layout::desk`).
    pub fn desk_spots(&self) -> CiMap<Pt> {
        let mut map = CiMap::new();
        if !self.view.attached() {
            return map;
        }
        let items = self.view.items();
        for it in self.desktop_icons(&items) {
            map.try_add(it.name, it.pos);
        }
        map
    }
    /// Puts the desktop's icons back where Shelves last saw them (Explorer may have shuffled them while it loaded).
    /// Icons with a saved spot go there first; any other icon in one of those cells moves to a free one. Returns how
    /// many moved.
    pub fn put_back(&self, spots: &CiMap<Pt>) -> i32 {
        if !self.view.attached() || spots.is_empty() {
            return 0;
        }
        let items = self.view.items();
        let icons = self.desktop_icons(&items);
        let mut taken: Vec<Pt> = Vec::new();
        let mut moves: Vec<(DesktopItem, Pt)> = Vec::new();
        let mut rest: Vec<DesktopItem> = Vec::new();
        for it in icons {
            match spots.get(&it.name).copied() {
                Some(s) if self.on_screen(s) && !self.occupied(&taken, s) => {
                    taken.push(s);
                    if s != it.pos {
                        moves.push((it, s));
                    }
                }
                _ => rest.push(it),
            }
        }
        for it in rest {
            if !self.occupied(&taken, it.pos) {
                taken.push(it.pos);
                continue;
            }
            let to = self.free_spot(&taken);
            taken.push(to);
            moves.push((it, to));
        }
        for (it, to) in &moves {
            self.view.move_item(it.index, *to);
        }
        if !moves.is_empty() {
            self.view.save_state();
        }
        moves.len() as i32
    }
    /// True when every shelved icon found at the last sync is hidden right now (cheap: list-view messages only).
    pub fn all_hidden(&self) -> bool {
        self.view.attached()
            && self.view.positions().iter().filter(|p| DesktopView::is_parked(**p)).count() as i32 >= self.last_parked.get()
    }
    /// Shows one icon again: at `list_view_pos` if given (a drop point), else where it was.
    pub fn unhide(&self, name: &str, list_view_pos: Option<Pt>) {
        let items = self.view.items();
        let Some(it) = items.iter().find(|i| eq_ignore_case(&i.name, name)) else {
            let removed = self.layout.borrow_mut().home.remove(name).is_some();
            if removed {
                self.homes_changed.fire();
            }
            return;
        };
        let taken: Vec<Pt> = items.iter().filter(|i| !DesktopView::is_parked(i.pos)).map(|i| i.pos).collect();
        let to = match list_view_pos {
            Some(p) => p,
            None => self.home_or_free(name, &taken),
        };
        self.view.move_item(it.index, to);
        self.view.save_state();
        self.layout.borrow_mut().home.remove(name);
        self.last_parked.set((self.last_parked.get() - 1).max(0));
        self.homes_changed.fire();
    }
    /// Puts every parked icon back (Shelves is exiting, or the user asked to restore the desktop).
    pub fn restore_all(&self) {
        if !self.view.attached() {
            return;
        }
        let items = self.view.items();
        let mut taken: Vec<Pt> = items.iter().filter(|i| !DesktopView::is_parked(i.pos)).map(|i| i.pos).collect();
        for it in items.iter().filter(|i| DesktopView::is_parked(i.pos)) {
            // A home that another icon now sits in (even a few pixels off it) is not free: putting the icon there
            // would stack two icons, and Windows' grid would then push the visible one aside.
            let to = self.home_or_free(&it.name, &taken);
            self.view.move_item(it.index, to);
            taken.push(to);
        }
        self.view.save_state();
        self.last_parked.set(0);
    }
    /// Snaps every visible icon to the desktop grid, as Windows' "Align icons to grid" does: icons already on a cell
    /// keep it, the others go to the nearest free cell on their monitor. Returns how many moved.
    pub fn snap_visible(&self) -> i32 {
        if !self.view.attached() || self.paused.get() {
            return 0;
        }
        let sp = self.view.spacing();
        let o = self.view.origin();
        let w = sp.width.max(1);
        let h = sp.height.max(1);
        // Shelved icons Explorer has pulled on screen for a moment do not count: they are about to be hidden again,
        // and taking their cells would throw dropped icons far away.
        let items = self.view.items();
        let visible = self.desktop_icons(&items);
        let mut taken: HashSet<Pt> = HashSet::new();
        let mut loose: Vec<DesktopItem> = Vec::new();
        for it in visible {
            let (c, _) = IconKeeper::nearest_cell(it.pos, o, w, h);
            if c == it.pos && taken.insert(c) {
                continue; // on a cell already
            }
            loose.push(it);
        }
        let mut moved = 0;
        for it in loose {
            let (c, area) = IconKeeper::nearest_cell(it.pos, o, w, h);
            let to = IconKeeper::free_cell_near(c, area, o, w, h, &taken);
            taken.insert(to);
            if to == it.pos {
                continue;
            }
            self.view.move_item(it.index, to);
            moved += 1;
        }
        if moved > 0 {
            self.view.save_state();
        }
        moved
    }
    /// The grid cell nearest a list-view position, on the monitor it is on, and that monitor's work area in screen
    /// coordinates (C# `out Rectangle area`); Explorer's grid starts 11 px in and 2 px down.
    pub fn nearest_cell(p: Pt, origin: Point, w: i32, h: i32) -> (Pt, Rect) {
        let center = Point::new(origin.x + p.x + w / 2, origin.y + p.y + h / 2);
        let area = Screen::from_point(center).working_area;
        (cell_in(p, area, origin, w, h), area)
    }
    /// The free cell closest to `c` on the same monitor (rings outward), or `c` itself if all are taken.
    pub fn free_cell_near(c: Pt, area: Rect, origin: Point, w: i32, h: i32, taken: &HashSet<Pt>) -> Pt {
        if !taken.contains(&c) {
            return c;
        }
        let x0 = area.left() - origin.x + 11;
        let y0 = area.top() - origin.y + 2;
        let cols = ((area.width - 11) / w).max(1);
        let rows = ((area.height - 2) / h).max(1);
        let c0 = (c.x - x0) / w;
        let r0 = (c.y - y0) / h;
        for ring in 1..cols.max(rows) {
            let mut best: Option<Pt> = None;
            let mut best_d = f64::MAX;
            for dc in -ring..=ring {
                for dr in -ring..=ring {
                    if dc.abs().max(dr.abs()) != ring {
                        continue;
                    }
                    let col = c0 + dc;
                    let row = r0 + dr;
                    if col < 0 || row < 0 || col >= cols || row >= rows {
                        continue;
                    }
                    let p = Pt::new(x0 + col * w, y0 + row * h);
                    if taken.contains(&p) {
                        continue;
                    }
                    let d = ((dc * w) as f64).powi(2) + ((dr * h) as f64).powi(2);
                    if d < best_d {
                        best_d = d;
                        best = Some(p);
                    }
                }
            }
            if let Some(found) = best {
                return found;
            }
        }
        c
    }
    /// True when a saved list-view position still lands on a monitor. Monitors come and go (and the list view's origin
    /// moves with the leftmost one), so an old position can point off screen; such icons get a free spot.
    pub(crate) fn on_screen(&self, p: Pt) -> bool {
        let o = self.view.origin();
        let sp = self.view.spacing();
        let r = Rect::new(o.x + p.x, o.y + p.y, sp.width, sp.height);
        Screen::all_screens().iter().any(|s| s.working_area.contains_xy(r.x + r.width / 2, r.y + r.height / 2))
    }
    /// True when an icon in `taken` sits in the same cell as `p`.
    pub(crate) fn occupied(&self, taken: &[Pt], p: Pt) -> bool {
        occupied_in(taken, p, self.view.spacing())
    }
    /// The first grid cell (column by column from the top-left, like Explorer) with no visible icon in it.
    pub(crate) fn free_spot(&self, taken: &[Pt]) -> Pt {
        let sp = self.view.spacing();
        let screen = Screen::primary_screen().working_area;
        let o = self.view.origin();
        free_spot_in(taken, sp, screen, o)
    }
}

/// The names of the items joined with "|" in OrdinalIgnoreCase order (C# `string.Join("|", ..OrderBy(n, OrdinalIgnoreCase))`;
/// a stable sort, so spellings that differ only in case keep their order).
fn sorted_names(items: &[DesktopItem]) -> String {
    let mut names: Vec<(String, &str)> = items.iter().map(|i| (ignore_case_key(&i.name), i.name.as_str())).collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    names.iter().map(|(_, n)| *n).collect::<Vec<_>>().join("|")
}

/// `NearestCell` without the monitor lookup: the cell of `area`'s grid nearest `p` (C# `Math.Round` is banker's).
fn cell_in(p: Pt, area: Rect, origin: Point, w: i32, h: i32) -> Pt {
    let x0 = area.left() - origin.x + 11;
    let y0 = area.top() - origin.y + 2;
    let cols = ((area.width - 11) / w).max(1);
    let rows = ((area.height - 2) / h).max(1);
    let col = (((p.x - x0) as f64 / w as f64).round_ties_even() as i32).clamp(0, cols - 1);
    let row = (((p.y - y0) as f64 / h as f64).round_ties_even() as i32).clamp(0, rows - 1);
    Pt::new(x0 + col * w, y0 + row * h)
}

/// C# `Occupied`: an icon in `taken` sits in the same cell as `p` (closer than half a cell both ways).
fn occupied_in(taken: &[Pt], p: Pt, sp: Size) -> bool {
    taken.iter().any(|t| (t.x - p.x).abs() < sp.width / 2 && (t.y - p.y).abs() < sp.height / 2)
}

/// C# `FreeSpot` with the spacing, the primary work area and the list view's origin given.
fn free_spot_in(taken: &[Pt], sp: Size, screen: Rect, o: Point) -> Pt {
    let x0 = screen.left() - o.x + 11;
    let y0 = screen.top() - o.y + 2;
    let mut x = x0;
    while x + sp.width <= screen.right() - o.x {
        let mut y = y0;
        while y + sp.height <= screen.bottom() - o.y {
            if !occupied_in(taken, Pt::new(x, y), sp) {
                return Pt::new(x, y);
            }
            y += sp.height;
        }
        x += sp.width;
    }
    Pt::new(x0, y0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0, y: 0, width: 1920, height: 1040 };
    const ORIGIN: Point = Point { x: 0, y: 0 };

    #[test]
    fn nearest_cell_rounds_to_the_grid_starting_11_in_and_2_down() {
        // Grid: x = 11 + col * 76, y = 2 + row * 103.
        assert_eq!(cell_in(Pt::new(11, 2), AREA, ORIGIN, 76, 103), Pt::new(11, 2));
        assert_eq!(cell_in(Pt::new(50, 60), AREA, ORIGIN, 76, 103), Pt::new(87, 105));
        assert_eq!(cell_in(Pt::new(48, 53), AREA, ORIGIN, 76, 103), Pt::new(11, 2));
        // Clamped onto the monitor.
        assert_eq!(cell_in(Pt::new(-500, -500), AREA, ORIGIN, 76, 103), Pt::new(11, 2));
        let cols = (1920 - 11) / 76; // 25
        let rows = (1040 - 2) / 103; // 10
        assert_eq!(cell_in(Pt::new(5000, 5000), AREA, ORIGIN, 76, 103), Pt::new(11 + (cols - 1) * 76, 2 + (rows - 1) * 103));
    }

    #[test]
    fn nearest_cell_uses_bankers_rounding_like_math_round() {
        // Exactly half a cell (w = 10): 0.5 rounds to 0, 1.5 rounds to 2.
        let area = Rect::new(0, 0, 211, 202);
        assert_eq!(cell_in(Pt::new(11 + 5, 2), area, ORIGIN, 10, 10), Pt::new(11, 2));
        assert_eq!(cell_in(Pt::new(11 + 15, 2), area, ORIGIN, 10, 10), Pt::new(31, 2));
        assert_eq!(cell_in(Pt::new(11 + 25, 2), area, ORIGIN, 10, 10), Pt::new(31, 2));
    }

    #[test]
    fn nearest_cell_follows_the_list_view_origin_and_second_monitor() {
        // The list view starts at the leftmost monitor (-1920); a second monitor's work area at 0.
        let origin = Point::new(-1920, 0);
        let area = Rect::new(0, 0, 1920, 1040);
        // x0 = 0 - (-1920) + 11 = 1931
        assert_eq!(cell_in(Pt::new(1931 + 80, 2), area, origin, 76, 103), Pt::new(1931 + 76, 2));
    }

    #[test]
    fn free_cell_near_returns_the_cell_itself_when_free() {
        let taken = HashSet::new();
        assert_eq!(IconKeeper::free_cell_near(Pt::new(87, 105), AREA, ORIGIN, 76, 103, &taken), Pt::new(87, 105));
    }

    #[test]
    fn free_cell_near_prefers_the_closest_ring_cell() {
        let c = Pt::new(11 + 2 * 76, 2 + 2 * 103);
        let mut taken: HashSet<Pt> = [c].into_iter().collect();
        // Horizontal neighbours are closer (76) than vertical ones (103): the first found at that distance wins
        // (dc = -1, dr = 0).
        assert_eq!(IconKeeper::free_cell_near(c, AREA, ORIGIN, 76, 103, &taken), Pt::new(11 + 76, 2 + 2 * 103));
        taken.insert(Pt::new(11 + 76, 2 + 2 * 103));
        assert_eq!(IconKeeper::free_cell_near(c, AREA, ORIGIN, 76, 103, &taken), Pt::new(11 + 3 * 76, 2 + 2 * 103));
        taken.insert(Pt::new(11 + 3 * 76, 2 + 2 * 103));
        assert_eq!(IconKeeper::free_cell_near(c, AREA, ORIGIN, 76, 103, &taken), Pt::new(11 + 2 * 76, 2 + 103));
    }

    #[test]
    fn free_cell_near_stays_on_the_monitor_and_gives_up_when_full() {
        // A 2 x 1 grid, both taken: the cell itself comes back.
        let area = Rect::new(0, 0, 11 + 2 * 76, 2 + 103);
        let a = Pt::new(11, 2);
        let b = Pt::new(87, 2);
        let taken: HashSet<Pt> = [a, b].into_iter().collect();
        assert_eq!(IconKeeper::free_cell_near(a, area, ORIGIN, 76, 103, &taken), a);
        let only_a: HashSet<Pt> = [a].into_iter().collect();
        assert_eq!(IconKeeper::free_cell_near(a, area, ORIGIN, 76, 103, &only_a), b);
    }

    #[test]
    fn occupied_means_closer_than_half_a_cell() {
        let sp = Size::new(76, 103);
        let taken = [Pt::new(100, 100)];
        assert!(occupied_in(&taken, Pt::new(137, 150), sp));
        assert!(!occupied_in(&taken, Pt::new(137, 151), sp));
        assert!(!occupied_in(&taken, Pt::new(138, 100), sp));
        assert!(!occupied_in(&taken, Pt::new(100, 152), sp));
    }

    #[test]
    fn free_spot_goes_column_by_column_from_the_top_left() {
        let sp = Size::new(76, 103);
        let screen = Rect::new(0, 0, 1920, 1040);
        assert_eq!(free_spot_in(&[], sp, screen, ORIGIN), Pt::new(11, 2));
        let taken = [Pt::new(11, 2), Pt::new(12, 106)];
        assert_eq!(free_spot_in(&taken, sp, screen, ORIGIN), Pt::new(11, 2 + 2 * 103));
        // Everything taken: the first cell.
        let tiny = Rect::new(0, 0, 11 + 76, 2 + 103);
        assert_eq!(free_spot_in(&[Pt::new(11, 2)], sp, tiny, ORIGIN), Pt::new(11, 2));
    }

    #[test]
    fn sorted_names_ignore_case_and_keep_ties_stable() {
        let item = |n: &str| DesktopItem { name: n.to_owned(), index: 0, pos: Pt::new(0, 0) };
        let items = [item("b.txt"), item("A.txt"), item("a.TXT"), item("C")];
        assert_eq!(sorted_names(&items), "A.txt|a.TXT|b.txt|C");
    }
}
