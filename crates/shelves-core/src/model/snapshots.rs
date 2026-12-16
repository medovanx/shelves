use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::IgnoredAny;

use super::json::{Json, field};
use super::layout::{Layout, object_visitor};
use crate::compat::DateTime;
use crate::compat::text::ends_with_ignore_case;

/// A saved copy of the layout.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Snapshot {
    /// Its name.
    pub name: String,
    /// When it was taken (the app passes `DateTime::now()`, local time).
    pub time: DateTime,
    /// Taken by Shelves (daily, before an update) rather than by the user. Only these are rotated out.
    pub auto: bool,
    /// The layout, as saved (not migrated: run [`super::LayoutStore::migrate`] before using it, as the app did).
    pub layout: Layout,
}

object_visitor!(Snapshot, "a Snapshot object", |map, key, s| {
    match field(&key, &["Name", "Time", "Auto", "Layout"]) {
        Some(0) => s.name = map.next_value::<Option<String>>()?.unwrap_or_default(),
        Some(1) => s.time = map.next_value()?,
        Some(2) => s.auto = map.next_value()?,
        // C# kept a null layout as null; it reads as an empty one here.
        Some(3) => s.layout = map.next_value::<Option<Layout>>()?.unwrap_or_default(),
        _ => {
            map.next_value::<IgnoredAny>()?;
        }
    }
});

/// Snapshots as JSON files in one folder.
#[derive(Clone, Debug)]
pub struct SnapshotStore {
    dir: PathBuf,
}

impl SnapshotStore {
    /// How many automatic snapshots [`SnapshotStore::rotate`] keeps.
    pub const KEEP_AUTO: usize = 10;

    /// A store in `dir` (created when the first snapshot is saved).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every readable snapshot (`*.json` in the folder, any case), newest first; files with equal times keep
    /// the folder's order. Unreadable files are left out; a missing or unreadable folder gives none.
    pub fn list(&self) -> Vec<(PathBuf, Snapshot)> {
        let Ok(rd) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut res: Vec<(PathBuf, Snapshot)> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter(|e| ends_with_ignore_case(&e.file_name().to_string_lossy(), ".json"))
            .filter_map(|e| {
                let p = e.path();
                Json::read::<Snapshot>(&p).map(|s| (p, s))
            })
            .collect();
        res.sort_by_key(|x| std::cmp::Reverse(x.1.time));
        res
    }

    /// Saves a copy of `layout` as `yyyyMMdd-HHmmss-fff[-auto].json` (from `now`), then rotates when `auto`.
    /// Returns the file's path.
    pub fn save(&self, layout: &Layout, name: &str, auto: bool, now: DateTime) -> io::Result<PathBuf> {
        let snap = Snapshot { name: name.to_owned(), time: now, auto, layout: layout.clone() };
        let path = self.dir.join(format!("{}{}.json", now.file_stamp(), if auto { "-auto" } else { "" }));
        Json::write(&path, &snap)?;
        if auto {
            self.rotate();
        }
        Ok(path)
    }

    /// Keeps the newest [`SnapshotStore::KEEP_AUTO`] automatic snapshots; the user's own are never removed.
    /// Files that cannot be deleted are left.
    pub fn rotate(&self) {
        for (p, _) in self.list().into_iter().filter(|x| x.1.auto).skip(Self::KEEP_AUTO) {
            let _ = fs::remove_file(p);
        }
    }

    /// True when no automatic snapshot was taken on `today`'s date.
    pub fn needs_daily(&self, today: DateTime) -> bool {
        !self.list().iter().any(|x| x.1.auto && x.1.time.date() == today.date())
    }

    /// Deletes a snapshot file, ignoring failures.
    pub fn delete(&self, path: &Path) {
        let _ = fs::remove_file(path);
    }
}

/// Checks on the layout's state (a C# static class).
pub struct Health;

impl Health {
    /// After Explorer restarts or the desktop is reshuffled: true when most shelved items can no longer be found
    /// among the desktop's items (at least 3, and more than half), a sign the layout is not what the user had.
    ///
    /// `present` says whether the desktop has an item (the app's set compared names ignoring case).
    pub fn looks_scrambled(l: &Layout, present: impl Fn(&str) -> bool) -> bool {
        let shelved: Vec<&str> = l.all_shelved().collect();
        let missing = shelved.iter().filter(|i| !present(i)).count();
        missing >= 3 && missing * 2 > shelved.len()
    }
}
