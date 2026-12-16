//! Embeds the icon (resource 1, also the exe's icon in Explorer), the manifest (PerMonitorV2 DPI awareness and common
//! controls v6, which WinForms set at run time) and the version information, generated from the package version.

use std::{env, fs, path::PathBuf};

fn main() {
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("res");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=res/app.ico");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=build.rs");

    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts: Vec<u32> = version.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect();
    parts.resize(3, 0);
    let (major, minor, patch) = (parts[0], parts[1], parts[2]);
    let path = |name: &str| dir.join(name).to_string_lossy().replace('\\', "\\\\");

    // Numeric resource types keep the script free of SDK headers: 24 = RT_MANIFEST, 16 = RT_VERSION.
    let rc = format!(
        r#"1 ICON "{icon}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3F
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "medovanx"
      VALUE "FileDescription", "Group desktop icons into shelves that roll up"
      VALUE "FileVersion", "{major}.{minor}.{patch}.0"
      VALUE "InternalName", "Shelves"
      VALUE "LegalCopyright", "Copyright (c) 2026 medovanx, MIT License"
      VALUE "OriginalFilename", "Shelves.exe"
      VALUE "ProductName", "Shelves"
      VALUE "ProductVersion", "{major}.{minor}.{patch}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = path("app.ico"),
        manifest = path("app.manifest"),
    );
    let rc_path = out.join("shelves.rc");
    fs::write(&rc_path, rc).unwrap();
    embed_resource::compile(&rc_path, embed_resource::NONE).manifest_required().unwrap();
}
