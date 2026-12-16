//! The shell COM declarations. Every interface the C# declared by hand (in vtable order, with
//! placeholder slots) exists in the `windows` crate with its full vtable, so they are re-exported from there; no
//! custom interface definitions are needed (`IDesktopWallpaper`, `IDropTargetHelper` included).
//!
//! | C#                         | here                                                                         |
//! |----------------------------|------------------------------------------------------------------------------|
//! | `IShellWindows`            | [`IShellWindows`] (CLSID [`ShellWindows`]; `FindWindowSW` takes VARIANTs)     |
//! | `IComServiceProvider`      | [`IServiceProvider`] (`QueryService::<IShellBrowser>(&SID_STopLevelBrowser)`) |
//! | `IShellBrowser`            | [`IShellBrowser`]                                                            |
//! | `IShellFolder`             | [`IShellFolder`]                                                             |
//! | `IFolderView2`             | [`IFolderView2`]                                                             |
//! | `IShellView`               | [`IShellView`]                                                               |
//! | `IShellDropTarget`         | [`IShellDropTarget`] = `IDropTarget` (C# ignored the HRESULTs: do the same, read `effect`) |
//! | `IShellItem`               | [`IShellItem`]                                                               |
//! | `IShellItemImageFactory`   | [`IShellItemImageFactory`]                                                   |
//! | `IContextMenu` / 2 / 3     | [`IContextMenu`], [`IContextMenu2`], [`IContextMenu3`] (PreserveSig: check HRESULTs yourself) |
//! | `CMINVOKECOMMANDINFOEX`    | [`CMINVOKECOMMANDINFOEX`] (pass `&info as *const _ as *const CMINVOKECOMMANDINFO`) |
//! | `Shell32.*`                | the `windows` functions, plus the helpers below ([`Pidl`], [`Shell32`])       |
//!
//! Every COM call here may be a cross-process call into Explorer (an STA modal loop that runs our messages):
//! never hold a `RefCell` borrow across one.

pub use windows::Win32::System::Com::{IDataObject, IServiceProvider};
pub use windows::Win32::System::Ole::IDropTarget;
pub use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
pub use windows::Win32::UI::Shell::{
    CLSID_DragDropHelper, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, DesktopWallpaper, IContextMenu, IContextMenu2, IContextMenu3,
    IDesktopWallpaper, IDropTargetHelper, IFolderView2, IShellBrowser, IShellFolder, IShellItem, IShellItemImageFactory, IShellView,
    IShellWindows, SID_STopLevelBrowser, ShellWindows,
};

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{SHBindToParent, SHCreateItemFromParsingName, SHParseDisplayName, StrRetToBufW};
use windows::core::HSTRING;

/// C# `IShellDropTarget`: a shell drop target (a folder, the Recycle Bin, a program).
pub type IShellDropTarget = IDropTarget;

/// A pidl we own (from `SHParseDisplayName`, `IFolderView2::Item`, ...), freed with `CoTaskMemFree` on drop (the C#
/// freed these by hand with `Shell32.CoTaskMemFree` / `DesktopView.Free`).
pub struct Pidl(*mut ITEMIDLIST);

impl Pidl {
    /// Takes ownership of a pidl the shell allocated with the task allocator.
    ///
    /// # Safety
    /// `p` must be a CoTaskMem pidl nobody else frees.
    pub unsafe fn from_raw(p: *mut ITEMIDLIST) -> Pidl {
        Pidl(p)
    }
    pub fn as_ptr(&self) -> *const ITEMIDLIST {
        self.0
    }
    pub fn as_mut_ptr(&self) -> *mut ITEMIDLIST {
        self.0
    }
}

impl Drop for Pidl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
        }
    }
}

/// C# `static class Shell32`: the helpers around the shell functions the C# imported.
pub struct Shell32;

impl Shell32 {
    /// `SHParseDisplayName(name)`: the item's absolute pidl, or None (C# checked the HRESULT).
    pub fn parse_display_name(name: &str) -> Option<Pidl> {
        let mut p = std::ptr::null_mut();
        unsafe { SHParseDisplayName(&HSTRING::from(name), None, &mut p, 0, None) }.ok()?;
        (!p.is_null()).then(|| unsafe { Pidl::from_raw(p) })
    }
    /// `SHBindToParent(pidl)`: the parent folder and the child pidl, which points into `pidl` (not separately owned:
    /// keep `pidl` alive while using it).
    pub fn bind_to_parent(pidl: &Pidl) -> Option<(IShellFolder, *const ITEMIDLIST)> {
        let mut child = std::ptr::null_mut();
        let folder: IShellFolder = unsafe { SHBindToParent(pidl.as_ptr(), Some(&mut child)) }.ok()?;
        Some((folder, child as *const ITEMIDLIST))
    }
    /// `SHCreateItemFromParsingName(path)` (C# threw on failure; here None).
    pub fn create_item(path: &str) -> Option<IShellItem> {
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None) }.ok()
    }
    /// `StrRetToBufW`: the STRRET's text (frees its OLE string), as `DesktopView.NameOf` read it.
    pub fn strret_to_string(strret: &mut STRRET, pidl: *const ITEMIDLIST) -> Option<String> {
        let mut buf = [0u16; 1024];
        unsafe { StrRetToBufW(strret, Some(pidl), &mut buf) }.ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}
