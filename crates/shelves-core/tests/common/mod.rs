//! Helpers shared by the integration tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use shelves_core::model::NEW_LINE;

/// A fresh folder under the system temp folder, deleted on drop (like `Directory.CreateTempSubdirectory`).
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let p = std::env::temp_dir().join(format!("shelves-core-test-{}", shelves_core::model::new_id()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fixture written by the C# version (CRLF line breaks, as on Windows), with this platform's line breaks.
pub fn fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name);
    let text = std::fs::read_to_string(p).unwrap();
    text.replace("\r\n", "\n").replace('\n', NEW_LINE)
}

/// Text from the C# version with this platform's line breaks.
pub fn nl(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', NEW_LINE)
}
