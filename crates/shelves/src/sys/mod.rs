//! The non-UI .NET pieces the app used: `Environment`, `Registry`, `Process`/`Mutex`/`WindowsPrincipal`,
//! `FileSystemWatcher`.

pub mod env;
pub mod file_watcher;
pub mod process;
pub mod registry;

pub use file_watcher::{FolderWatcher, FsEvent};
