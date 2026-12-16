//! `System.Environment` members the app uses: known folders, the exe path, tick counts, environment variables.

use std::path::PathBuf;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_PublicDesktop, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

fn known(id: &GUID) -> PathBuf {
    unsafe {
        match SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                PathBuf::from(s)
            }
            Err(_) => PathBuf::new(),
        }
    }
}

/// C# `GetFolderPath(SpecialFolder.ApplicationData)` (roaming).
pub fn app_data() -> PathBuf {
    known(&FOLDERID_RoamingAppData)
}

/// C# `GetFolderPath(SpecialFolder.DesktopDirectory)` (the physical folder; may be redirected to OneDrive).
pub fn desktop_dir() -> PathBuf {
    known(&FOLDERID_Desktop)
}

/// C# `GetFolderPath(SpecialFolder.CommonDesktopDirectory)` (e.g. `C:\Users\Public\Desktop`).
pub fn common_desktop_dir() -> PathBuf {
    known(&FOLDERID_PublicDesktop)
}

/// C# `GetFolderPath(SpecialFolder.MyDocuments)`.
pub fn documents_dir() -> PathBuf {
    known(&FOLDERID_Documents)
}

/// C# `Environment.ProcessPath`.
pub fn process_path() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// C# `Environment.TickCount64` (ms since boot).
pub fn tick_count64() -> u64 {
    unsafe { GetTickCount64() }
}

/// C# `Environment.GetEnvironmentVariable(name)`: None when unset (or not Unicode).
pub fn var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// A path as the string form the layout stores (C# strings; Windows paths are UTF-16 and round-trip losslessly here
/// except for unpaired surrogates, which no real desktop holds).
pub fn path_string(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}
