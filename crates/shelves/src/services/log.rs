//! `Log`: `%APPDATA%\Shelves\error.log` (always there, even when SHELVES_DATA points elsewhere).
//! Never fails: logging errors are swallowed, as in C#.

use crate::sys::env;
use shelves_core::compat::DateTime;
use std::fmt::Display;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

pub struct Log;

impl Log {
    /// C# `Log.Path`.
    pub fn path() -> &'static PathBuf {
        static PATH: OnceLock<PathBuf> = OnceLock::new();
        PATH.get_or_init(|| env::app_data().join("Shelves").join("error.log"))
    }

    fn append(text: &str) {
        let p = Log::path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = f.write_all(text.as_bytes());
        }
    }

    /// C# `Log.Error(ex)`: `[yyyy-MM-dd HH:mm:ss] <error>` and a blank line. Pass any error, or a panic's text.
    pub fn error(err: &dyn Display) {
        let now = DateTime::now().to_naive();
        Log::append(&format!("[{}] {}\r\n\r\n", now.format("%Y-%m-%d %H:%M:%S"), err));
    }

    /// Logs a `windows::core::Error` or any `Debug` value (C# logged `Exception.ToString()`, type and message).
    pub fn error_debug(err: &dyn std::fmt::Debug) {
        Log::error(&format!("{err:?}"));
    }
}
