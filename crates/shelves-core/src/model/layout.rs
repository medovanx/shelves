use std::io;
use std::path::Path;

use serde::Serialize;
use serde::de::{IgnoredAny, MapAccess};

use super::json::{Json, enum_from_json, enum_to_json, field};
use crate::compat::{CiMap, eq_ignore_case};
use crate::geometry::{Edge, RelBox};

/// The size of the icons in a shelf. (C#'s `default(IconSize)` is `Small`; new shelves and the settings
/// start at `Medium`.)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum IconSize {
    /// Small icons.
    #[default]
    Small = 0,
    /// Medium icons.
    Medium = 1,
    /// Large icons.
    Large = 2,
}

impl IconSize {
    /// Every value, in numeric order.
    pub const ALL: [IconSize; 3] = [IconSize::Small, IconSize::Medium, IconSize::Large];
    /// The JSON names, in the same order.
    pub const NAMES: [&'static str; 3] = ["Small", "Medium", "Large"];
}

/// How a shelf sorts its icons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum SortBy {
    /// The user's own order.
    #[default]
    None = 0,
    /// By name.
    Name = 1,
    /// By type.
    Type = 2,
    /// By date.
    Date = 3,
}

impl SortBy {
    /// Every value, in numeric order.
    pub const ALL: [SortBy; 4] = [SortBy::None, SortBy::Name, SortBy::Type, SortBy::Date];
    /// The JSON names, in the same order.
    pub const NAMES: [&'static str; 4] = ["None", "Name", "Type", "Date"];
}

enum_to_json!(IconSize);
enum_from_json!(IconSize);
enum_to_json!(SortBy);
enum_from_json!(SortBy);

/// An integer point (an icon position in Explorer's desktop list view). In JSON `{"X": .., "Y": ..}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Pt {
    /// X.
    pub x: i32,
    /// Y.
    pub y: i32,
}

impl Pt {
    /// `new Pt(x, y)`.
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// One tab of a shelf: its own desktop icons, or a folder shown live.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ShelfTab {
    /// The tab's title.
    pub title: String,
    /// Shell parsing names of the desktop items in this tab, in display order.
    pub items: Vec<String>,
    /// A folder shown live instead of desktop items, or `None`.
    pub portal: Option<String>,
}

/// One shelf as saved. A shelf has at least one tab; the tab strip shows once there are two.
///
/// Ownership: in C# the windows held references to the `ShelfModel` objects inside the `Layout`. Here the
/// [`Layout`] owns its shelves outright (`Vec<ShelfModel>`); the app keeps a shelf's [`id`](Self::id) (or its
/// index) and looks it up with [`Layout::index_of_id`] / [`Layout::shelf_by_id_mut`]. Methods that returned a
/// shelf or tab object in C# return its index here.
///
/// The C# `Current`, `Items` and `Portal` getters repaired the shelf (added a tab when there was none and
/// clamped [`active`](Self::active)); [`current`](Self::current), [`items`](Self::items) and
/// [`portal`](Self::portal) do the same and need `&mut self`. The `*_ref` variants read without repairing.
/// C#'s `Clone()` is [`Clone::clone`] (a deep copy with the same id).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ShelfModel {
    /// A unique id: a new GUID as 32 lower-case hex digits.
    pub id: String,
    /// The shelf's title.
    pub title: String,
    /// The monitor's device name, such as `\\.\DISPLAY2`. Kept even while that monitor is unplugged.
    pub monitor: String,
    /// The open shelf as fractions of that monitor's work area.
    pub rel: RelBox,
    /// The edge it is docked to.
    pub edge: Edge,
    /// Rolled up.
    pub rolled: bool,
    /// Pinned open: never rolls up.
    pub pinned: bool,
    /// Its icon size.
    pub icon_size: IconSize,
    /// Its sort order.
    pub sort: SortBy,
    /// Its tabs (at least one once migrated).
    pub tabs: Vec<ShelfTab>,
    /// The tab shown now (may be out of range until repaired; see the type's docs).
    pub active: i32,
    /// This shelf's own colour (`"#RRGGBB"`), or `None` to use the setting for all shelves.
    pub tint: Option<String>,
    /// This shelf's own opacity (0 to 100), or `None` to use the setting for all shelves.
    pub opacity: Option<i32>,
}

/// `Guid.NewGuid().ToString("N")`.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

impl Default for ShelfModel {
    /// A new shelf: a fresh id, medium icons, one empty tab.
    fn default() -> Self {
        Self {
            id: new_id(),
            title: String::new(),
            monitor: String::new(),
            rel: RelBox::default(),
            edge: Edge::None,
            rolled: false,
            pinned: false,
            icon_size: IconSize::Medium,
            sort: SortBy::None,
            tabs: vec![ShelfTab::default()],
            active: 0,
            tint: None,
            opacity: None,
        }
    }
}

impl ShelfModel {
    /// A new shelf (same as [`Default::default`]).
    pub fn new() -> Self {
        Self::default()
    }

    /// The index of the tab shown now, clamped into range, or `None` when there are no tabs (no repair).
    pub fn current_index(&self) -> Option<usize> {
        if self.tabs.is_empty() {
            return None;
        }
        Some(self.active.clamp(0, self.tabs.len() as i32 - 1) as usize)
    }

    /// The tab shown now (made valid if the index is out of range): adds a tab when there is none and
    /// clamps [`active`](Self::active), as C#'s `Current` getter did.
    pub fn current(&mut self) -> &mut ShelfTab {
        if self.tabs.is_empty() {
            self.tabs.push(ShelfTab::default());
        }
        self.active = self.active.clamp(0, self.tabs.len() as i32 - 1);
        &mut self.tabs[self.active as usize]
    }

    /// The tab shown now, without repairing anything; `None` only when there are no tabs.
    pub fn current_ref(&self) -> Option<&ShelfTab> {
        self.current_index().map(|i| &self.tabs[i])
    }

    /// The shown tab's desktop items (repairs like [`current`](Self::current)).
    pub fn items(&mut self) -> &mut Vec<String> {
        &mut self.current().items
    }

    /// The shown tab's desktop items, without repairing (empty when there are no tabs).
    pub fn items_ref(&self) -> &[String] {
        self.current_ref().map_or(&[], |t| t.items.as_slice())
    }

    /// Replaces the shown tab's desktop items.
    pub fn set_items(&mut self, items: Vec<String>) {
        self.current().items = items;
    }

    /// The shown tab's folder, or `None` (repairs like [`current`](Self::current)).
    pub fn portal(&mut self) -> &mut Option<String> {
        &mut self.current().portal
    }

    /// The shown tab's folder, without repairing.
    pub fn portal_ref(&self) -> Option<&str> {
        self.current_ref().and_then(|t| t.portal.as_deref())
    }

    /// Sets the shown tab's folder.
    pub fn set_portal(&mut self, portal: Option<String>) {
        self.current().portal = portal;
    }

    /// Desktop items in every tab (portal tabs hold none).
    pub fn all_items(&self) -> impl Iterator<Item = &str> {
        self.tabs.iter().filter(|t| t.portal.is_none()).flat_map(|t| t.items.iter().map(String::as_str))
    }

    /// The index of the tab that holds a desktop item (any case), or `None`. Portal tabs hold none.
    pub fn tab_of(&self, item: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.portal.is_none() && t.items.iter().any(|i| eq_ignore_case(i, item)))
    }

    /// The first tab, added if there is none (where old layouts' shelf-level items and folder go).
    fn first_tab(&mut self) -> &mut ShelfTab {
        if self.tabs.is_empty() {
            self.tabs.push(ShelfTab::default());
        }
        &mut self.tabs[0]
    }
}

/// Every shelf, plus where each shelved icon sat on the desktop before it was shelved.
///
/// C#'s `Clone()` is [`Clone::clone`]: a deep copy whose maps lose the gaps left by removals, as in C#.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Layout {
    /// The file format version ([`Layout::CURRENT_VERSION`] once migrated).
    pub version: i32,
    /// The shelves, in order.
    pub shelves: Vec<ShelfModel>,
    /// Parsing name to the icon's desktop position before Shelves hid it, used to put it back.
    pub home: CiMap<Pt>,
    /// Parsing name to where each icon left on the desktop sits. Explorer keeps these too, but it saves them in
    /// grid cells and squeezes the hidden icons into the free ones, so after a restart it shuffles the desktop;
    /// Shelves puts them back from here.
    pub desk: CiMap<Pt>,
}

impl Default for Layout {
    fn default() -> Self {
        Self { version: Self::CURRENT_VERSION, shelves: Vec::new(), home: CiMap::new(), desk: CiMap::new() }
    }
}

impl Layout {
    /// The current file format version.
    pub const CURRENT_VERSION: i32 = 1;

    /// An empty layout.
    pub fn new() -> Self {
        Self::default()
    }

    /// The index of the shelf that holds a desktop item (any case, any tab but portals), or `None`.
    /// (C# returned the shelf itself.)
    pub fn shelf_of(&self, item: &str) -> Option<usize> {
        self.shelves.iter().position(|s| s.tab_of(item).is_some())
    }

    /// Every shelved desktop item, shelf by shelf and tab by tab.
    pub fn all_shelved(&self) -> impl Iterator<Item = &str> {
        self.shelves.iter().flat_map(ShelfModel::all_items)
    }

    /// The index of the shelf with this id (exact match), or `None`.
    pub fn index_of_id(&self, id: &str) -> Option<usize> {
        self.shelves.iter().position(|s| s.id == id)
    }

    /// The shelf with this id.
    pub fn shelf_by_id(&self, id: &str) -> Option<&ShelfModel> {
        self.shelves.iter().find(|s| s.id == id)
    }

    /// The shelf with this id, mutably.
    pub fn shelf_by_id_mut(&mut self, id: &str) -> Option<&mut ShelfModel> {
        self.shelves.iter_mut().find(|s| s.id == id)
    }

    /// Gives a new id to every shelf whose id is empty or already taken by an earlier shelf (a hand-edited or
    /// copied file). The app finds a shelf's model by id, so two shelves must never share one; C# tied each window
    /// to its own model object and never needed this. Returns whether any id changed.
    pub fn make_ids_unique(&mut self) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut changed = false;
        for s in &mut self.shelves {
            while s.id.is_empty() || !seen.insert(s.id.clone()) {
                s.id = new_id();
                changed = true;
            }
        }
        changed
    }

    /// Takes an item out of whichever shelf (and tab) has it: every spelling of it in the first tab that
    /// holds it. Returns that shelf's index, or `None`.
    pub fn unshelve(&mut self, item: &str) -> Option<usize> {
        let s = self.shelf_of(item)?;
        let shelf = &mut self.shelves[s];
        if let Some(t) = shelf.tab_of(item) {
            shelf.tabs[t].items.retain(|i| !eq_ignore_case(i, item));
        }
        Some(s)
    }

    /// Puts an item in shelf `target`'s tab `tab` (its shown tab when `None` or out of range), at `index`
    /// or the end (when `None` or past the end), out of any other shelf or tab.
    /// (C# used -1 for "none" in both.) Panics when `target` is not a shelf index.
    pub fn shelve(&mut self, item: &str, target: usize, index: Option<usize>, tab: Option<usize>) {
        self.unshelve(item);
        let shelf = &mut self.shelves[target];
        let t = match tab {
            Some(t) if t < shelf.tabs.len() => &mut shelf.tabs[t],
            _ => shelf.current(),
        };
        match index {
            Some(i) if i <= t.items.len() => t.items.insert(i, item.to_owned()),
            _ => t.items.push(item.to_owned()),
        }
    }

    /// A file was renamed on the desktop: follow it (in every non-portal tab, any case, and in
    /// [`home`](Self::home); not in [`desk`](Self::desk), as in C#). True when a shelf held it.
    pub fn rename(&mut self, from: &str, to: &str) -> bool {
        let mut hit = false;
        for t in self.shelves.iter_mut().flat_map(|s| s.tabs.iter_mut()).filter(|t| t.portal.is_none()) {
            for i in t.items.iter_mut() {
                if eq_ignore_case(i, from) {
                    *i = to.to_owned();
                    hit = true;
                }
            }
        }
        if let Some(p) = self.home.remove(from) {
            self.home.insert(to, p);
        }
        hit
    }
}

/// Loads and saves `layout.json` (a C# static class).
pub struct LayoutStore;

impl LayoutStore {
    /// Loads the layout, upgrading older versions and giving every shelf its own id. A missing or broken file gives
    /// an empty layout.
    pub fn load(path: &Path) -> Layout {
        let mut l = Self::migrate(Json::read::<Layout>(path).unwrap_or_default());
        l.make_ids_unique();
        l
    }

    /// Repairs and upgrades a layout: every shelf gets at least one tab, a valid
    /// [`active`](ShelfModel::active) tab and non-null strings; the version becomes current.
    pub fn migrate(mut l: Layout) -> Layout {
        // Version 1 is the first. Later versions upgrade here, one step at a time.
        l.home.compact();
        l.desk.compact();
        for s in &mut l.shelves {
            if s.tabs.is_empty() {
                s.tabs.push(ShelfTab::default());
            }
            s.active = s.active.clamp(0, s.tabs.len() as i32 - 1);
        }
        l.version = Layout::CURRENT_VERSION;
        l
    }

    /// Writes the layout (see [`Json::write`]).
    pub fn save(path: &Path, l: &Layout) -> io::Result<()> {
        Json::write(path, l)
    }
}

// ---- Reading, as System.Text.Json did (see `Json`). ----

/// A list of strings where `null` is an empty list and `null` entries are dropped.
fn strings<'de, A: MapAccess<'de>>(map: &mut A) -> Result<Vec<String>, A::Error> {
    Ok(map.next_value::<Option<Vec<Option<String>>>>()?.map(|v| v.into_iter().flatten().collect()).unwrap_or_default())
}

/// A string where `null` is `""`.
fn string<'de, A: MapAccess<'de>>(map: &mut A) -> Result<String, A::Error> {
    Ok(map.next_value::<Option<String>>()?.unwrap_or_default())
}

macro_rules! object_visitor {
    ($t:ty, $name:literal, |$map:ident, $key:ident, $v:ident| $body:block) => {
        impl<'de> serde::Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> serde::de::Visitor<'de> for V {
                    type Value = $t;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str($name)
                    }
                    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut $map: A) -> Result<$t, A::Error> {
                        let mut $v = <$t>::default();
                        while let Some($key) = $map.next_key::<String>()? {
                            $body
                        }
                        Ok($v)
                    }
                }
                d.deserialize_map(V)
            }
        }
    };
}
pub(crate) use object_visitor;

object_visitor!(Pt, "a Pt object", |map, key, p| {
    match field(&key, &["X", "Y"]) {
        Some(0) => p.x = map.next_value()?,
        Some(1) => p.y = map.next_value()?,
        _ => {
            map.next_value::<IgnoredAny>()?;
        }
    }
});

object_visitor!(ShelfTab, "a ShelfTab object", |map, key, t| {
    match field(&key, &["Title", "Items", "Portal"]) {
        Some(0) => t.title = string(&mut map)?,
        Some(1) => t.items = strings(&mut map)?,
        Some(2) => t.portal = map.next_value()?,
        _ => {
            map.next_value::<IgnoredAny>()?;
        }
    }
});

const SHELF_FIELDS: [&str; 15] = [
    "Id", "Title", "Monitor", "Rel", "Edge", "Rolled", "Pinned", "IconSize", "Sort", "Tabs", "Active", "Tint", "Opacity",
    // Layouts saved before tabs had the items and folder on the shelf itself: they go to its first tab.
    "Items", "Portal",
];

object_visitor!(ShelfModel, "a ShelfModel object", |map, key, s| {
    match field(&key, &SHELF_FIELDS) {
        // C# kept a null id as null; it reads as "" here.
        Some(0) => s.id = string(&mut map)?,
        Some(1) => s.title = string(&mut map)?,
        Some(2) => s.monitor = string(&mut map)?,
        Some(3) => s.rel = map.next_value()?,
        Some(4) => s.edge = map.next_value()?,
        Some(5) => s.rolled = map.next_value()?,
        Some(6) => s.pinned = map.next_value()?,
        Some(7) => s.icon_size = map.next_value()?,
        Some(8) => s.sort = map.next_value()?,
        Some(9) => {
            s.tabs = map.next_value::<Option<Vec<Option<ShelfTab>>>>()?.map(|v| v.into_iter().flatten().collect()).unwrap_or_default()
        }
        Some(10) => s.active = map.next_value()?,
        Some(11) => s.tint = map.next_value()?,
        Some(12) => s.opacity = map.next_value()?,
        Some(13) => {
            if let Some(items) = map.next_value::<Option<Vec<Option<String>>>>()? {
                s.first_tab().items = items.into_iter().flatten().collect();
            }
        }
        Some(14) => {
            if let Some(p) = map.next_value::<Option<String>>()? {
                s.first_tab().portal = Some(p);
            }
        }
        _ => {
            map.next_value::<IgnoredAny>()?;
        }
    }
});

object_visitor!(Layout, "a Layout object", |map, key, l| {
    match field(&key, &["Version", "Shelves", "Home", "Desk"]) {
        Some(0) => l.version = map.next_value()?,
        // A null shelf crashed the C# migration; it is skipped here.
        Some(1) => {
            l.shelves = map.next_value::<Option<Vec<Option<ShelfModel>>>>()?.map(|v| v.into_iter().flatten().collect()).unwrap_or_default()
        }
        Some(2) => l.home = map.next_value::<Option<CiMap<Pt>>>()?.unwrap_or_default(),
        Some(3) => l.desk = map.next_value::<Option<CiMap<Pt>>>()?.unwrap_or_default(),
        _ => {
            map.next_value::<IgnoredAny>()?;
        }
    }
});
