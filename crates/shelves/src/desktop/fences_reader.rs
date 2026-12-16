//! Reading Stardock Fences' saved fences (from the registry or a backup file) as shelves.

use crate::common::{CoreBox, eq_ignore_case};
use crate::forms::Screen;
use crate::services::Log;
use crate::sys::registry::{Hive, RegKey};
use shelves_core::compat::read_all_text;
use shelves_core::geometry::ShelfGeometry;
use shelves_core::model::{FencesImport, IconSize, ImportedFence, ShelfModel};
use std::path::{Path, PathBuf};

/// Turns Stardock Fences' saved fences (in the registry, or a backup file) into shelves.
pub struct FencesReader;

impl FencesReader {
    /// `HKCU\Software\Stardock\Fences`.
    pub const KEY: &'static str = r"Software\Stardock\Fences";

    /// True when Fences' fences are in the registry (the tray shows "Import from Fences" then).
    pub fn available() -> bool {
        let Some(k) = RegKey::open(Hive::CurrentUser, &format!(r"{}\Groups", FencesReader::KEY), false) else { return false };
        k.value_names().iter().any(|n| !n.is_empty())
    }
    /// A screen's work area as a core box.
    pub(crate) fn work(s: &Screen) -> CoreBox {
        s.working_area.to_box()
    }
    /// Fences' layout as shelves, placed where the fences were on the same monitors.
    pub fn read(size: IconSize) -> Vec<ShelfModel> {
        let g = RegKey::open(Hive::CurrentUser, &format!(r"{}\Groups", FencesReader::KEY), false);
        let i = RegKey::open(Hive::CurrentUser, &format!(r"{}\Icons", FencesReader::KEY), false);
        let (Some(g), Some(i)) = (g, i) else { return Vec::new() };
        // C# `GetValue(n) as string ?? ""`: non-string values read as "".
        let groups: Vec<String> =
            g.value_names().into_iter().filter(|n| !n.is_empty()).map(|n| g.get_string(&n).unwrap_or_default()).collect();
        let icons: Vec<(String, String)> = i
            .value_names()
            .into_iter()
            .filter(|n| !n.is_empty())
            .map(|n| {
                let v = i.get_string(&n).unwrap_or_default();
                (n, v)
            })
            .collect();
        FencesReader::build(&groups, &icons, size)
    }
    /// A Fences backup file (snapshot XML or .reg export) as shelves; empty if it is not one.
    pub fn read_file(path: &Path, size: IconSize) -> Vec<ShelfModel> {
        // Detects UTF-16 (regedit) and UTF-8 from the byte order mark.
        let text = match read_all_text(path) {
            Ok(t) => t,
            Err(e) => {
                Log::error(&e);
                return Vec::new();
            }
        };
        match FencesImport::read_backup(&text) {
            Some(d) => FencesReader::build(&d.groups, &d.icons, size),
            None => Vec::new(),
        }
    }
    /// Where Fences keeps its daily backups, if it is there (`%APPDATA%\Stardock\Fences\Backups`).
    pub fn backup_folder() -> PathBuf {
        crate::sys::env::app_data().join("Stardock").join("Fences").join("Backups")
    }
    /// Shelves from Fences' groups and icons (core `FencesImport::parse`), placed on the current monitors.
    pub(crate) fn build(groups: &[String], icons: &[(String, String)], size: IconSize) -> Vec<ShelfModel> {
        let fences = FencesImport::parse(groups, icons.iter().map(|(k, v)| (k, v)));
        let screens = Screen::all_screens();
        let primary = Screen::primary_screen();
        let mut placed: Vec<Placed> = Vec::new();
        for f in fences {
            let scr = screens.iter().find(|s| eq_ignore_case(&s.device_name, &f.monitor)).cloned().unwrap_or_else(|| primary.clone());
            // Fences stores list-view coordinates; its monitor origin turns them into a place on that monitor.
            let b = CoreBox::new(
                f.bounds.x - f.monitor_origin.x + scr.bounds.x,
                f.bounds.y - f.monitor_origin.y + scr.bounds.y,
                f.bounds.w,
                f.bounds.h,
            );
            let b = b.clamp_into(FencesReader::work(&scr));
            placed.push((f, scr, b));
        }
        place(placed, size)
    }
}

/// A fence with its monitor and its box there.
type Placed = (ImportedFence, Screen, CoreBox);

/// The second half of C# `Build`: per monitor (in the order monitors first appear), fences pushed apart and turned
/// into shelves.
fn place(placed: Vec<Placed>, size: IconSize) -> Vec<ShelfModel> {
    let mut res = Vec::new();
    // LINQ GroupBy(p => p.scr.DeviceName): groups in first-seen order, elements in their original order.
    let mut groups: Vec<(String, Vec<Placed>)> = Vec::new();
    for p in placed {
        match groups.iter_mut().find(|(k, _)| *k == p.1.device_name) {
            Some((_, list)) => list.push(p),
            None => groups.push((p.1.device_name.clone(), vec![p])),
        }
    }
    for (_, list) in groups {
        let work = FencesReader::work(&list[0].1);
        let boxes = ShelfGeometry::separate(&list.iter().map(|p| p.2).collect::<Vec<_>>(), work, 6);
        for (k, (f, scr, _)) in list.into_iter().enumerate() {
            let b = boxes[k];
            let mut m = ShelfModel::new();
            m.title = f.title;
            m.monitor = scr.device_name;
            m.rel = ShelfGeometry::to_rel(b, work);
            m.edge = ShelfGeometry::near_edge(b, work, 2);
            m.icon_size = size;
            m.set_items(f.items);
            res.push(m);
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Rect;
    use shelves_core::geometry::Edge;
    use shelves_core::model::Pt;
    use windows::Win32::Graphics::Gdi::HMONITOR;

    fn screen(name: &str, bounds: Rect, work: Rect) -> Screen {
        Screen { handle: HMONITOR::default(), device_name: name.to_owned(), bounds, working_area: work, primary: false }
    }

    fn fence(title: &str, b: CoreBox, items: &[&str]) -> ImportedFence {
        ImportedFence {
            id: 1,
            title: title.to_owned(),
            monitor: String::new(),
            bounds: b,
            monitor_origin: Pt::new(0, 0),
            items: items.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn place_groups_by_monitor_in_first_seen_order_and_separates_overlaps() {
        let a = screen(r"\\.\DISPLAY1", Rect::new(0, 0, 1000, 800), Rect::new(0, 0, 1000, 760));
        let b = screen(r"\\.\DISPLAY2", Rect::new(1000, 0, 1000, 800), Rect::new(1000, 0, 1000, 800));
        let placed = vec![
            (fence("one", CoreBox::new(100, 100, 200, 100), &["x"]), b.clone(), CoreBox::new(1100, 100, 200, 100)),
            (fence("two", CoreBox::new(0, 0, 200, 100), &["y", "z"]), a.clone(), CoreBox::new(0, 0, 200, 100)),
            (fence("three", CoreBox::new(100, 100, 200, 100), &[]), b.clone(), CoreBox::new(1100, 150, 200, 100)),
        ];
        let res = place(placed, IconSize::Large);
        let titles: Vec<&str> = res.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(titles, ["one", "three", "two"]);
        assert_eq!(res[0].monitor, r"\\.\DISPLAY2");
        assert_eq!(res[0].items_ref(), ["x"]);
        assert_eq!(res[2].items_ref(), ["y", "z"]);
        assert!(res.iter().all(|m| m.icon_size == IconSize::Large));
        // "two" touches the left and top edges of its work area: the closest (left, first on ties) is its edge.
        assert_eq!(res[2].edge, Edge::Left);
        // "three" overlapped "one" on DISPLAY2 and was pushed below it (6 px gap).
        let work_b = b.working_area.to_box();
        let one = ShelfGeometry::from_rel(res[0].rel, work_b);
        let three = ShelfGeometry::from_rel(res[1].rel, work_b);
        assert!(three.y >= one.bottom() + 6, "{one:?} {three:?}");
    }
}
