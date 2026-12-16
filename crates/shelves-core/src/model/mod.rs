//! The saved model, its JSON files, colours and the Fences import (the C# `Shelves.Core.Model` namespace).

mod colors;
mod fences_import;
pub mod json;
mod layout;
mod settings;
mod snapshots;

pub use colors::{Colors, Preset};
pub use fences_import::{FencesBackup, FencesImport, ImportedFence};
pub use json::{Json, NEW_LINE, format_double};
pub use layout::{IconSize, Layout, LayoutStore, Pt, ShelfModel, ShelfTab, SortBy, new_id};
pub use settings::{Settings, TitleAlign};
pub use snapshots::{Health, Snapshot, SnapshotStore};
