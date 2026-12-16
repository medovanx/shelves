//! The shelf's icons (desktop items or a portal folder's files), their grid, selection,
//! keys and scrolling.

use crate::common::{CiSet, DateTime, ci_set};
use crate::desktop::{ItemGroup, ShellOps};
use crate::forms::{KeyEventArgs, Keys, MouseEventArgs, Timer, modifier_keys};
use crate::gfx::{Point, Rect};
use crate::localization::L;
use crate::sys::{FolderWatcher, FsEvent};
use crate::ui::shelf::shelf_item::{IconCache, ShelfItem};
use crate::ui::shelf::shelf_window::ShelfWindow;
use shelves_core::compat::text::ignore_case_key;
use shelves_core::compat::{CiMap, DateTimeKind};
use shelves_core::model::{IconSize, SortBy};
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use windows::core::HSTRING;

/// A shelf window's items state (the window embeds it as `items`).
pub struct ItemsState {
    pub(crate) items: RefCell<Vec<ShelfItem>>,
    pub(crate) selected: RefCell<CiSet>,
    /// The item under the mouse, by name (C# held the object).
    pub(crate) hover_item: RefCell<Option<String>>,
    pub(crate) scroll: Cell<i32>,
    pub(crate) anchor: RefCell<Option<String>>,
    pub(crate) watcher: RefCell<Option<FolderWatcher>>,
    /// The folder `watcher` watches (C# `watcher.Path`).
    pub(crate) watched: RefCell<Option<String>>,
    /// 300 ms debounce for portal folder changes.
    pub(crate) portal_timer: Timer,
}

impl ItemsState {
    pub fn new() -> ItemsState {
        ItemsState {
            items: RefCell::new(Vec::new()),
            selected: RefCell::new(CiSet::new()),
            hover_item: RefCell::new(None),
            scroll: Cell::new(0),
            anchor: RefCell::new(None),
            watcher: RefCell::new(None),
            watched: RefCell::new(None),
            portal_timer: Timer::new(300),
        }
    }
}

impl Default for ItemsState {
    fn default() -> Self {
        ItemsState::new()
    }
}

/// C# `Model.Portal` of the shown tab.
pub(crate) fn portal_of(w: &ShelfWindow) -> Option<String> {
    w.with_model(|m| m.portal_ref().map(String::from))
}

/// C# `Model.Items` of the shown tab (a copy).
pub(crate) fn items_of(w: &ShelfWindow) -> Vec<String> {
    w.with_model(|m| m.items_ref().to_vec())
}

impl ShelfWindow {
    /// Icon pixels for the shelf's icon size (32/48/64 x scale).
    pub(crate) fn icon_px(&self) -> i32 {
        let base = match self.with_model(|m| m.icon_size) {
            IconSize::Small => 32.0,
            IconSize::Large => 64.0,
            _ => 48.0,
        };
        (base * self.s()) as i32
    }
    pub(crate) fn cell_w(&self) -> i32 {
        let base = match self.with_model(|m| m.icon_size) {
            IconSize::Small => 76.0,
            IconSize::Large => 108.0,
            _ => 90.0,
        };
        (base * self.s()) as i32
    }
    pub(crate) fn label_h(&self) -> i32 {
        let lines = self.app().settings.borrow().label_lines;
        (16.0 * self.s() * lines as f32) as i32
    }
    pub(crate) fn cell_h(&self) -> i32 {
        self.icon_px() + (14.0 * self.s()) as i32 + self.label_h()
    }
    /// C# `ItemNames`: the names shown now.
    pub fn item_names(&self) -> Vec<String> {
        self.items.items.borrow().iter().map(|i| i.name.clone()).collect()
    }
    /// Reads the shelf's items: its desktop icons that exist, or the portal folder's files.
    pub fn load_items(&self) {
        let mut old: CiMap<ShelfItem> = CiMap::new();
        for it in self.items.items.take() {
            let name = it.name.clone();
            old.try_add(name, it);
        }
        let names: Vec<String> = match portal_of(self) {
            Some(dir) => {
                self.watch_portal(&dir);
                if dir_exists(&dir) { ShelfWindow::safe_list(&dir) } else { Vec::new() }
            }
            None => {
                let last = self.app().keeper.last();
                let present: CiSet = ci_set(last.iter().map(|i| i.name.clone()));
                items_of(self).into_iter().filter(|n| present.contains_key(n)).collect()
            }
        };
        let mut list = Vec::with_capacity(names.len());
        for n in &names {
            match old.get(n) {
                Some(it) => list.push(it.clone()),
                None => list.push(ShelfItem::new(n, &IconCache::label(n))),
            }
        }
        *self.items.items.borrow_mut() = list;
        self.sort();
        let shown: CiSet = ci_set(self.item_names());
        {
            let mut sel = self.items.selected.borrow_mut();
            let gone: Vec<String> = sel.keys().filter(|k| !shown.contains_key(k)).map(String::from).collect();
            for k in gone {
                sel.remove(&k);
            }
        }
        self.layout_items();
        if self.base.is_handle_created() {
            self.apply();
        }
    }
    /// A folder's entries (hidden and system files left out), or none when unreadable: folders first, then by name.
    pub(crate) fn safe_list(dir: &str) -> Vec<String> {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        const DIRECTORY: u32 = 0x10;
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut found: Vec<(bool, String, String)> = Vec::new();
        for e in rd {
            // C# enumerated lazily inside ToList: an error part way gives no list at all.
            let Ok(e) = e else { return Vec::new() };
            let Ok(md) = e.metadata() else { return Vec::new() };
            let attrs = md.file_attributes();
            if attrs & (HIDDEN | SYSTEM) != 0 {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let full = e.path().to_string_lossy().into_owned();
            found.push((attrs & DIRECTORY == 0, name, full));
        }
        // OrderBy(f is FileInfo).ThenBy(f.Name, CurrentCultureIgnoreCase): stable.
        found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| compare_culture_ignore_case(&a.1, &b.1)));
        found.into_iter().map(|f| f.2).collect()
    }
    /// Watches the portal folder (changes reload after 300 ms).
    pub(crate) fn watch_portal(&self, dir: &str) {
        // C# `watcher?.Path == dir`: only while a watcher is alive (the window's teardown drops it without clearing
        // `watched`).
        let same = self.items.watched.borrow().as_deref() == Some(dir) && self.items.watcher.borrow().is_some();
        if same {
            return;
        }
        let old = self.items.watcher.take();
        self.items.watched.replace(None);
        drop(old);
        if !dir_exists(dir) {
            return;
        }
        let me = self.me.clone();
        let w = FolderWatcher::new(std::path::Path::new(dir), move |ev| {
            let Some(me) = me.upgrade() else { return };
            let changed = match &ev {
                FsEvent::Created(p) | FsEvent::Deleted(p) | FsEvent::Changed(p) => p.as_str(),
                FsEvent::Renamed { old, .. } => old.as_str(),
            };
            IconCache::forget(Some(changed));
            me.items.portal_timer.stop();
            me.items.portal_timer.start();
        });
        if w.is_some() {
            *self.items.watched.borrow_mut() = Some(dir.to_string());
        }
        *self.items.watcher.borrow_mut() = w;
    }
    pub(crate) fn portal_tick(&self) {
        self.items.portal_timer.stop();
        self.load_items();
    }
    /// Orders the items by the shelf's sort (stable, as LINQ's OrderBy/ThenBy).
    pub(crate) fn sort(&self) {
        let sort = self.with_model(|m| m.sort);
        if sort == SortBy::None {
            return;
        }
        // Taken out while sorting: the keys come from the file system and the locale's collation.
        let mut items = self.items.items.take();
        match sort {
            SortBy::Name => items.sort_by(|a, b| compare_culture_ignore_case(&a.label, &b.label)),
            SortBy::Type => {
                let mut keyed: Vec<(String, ShelfItem)> = items.into_iter().map(|i| (ShelfWindow::type_key(&i.name), i)).collect();
                keyed.sort_by(|a, b| {
                    compare_ordinal_ignore_case(&a.0, &b.0).then_with(|| compare_culture_ignore_case(&a.1.label, &b.1.label))
                });
                items = keyed.into_iter().map(|k| k.1).collect();
            }
            SortBy::Date => {
                let mut keyed: Vec<(DateTime, ShelfItem)> = items.into_iter().map(|i| (ShelfWindow::modified(&i.name), i)).collect();
                // Newest first.
                keyed.sort_by_key(|k| std::cmp::Reverse(k.0));
                items = keyed.into_iter().map(|k| k.1).collect();
            }
            SortBy::None => {}
        }
        *self.items.items.borrow_mut() = items;
    }
    /// "0" for shell items, "1" for folders, "2" + extension for files.
    // Folders and virtual items first, then by extension.
    pub(crate) fn type_key(n: &str) -> String {
        if n.starts_with("::") {
            "0".to_string()
        } else if dir_exists(n) {
            "1".to_string()
        } else {
            format!("2{}", get_extension(n))
        }
    }
    /// Last write time (UTC), or MinValue (C# `File.GetLastWriteTimeUtc` in a try/catch).
    pub(crate) fn modified(n: &str) -> DateTime {
        // 0001-01-01 to 1601-01-01 in ticks.
        const FILE_TIME_EPOCH: i64 = 504_911_232_000_000_000;
        let at = |ft: i64| {
            FILE_TIME_EPOCH.checked_add(ft).and_then(|t| DateTime::from_ticks(t, DateTimeKind::Utc)).unwrap_or(DateTime::MIN_VALUE)
        };
        match file_info(n) {
            Ok((_, written)) => at(written),
            // .NET: a missing path (or a drive with no disc) reads as 1601-01-01; any other error threw.
            Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_NOT_READY) => at(0),
            Err(_) => DateTime::MIN_VALUE,
        }
    }
    /// Places icons in a grid that fills the shelf's width.
    pub(crate) fn layout_items(&self) {
        let c = self.content_rect();
        let (cw, ch) = (self.cell_w(), self.cell_h());
        {
            let mut items = self.items.items.borrow_mut();
            let cells = grid_cells(c, cw, ch, items.len(), L::ar());
            for (it, cell) in items.iter_mut().zip(cells) {
                it.cell = cell;
            }
        }
        let max = (self.content_height() - c.height).max(0);
        self.items.scroll.set(self.items.scroll.get().clamp(0, max));
    }
    pub(crate) fn content_height(&self) -> i32 {
        let bottom = self.items.items.borrow().iter().map(|i| i.cell.bottom()).max();
        match bottom {
            None => 0,
            Some(b) => b - self.content_rect().y,
        }
    }
    /// A window point in the open shelf's coordinates (content stays put while the window rolls).
    pub(crate) fn to_open(&self, p: Point) -> Point {
        let shift = self.content_shift(self.target());
        Point::new(p.x - shift.x, p.y - shift.y)
    }
    /// The item under a window point.
    pub(crate) fn item_at(&self, window: Point) -> Option<ShelfItem> {
        if !self.is_open() && !self.peeking.get() {
            return None;
        }
        let mut p = self.to_open(window);
        if !self.content_rect().contains(p) {
            return None;
        }
        p.y += self.items.scroll.get();
        let inset = (4.0 * self.s()) as i32;
        self.items.items.borrow().iter().find(|i| i.cell.inflate(-inset, 0).contains(p)).cloned()
    }
    pub(crate) fn selected_names(&self) -> Vec<String> {
        let sel = self.items.selected.borrow();
        self.items.items.borrow().iter().filter(|i| sel.contains_key(&i.name)).map(|i| i.name.clone()).collect()
    }
    /// The selected items as the shell needs them: from the desktop's own folder, or the portal's.
    pub(crate) fn group(&self, names: &[String]) -> Option<ItemGroup> {
        if portal_of(self).is_none() {
            let view = self.app().view.clone();
            ItemGroup::from_desktop(&view, names)
        } else {
            ItemGroup::from_paths(names)
        }
    }
    pub(crate) fn open_item(&self, it: &ShelfItem) {
        ShellOps::open(self.base.handle(), &it.name);
    }
    /// The shell's context menu for the selection.
    pub(crate) fn shell_menu(&self, screen: Point) {
        let names = self.selected_names();
        if names.is_empty() {
            return;
        }
        let Some(group) = self.group(&names) else { return };
        self.input.menu_open.set(true);
        {
            // C# `try { .. } finally { menuOpen = false; }`: the rename starts while the flag is still up.
            let _open = ResetOnDrop(&self.input.menu_open);
            let verb = ShellOps::context_menu(self.base.handle(), &group, screen, modifier_keys().has(Keys::Shift));
            if verb.as_deref() == Some("rename") && names.len() == 1 {
                let it = self.items.items.borrow().iter().find(|i| i.name == names[0]).cloned();
                if let Some(it) = it {
                    self.begin_rename(&it);
                }
            }
        }
        self.app().keeper.check();
    }
    pub(crate) fn delete_selected(&self) {
        let names = self.selected_names();
        if names.is_empty() {
            return;
        }
        if let Some(group) = self.group(&names) {
            ShellOps::invoke(self.base.handle(), &group, "delete", false);
        }
    }
    /// C# `OnKeyDown`: Enter, F2, Delete, Ctrl+Shift+C, Ctrl+A, Escape, the menu key.
    pub(crate) fn key_down(&self, e: &KeyEventArgs) {
        if self.menu.rename_box.borrow().is_some() {
            return;
        }
        let key = e.key_code();
        if key == Keys::Enter {
            let first: Vec<ShelfItem> = {
                let sel = self.items.selected.borrow();
                self.items.items.borrow().iter().filter(|i| sel.contains_key(&i.name)).take(15).cloned().collect()
            };
            for it in &first {
                self.open_item(it);
            }
        } else if key == Keys::F2 {
            let count = self.items.selected.borrow().len();
            if count == 1 {
                if let Some(it) = self.first_selected() {
                    self.begin_rename(&it);
                }
            } else if count == 0 {
                self.begin_title_rename();
            }
        } else if key == Keys::Delete {
            self.delete_selected();
        } else if key == Keys::C && e.control() && e.shift() {
            let paths = self.selected_names();
            if !paths.is_empty() {
                ShellOps::copy_as_path(&paths);
            }
        } else if key == Keys::A && e.control() {
            let names = self.item_names();
            {
                let mut sel = self.items.selected.borrow_mut();
                for n in names {
                    sel.try_add(n, ());
                }
            }
            self.apply();
        } else if key == Keys::Escape {
            self.items.selected.borrow_mut().clear();
            self.apply();
        } else if key == Keys::Apps
            && !self.items.selected.borrow().is_empty()
            && let Some(it) = self.first_selected()
        {
            let c = it.cell;
            let at = self.base.point_to_screen(Point::new(c.x + c.width / 2, c.y + c.height / 2 - self.items.scroll.get()));
            self.shell_menu(at);
        }
    }
    /// C# `OnMouseWheel`: scrolls the content.
    pub(crate) fn mouse_wheel(&self, e: &MouseEventArgs) {
        // Over the tab strip, the wheel moves between tabs.
        if self.tab_at(e.location()) != -1 || (self.tabs_shown() && self.tab_strip().contains(self.to_open(e.location()))) {
            let (active, count) = self.with_model(|m| (m.active, m.tabs.len() as i32));
            let next = active + if e.delta > 0 { -1 } else { 1 };
            if next >= 0 && next < count {
                self.select_tab(next);
            }
            return;
        }
        let max = (self.content_height() - self.content_rect().height).max(0);
        if max == 0 {
            return;
        }
        let ch = self.cell_h();
        self.items.scroll.set((self.items.scroll.get() - e.delta * ch / 240).clamp(0, max));
        self.apply();
    }
    /// The first item (in shown order) that is selected.
    fn first_selected(&self) -> Option<ShelfItem> {
        let sel = self.items.selected.borrow();
        self.items.items.borrow().iter().find(|i| sel.contains_key(&i.name)).cloned()
    }
}

/// Sets a flag back to false when dropped (C# `try { .. } finally { flag = false; }`).
pub(crate) struct ResetOnDrop<'a>(pub(crate) &'a Cell<bool>);

impl Drop for ResetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_NOT_READY: u32 = 21;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// .NET's `FileSystem.FillAttributeInfo`: the attributes and last write time (FILETIME ticks) of a path, without
/// following links. GetFileAttributesEx first; for an error that does not mean "not there" (access denied, a sharing
/// violation, a file pending delete) FindFirstFile is tried as well. Err holds the first Win32 error.
pub(crate) fn file_info(n: &str) -> Result<(u32, i64), u32> {
    use windows::Win32::Storage::FileSystem::{
        FindClose, FindFirstFileW, GetFileAttributesExW, GetFileExInfoStandard, WIN32_FILE_ATTRIBUTE_DATA, WIN32_FIND_DATAW,
    };
    // .NET threw ArgumentException for these before asking Windows.
    const ERROR_INVALID_NAME: u32 = 123;
    if n.is_empty() || n.contains('\0') {
        return Err(ERROR_INVALID_NAME);
    }
    let ticks = |ft: windows::Win32::Foundation::FILETIME| ((ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64) as i64;
    let wide = HSTRING::from(n);
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    let first = unsafe { GetFileAttributesExW(&wide, GetFileExInfoStandard, &mut data as *mut _ as *mut core::ffi::c_void) };
    let err = match first {
        Ok(()) => return Ok((data.dwFileAttributes, ticks(data.ftLastWriteTime))),
        Err(e) => win32_code(&e),
    };
    if !is_path_unreachable(err) {
        let trimmed = trim_ending_separator(n);
        let mut fd = WIN32_FIND_DATAW::default();
        if let Ok(h) = unsafe { FindFirstFileW(&HSTRING::from(trimmed), &mut fd) } {
            let _ = unsafe { FindClose(h) };
            return Ok((fd.dwFileAttributes, ticks(fd.ftLastWriteTime)));
        }
    }
    Err(err)
}

/// The Win32 error inside an HRESULT_FROM_WIN32 (or the whole code).
fn win32_code(e: &windows::core::Error) -> u32 {
    let hr = e.code().0 as u32;
    if hr & 0xFFFF_0000 == 0x8007_0000 { hr & 0xFFFF } else { hr }
}

/// .NET's `FileSystem.IsPathUnreachableError`.
fn is_path_unreachable(err: u32) -> bool {
    matches!(err, 2 | 3 | 21 | 123 | 161 | 53 | 67 | 87 | 1231 | 65 | 6 | 206)
}

/// .NET's `PathInternal.TrimEndingDirectorySeparator` (a root keeps its separator).
fn trim_ending_separator(p: &str) -> &str {
    if p.len() > get_path_root(p).len() && p.ends_with(is_sep) { &p[..p.len() - 1] } else { p }
}

/// C# `File.Exists(n) || Directory.Exists(n)`.
pub(crate) fn path_exists(n: &str) -> bool {
    file_info(n).is_ok()
}

/// C# `Directory.Exists(n)`.
pub(crate) fn dir_exists(n: &str) -> bool {
    file_info(n).is_ok_and(|(a, _)| a != u32::MAX && a & FILE_ATTRIBUTE_DIRECTORY != 0)
}

/// The cells of `n` icons in a grid that fills `c`'s width (right to left in Arabic).
pub(crate) fn grid_cells(c: Rect, cw: i32, ch: i32, n: usize, ar: bool) -> Vec<Rect> {
    let cols = (c.width / cw).max(1);
    let w = c.width / cols;
    (0..n as i32)
        .map(|i| {
            let (mut col, row) = (i % cols, i / cols);
            if ar {
                col = cols - 1 - col;
            }
            Rect::new(c.x + col * w + (w - cw) / 2, c.y + row * ch, cw, ch)
        })
        .collect()
}

/// C# `string.Compare(a, b, StringComparison.CurrentCultureIgnoreCase)` (the user's locale, through NLS; .NET used
/// ICU, which orders a few punctuation marks differently).
pub(crate) fn compare_culture_ignore_case(a: &str, b: &str) -> Ordering {
    use windows::Win32::Globalization::{CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN, CompareStringEx, NORM_IGNORECASE};
    let wa: Vec<u16> = a.encode_utf16().collect();
    let wb: Vec<u16> = b.encode_utf16().collect();
    let r = unsafe { CompareStringEx(windows::core::PCWSTR::null(), NORM_IGNORECASE, &wa, &wb, None, None, None) };
    if r == CSTR_LESS_THAN {
        Ordering::Less
    } else if r == CSTR_GREATER_THAN {
        Ordering::Greater
    } else if r == CSTR_EQUAL {
        Ordering::Equal
    } else {
        compare_ordinal_ignore_case(a, b)
    }
}

/// C# `string.Compare(a, b, StringComparison.OrdinalIgnoreCase)`: UTF-16 units of the upper-cased strings.
pub(crate) fn compare_ordinal_ignore_case(a: &str, b: &str) -> Ordering {
    ignore_case_key(a).encode_utf16().cmp(ignore_case_key(b).encode_utf16())
}

fn is_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

/// C# `Path.GetFileName`: the text after the last separator past the root (`C:x` gives `x`).
pub(crate) fn get_file_name(p: &str) -> &str {
    let root = get_path_root(p).len();
    match p[root..].rfind(is_sep) {
        Some(i) => &p[root + i + 1..],
        None => &p[root..],
    }
}

/// C# `Path.GetExtension`: ".ext" of the file name, or "" (also for a name ending in a dot).
pub(crate) fn get_extension(p: &str) -> &str {
    let name = get_file_name(p);
    match name.rfind('.') {
        Some(i) if i + 1 < name.len() => &name[i..],
        _ => "",
    }
}

/// C# `Path.GetPathRoot` for Windows paths: `C:\`, `C:`, `\\server\share`, `\`, or "".
pub(crate) fn get_path_root(p: &str) -> &str {
    let b = p.as_bytes();
    if b.len() >= 2 && is_sep(b[0] as char) && is_sep(b[1] as char) {
        // UNC: \\server\share
        let rest = &p[2..];
        let server_end = rest.find(is_sep).map(|i| i + 2);
        return match server_end {
            None => p,
            Some(s) => match p[s + 1..].find(is_sep) {
                Some(j) => &p[..s + 1 + j],
                None => p,
            },
        };
    }
    if b.len() >= 2 && b[1] == b':' && (b[0] as char).is_ascii_alphabetic() {
        return if b.len() >= 3 && is_sep(b[2] as char) { &p[..3] } else { &p[..2] };
    }
    if !b.is_empty() && is_sep(b[0] as char) {
        return &p[..1];
    }
    ""
}

/// C# `Path.GetDirectoryName` for Windows paths: everything before the last separator (the root kept whole), or
/// None for a root or an empty path.
pub(crate) fn get_directory_name(p: &str) -> Option<String> {
    let root = get_path_root(p);
    if p.len() <= root.len() {
        return None;
    }
    let rest = &p[root.len()..];
    let dir = match rest.rfind(is_sep) {
        Some(i) => format!("{root}{}", rest[..i].trim_end_matches(is_sep)),
        None => root.to_string(),
    };
    Some(dir.replace('/', "\\"))
}

/// C# `Path.Combine(dir, name)`.
pub(crate) fn path_combine(dir: &str, name: &str) -> String {
    if name.is_empty() {
        return dir.to_string();
    }
    if dir.is_empty() || !get_path_root(name).is_empty() {
        return name.to_string();
    }
    if dir.ends_with(|c: char| is_sep(c) || c == ':') { format!("{dir}{name}") } else { format!("{dir}\\{name}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_fills_the_width() {
        let c = Rect::new(10, 40, 300, 500);
        let cells = grid_cells(c, 90, 100, 5, false);
        // 3 columns of 100 px, each 90 px cell centred in its column.
        assert_eq!(cells[0], Rect::new(15, 40, 90, 100));
        assert_eq!(cells[1], Rect::new(115, 40, 90, 100));
        assert_eq!(cells[2], Rect::new(215, 40, 90, 100));
        assert_eq!(cells[3], Rect::new(15, 140, 90, 100));
        let ar = grid_cells(c, 90, 100, 2, true);
        assert_eq!(ar[0], Rect::new(215, 40, 90, 100));
        assert_eq!(ar[1], Rect::new(115, 40, 90, 100));
        // Narrower than a cell: still one column.
        let one = grid_cells(Rect::new(0, 0, 50, 100), 90, 100, 2, false);
        assert_eq!(one[0], Rect::new(-20, 0, 90, 100));
        assert_eq!(one[1], Rect::new(-20, 100, 90, 100));
    }

    #[test]
    fn path_parts_match_dotnet() {
        assert_eq!(get_file_name(r"C:\a\b.txt"), "b.txt");
        assert_eq!(get_file_name(r"C:\a\"), "");
        assert_eq!(get_file_name("C:x"), "x");
        assert_eq!(get_file_name(r"\\srv\share"), "");
        assert_eq!(get_file_name("plain.txt"), "plain.txt");
        assert_eq!(get_extension(r"C:\a\b.tar.gz"), ".gz");
        assert_eq!(get_extension(r"C:\a.b\c"), "");
        assert_eq!(get_extension(r"C:\a\b."), "");
        assert_eq!(get_path_root(r"C:\a"), r"C:\");
        assert_eq!(get_path_root(r"\\srv\share\x"), r"\\srv\share");
        assert_eq!(get_directory_name(r"C:\a\b.txt").as_deref(), Some(r"C:\a"));
        assert_eq!(get_directory_name(r"C:\a").as_deref(), Some(r"C:\"));
        assert_eq!(get_directory_name(r"C:\"), None);
        assert_eq!(get_directory_name(r"\\srv\share\x").as_deref(), Some(r"\\srv\share"));
        assert_eq!(path_combine(r"C:\Users\me\Desktop", "a.txt"), r"C:\Users\me\Desktop\a.txt");
        assert_eq!(path_combine(r"D:\", "a.txt"), r"D:\a.txt");
        assert_eq!(trim_ending_separator(r"C:\a\"), r"C:\a");
        assert_eq!(trim_ending_separator(r"C:\"), r"C:\");
    }

    #[test]
    fn existence_follows_dotnet() {
        let dir = std::env::temp_dir();
        let d = dir.to_string_lossy();
        assert!(dir_exists(&d));
        assert!(path_exists(&d));
        let file = dir.join(format!("shelves-exists-{}.txt", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let f = file.to_string_lossy();
        assert!(path_exists(&f));
        assert!(!dir_exists(&f));
        let _ = std::fs::remove_file(&file);
        assert!(!path_exists(&f));
        assert!(!path_exists(""));
        assert!(!dir_exists(r"Z:\surely\missing"));
        // Not there: .NET's GetLastWriteTimeUtc gave 1601-01-01 for "not found" and threw for other errors.
        assert_eq!(file_info(&f), Err(ERROR_FILE_NOT_FOUND));
        assert_eq!(ShelfWindow::modified(""), DateTime::MIN_VALUE);
    }

    #[test]
    fn type_keys_put_shell_items_and_folders_first() {
        assert_eq!(ShelfWindow::type_key("::{645FF040-5081-101B-9F08-00AA002F954E}"), "0");
        let dir = std::env::temp_dir();
        assert_eq!(ShelfWindow::type_key(&dir.to_string_lossy()), "1");
        assert_eq!(ShelfWindow::type_key(r"Z:\surely\missing\file.TXT"), "2.TXT");
        assert_eq!(compare_ordinal_ignore_case("2.txt", "2.TXT"), Ordering::Equal);
        assert_eq!(compare_ordinal_ignore_case("1", "2.a"), Ordering::Less);
    }

    #[test]
    fn missing_files_are_dated_1601() {
        let t = ShelfWindow::modified(r"Z:\surely\missing\file.txt");
        assert_eq!(t.year(), 1601);
        let now = ShelfWindow::modified(&std::env::temp_dir().to_string_lossy());
        assert!(now.year() >= 2020);
    }

    #[test]
    fn culture_compare_ignores_case() {
        assert_eq!(compare_culture_ignore_case("apple", "Banana"), Ordering::Less);
        assert_eq!(compare_culture_ignore_case("ABC", "abc"), Ordering::Equal);
        assert_eq!(compare_culture_ignore_case("b", "A"), Ordering::Greater);
    }

    #[test]
    fn safe_list_puts_folders_first_and_skips_hidden() {
        let root = std::env::temp_dir().join(format!("shelves-safe-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("zeta")).unwrap();
        std::fs::write(root.join("Alpha.txt"), b"a").unwrap();
        std::fs::write(root.join("beta.txt"), b"b").unwrap();
        let hidden = root.join("hidden.txt");
        std::fs::write(&hidden, b"h").unwrap();
        let hp: Vec<u16> = hidden.to_string_lossy().encode_utf16().chain([0]).collect();
        unsafe {
            let _ = windows::Win32::Storage::FileSystem::SetFileAttributesW(
                windows::core::PCWSTR(hp.as_ptr()),
                windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN,
            );
        }
        let list = ShelfWindow::safe_list(&root.to_string_lossy());
        let names: Vec<&str> = list.iter().map(|p| get_file_name(p)).collect();
        assert_eq!(names, ["zeta", "Alpha.txt", "beta.txt"]);
        assert!(ShelfWindow::safe_list(r"Z:\surely\missing").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
