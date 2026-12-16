//! `ItemGroup` and `ShellOps` (opening, menus, drags and icons through the shell's own objects).

use crate::common::eq_ignore_case;
use crate::desktop::desktop_view::DesktopView;
use crate::desktop::shell_com::{
    CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, IContextMenu, IContextMenu2, IContextMenu3, IDataObject, IShellDropTarget, IShellFolder,
    IShellItem, IShellItemImageFactory, ITEMIDLIST, Pidl, Shell32,
};
use crate::forms::Message;
use crate::gfx::{Bitmap, Color, DibSection, Graphics, ImageLockMode, InterpolationMode, PixelFormat, PixelOffsetMode, Point, Rect, RectF};
use crate::services::Log;
use crate::sys::registry::{Hive, RegKey, expand_env};
use shelves_core::compat::text::{ends_with_ignore_case, ignore_case_key, try_parse_int};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DIBSECTION, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
    ReleaseDC,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::Ole::{DROPEFFECT, IDropSource};
use windows::Win32::UI::Shell::{
    SEE_MASK_IDLIST, SHCreateItemFromParsingName, SHDefExtractIconW, SHDoDragDrop, SHELLEXECUTEINFOW, SHFILEINFOW, SHGDN_NORMAL,
    SHGFI_FLAGS, SHGSI_FLAGS, SHGetFileInfoW, SHGetStockIconInfo, SHLoadIndirectString, SHQUERYRBINFO, SHQueryRecycleBinW, SHSTOCKICONID,
    SHSTOCKICONINFO, SIGDN, SIIGBF, SVGIO_BACKGROUND, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyIcon, DestroyMenu, GetMenuItemCount, GetMenuItemID, GetMenuItemInfoW, GetMenuStringW, GetSystemMetrics, HICON,
    HMENU, MENU_ITEM_FLAGS, MENU_ITEM_MASK, MENUITEMINFOW, SYSTEM_METRICS_INDEX, SetMenuItemInfoW, TrackPopupMenuEx,
};
use windows::core::{HRESULT, HSTRING, Interface, PCSTR, PCWSTR, PSTR, PWSTR};

/// A set of shell items that share one parent folder, as the shell's own menus and drags need them.
///
/// It must outlive the shell calls that use its pidls (a modal drag or menu runs while it is held). Dropping it frees
/// the pidls it owns and releases the folder (C# `Dispose`).
pub struct ItemGroup {
    /// The parent folder (the merged desktop folder, or a portal's folder).
    pub folder: IShellFolder,
    /// Child pidls relative to `folder` (they point into `owned` or into pidls the desktop view handed out).
    pub pidls: Vec<*const ITEMIDLIST>,
    /// The pidls this group frees when dropped (C# `owned` + `Dispose`; only held, never read). The C# also released
    /// the folder RCW of a portal's group; here the group holds its own folder reference either way, released on drop.
    _owned: Vec<Pidl>,
}

impl ItemGroup {
    pub(crate) fn new(folder: IShellFolder, pidls: Vec<*const ITEMIDLIST>, owned: Vec<Pidl>) -> ItemGroup {
        ItemGroup { folder, pidls, _owned: owned }
    }
    /// Desktop items: children of the merged desktop folder, so user and public desktop items mix. None if none found.
    pub fn from_desktop(view: &DesktopView, names: &[String]) -> Option<ItemGroup> {
        let folder = view.folder()?;
        let p = view.pidls(names);
        if p.is_empty() {
            return None;
        }
        let ptrs = p.iter().map(Pidl::as_ptr).collect();
        Some(ItemGroup::new(folder, ptrs, p))
    }
    /// Files in one folder (a portal), by full path. None if none could be parsed.
    pub fn from_paths(paths: &[String]) -> Option<ItemGroup> {
        if paths.is_empty() {
            return None;
        }
        let mut abs: Vec<Pidl> = Vec::new();
        let mut parent: Option<IShellFolder> = None;
        let mut children: Vec<*const ITEMIDLIST> = Vec::new();
        for path in paths {
            let Some(pidl) = Shell32::parse_display_name(path) else { continue };
            let bound = Shell32::bind_to_parent(&pidl);
            // Kept even when it cannot be bound; the child points inside it (its heap memory does not move with it).
            abs.push(pidl);
            let Some((f, child)) = bound else { continue };
            // Every path is taken to share the first one's folder (a portal's); later folders are let go.
            if parent.is_none() {
                parent = Some(f);
            }
            children.push(child);
        }
        // With no parent or no children, the parsed pidls are freed as `abs` drops.
        let parent = parent?;
        if children.is_empty() {
            return None;
        }
        Some(ItemGroup::new(parent, children, abs))
    }
}

thread_local! {
    /// The open shell menu's IContextMenu2/3, for `handle_menu_message` (C# static fields).
    pub(crate) static MENU2: RefCell<Option<IContextMenu2>> = const { RefCell::new(None) };
    pub(crate) static MENU3: RefCell<Option<IContextMenu3>> = const { RefCell::new(None) };
    /// Bitmaps made for menu items, freed after the menu closes.
    pub(crate) static MENU_BITMAPS: RefCell<Vec<HBITMAP>> = const { RefCell::new(Vec::new()) };
    /// Registry verb label to icon location (read once). Keys are `ignore_case_key`s (C# CurrentCultureIgnoreCase).
    pub(crate) static VERB_ICONS: RefCell<Option<HashMap<String, String>>> = const { RefCell::new(None) };
}

/// Type name to extension for every type with a ShellNew key (read once, possibly on a background thread). Keys are
/// `ignore_case_key`s (C# CurrentCultureIgnoreCase).
pub(crate) static NEW_TYPES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

const WM_INITMENUPOPUP: u32 = 0x117;
const WM_DRAWITEM: u32 = 0x2B;
const WM_MEASUREITEM: u32 = 0x2C;
const WM_MENUCHAR: u32 = 0x120;

/// C# `IContextMenu2.HandleMenuMsg` with its raw HRESULT (PreserveSig: only S_OK counts as handled).
unsafe fn handle_menu_msg(c: &IContextMenu2, msg: u32, w: WPARAM, l: LPARAM) -> HRESULT {
    unsafe { (Interface::vtable(c).HandleMenuMsg)(Interface::as_raw(c), msg, w, l) }
}

/// C# `IContextMenu3.HandleMenuMsg2` with its raw HRESULT.
unsafe fn handle_menu_msg2(c: &IContextMenu3, msg: u32, w: WPARAM, l: LPARAM, r: &mut LRESULT) -> HRESULT {
    unsafe { (Interface::vtable(c).HandleMenuMsg2)(Interface::as_raw(c), msg, w, l, r) }
}

/// The text up to the first NUL of a fixed buffer.
fn wide_str(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

/// C# `SHGetFileInfo("x" + ext, FILE_ATTRIBUTE_NORMAL, ..., SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES)`: the type's
/// name ("Text Document"), None when the call fails (an empty name is returned as is).
fn file_type_name(ext: &str) -> Option<String> {
    let mut fi = SHFILEINFOW::default();
    let r = unsafe {
        SHGetFileInfoW(
            &HSTRING::from(format!("x{ext}")),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut fi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_FLAGS(0x400 | 0x10), // TYPENAME | USEFILEATTRIBUTES
        )
    };
    (r != 0).then(|| wide_str(&fi.szTypeName))
}

/// `SHLoadIndirectString` with a 260-char buffer: "@dll,-id" resources resolved, None on failure.
fn load_indirect(src: &str) -> Option<String> {
    let mut buf = [0u16; 260];
    unsafe { SHLoadIndirectString(&HSTRING::from(src), &mut buf, None) }.ok()?;
    Some(wide_str(&buf))
}

/// C# `Indirect(v)` in ReadNewTypes: a plain name as is, an "@..." resource resolved (None if it cannot be).
fn indirect(v: &str) -> Option<String> {
    if !v.starts_with('@') { Some(v.to_string()) } else { load_indirect(v) }
}

/// Splits an icon location `file,index` the way the C# did after expanding it: the last comma counts only past the
/// second character, and only when what follows is an int (negative = a resource id); the file then loses
/// surrounding quotes and spaces. Otherwise the whole text is the file and the index is 0.
fn split_icon_location(file: &str) -> (String, i32) {
    if let Some(comma) = file.rfind(',') {
        // C# compared the UTF-16 index of the comma.
        let at = file[..comma].encode_utf16().count();
        if at > 1
            && let Some(ix) = try_parse_int(file[comma + 1..].trim())
        {
            return (file[..comma].trim_matches(|c| c == '"' || c == ' ').to_string(), ix);
        }
    }
    (file.to_string(), 0)
}

/// C# `Path.GetFileNameWithoutExtension` on Windows: the part after the last `\` or `/` (or after a drive root like
/// `C:`), without its last `.extension`. A `::{CLSID}` name has neither, so it comes back whole.
fn file_name_without_extension(path: &str) -> String {
    let b = path.as_bytes();
    let root = if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' { 2 } else { 0 };
    let start = path[root..].rfind(['\\', '/']).map(|i| root + i + 1).unwrap_or(root);
    let name = &path[start..];
    match name.rfind('.') {
        Some(dot) => name[..dot].to_string(),
        None => name.to_string(),
    }
}

/// C# `AlphaCopy`'s pixel work on top-down 0xAARRGGBB pixels; false when there is nothing readable (no alpha and
/// every colour black). On true the pixels are premultiplied and ready for a menu.
fn menu_pixels(pixels: &mut [u32], w: i32, h: i32) -> bool {
    let mut alpha = false;
    let mut straight = false;
    for &px in pixels.iter() {
        let a = px >> 24;
        if a != 0 {
            alpha = true;
        }
        if ((px >> 16) & 255) > a || ((px >> 8) & 255) > a || (px & 255) > a {
            straight = true;
        }
    }
    // No alpha at all (an old-style bitmap, as the New submenu's are when they reach us): opaque, and the same
    // flattened-onto-black check below applies.
    if !alpha {
        if pixels.iter().all(|&px| px & 0xFF_FFFF == 0) {
            return false; // nothing readable
        }
        for px in pixels.iter_mut() {
            *px |= 0xFF00_0000;
        }
    }
    // Every pixel opaque and the corners black: the icon was flattened onto black on its way here (menus from
    // Explorer). Black reached from the edges becomes transparent, and the dark rim next to it fades by its
    // brightness, which undoes the blend for anti-aliased edges.
    if pixels.iter().all(|&px| px >> 24 == 255)
        && pixels.first().is_some_and(|&p| p & 0xFF_FFFF == 0)
        && pixels.last().is_some_and(|&p| p & 0xFF_FFFF == 0)
    {
        ShellOps::clear_edge_black(pixels, w, h);
        return true;
    }
    if straight {
        for px in pixels.iter_mut() {
            let a = *px >> 24;
            let r = ((*px >> 16) & 255) * a / 255;
            let g = ((*px >> 8) & 255) * a / 255;
            let b = (*px & 255) * a / 255;
            *px = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    true
}

/// C# `SHDefExtractIcon(file, index, 0, out big, out _, size)`: the large icon at `size` pixels, or None. The C# also
/// had the small icon extracted (its `out _`) and never freed it; it is asked for the same way and freed here. A large
/// icon handed back with a failing result is freed too (the C# leaked it).
fn extract_icon(file: &str, index: i32, size: i32) -> Option<HICON> {
    let mut big = HICON::default();
    let mut small = HICON::default();
    let hr = unsafe { SHDefExtractIconW(&HSTRING::from(file), index, 0, Some(&mut big), Some(&mut small), size as u32) };
    unsafe {
        if !small.is_invalid() {
            let _ = DestroyIcon(small);
        }
        if hr.0 != 0 && !big.is_invalid() {
            let _ = DestroyIcon(big);
            return None;
        }
    }
    (hr.0 == 0 && !big.is_invalid()).then_some(big)
}

/// C# `FromHBitmap`'s scan: (any pixel has alpha, some colour exceeds its alpha = straight alpha).
fn alpha_kind(rows: impl Iterator<Item = u32>) -> (bool, bool) {
    let mut any_alpha = false;
    let mut straight = false;
    for p in rows {
        let a = p >> 24;
        if a != 0 {
            any_alpha = true;
        }
        if ((p >> 16) & 255) > a || ((p >> 8) & 255) > a || (p & 255) > a {
            straight = true;
        }
    }
    (any_alpha, straight)
}

/// The object's DIBSECTION (or just its BITMAP part for a device bitmap), or None when GDI cannot read it.
fn dib_info(hbmp: HBITMAP) -> Option<DIBSECTION> {
    let mut ds = DIBSECTION::default();
    let got = unsafe { GetObjectW(HGDIOBJ(hbmp.0), std::mem::size_of::<DIBSECTION>() as i32, Some(&mut ds as *mut DIBSECTION as *mut _)) };
    (got != 0).then_some(ds)
}

/// The bits of a DIB section that can be read as 32bpp rows of `width * 4` bytes, or None (a device bitmap, or another
/// depth, whose buffer is shorter: reading it as 32bpp would run past its end).
fn dib_bits_32(ds: &DIBSECTION) -> Option<*mut u8> {
    let bm = &ds.dsBm;
    (!bm.bmBits.is_null() && bm.bmBitsPixel == 32 && bm.bmWidth > 0 && bm.bmHeight > 0 && bm.bmWidthBytes == bm.bmWidth * 4)
        .then_some(bm.bmBits as *mut u8)
}

/// Frees the shell menu's leftovers when `run_menu` ends, however it ends (C# `finally`).
struct MenuCleanup(HMENU);

impl Drop for MenuCleanup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
        let bitmaps = MENU_BITMAPS.with(|b| std::mem::take(&mut *b.borrow_mut()));
        for b in bitmaps {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(b.0));
            }
        }
        // Taken out before they drop: a release is a call into Explorer.
        let m2 = MENU2.with(|c| c.borrow_mut().take());
        let m3 = MENU3.with(|c| c.borrow_mut().take());
        drop(m2);
        drop(m3);
    }
}

/// Opening, menus, drags and icons for shell items, all through the shell's own objects.
pub struct ShellOps;

impl ShellOps {
    /// The Recycle Bin's parsing name.
    pub const RECYCLE_BIN_NAME: &'static str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

    /// Opens items the way a double-click on the desktop does (the default verb).
    pub fn open(hwnd: HWND, parsing_name: &str) {
        let Some(pidl) = Shell32::parse_display_name(parsing_name) else { return };
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            // C# wrote `0x4 | 0x400 & 0x4`, which is SEE_MASK_IDLIST alone: the shell's error UI stays on.
            fMask: SEE_MASK_IDLIST,
            hwnd,
            lpIDList: pidl.as_mut_ptr() as *mut _,
            nShow: 1, // SW_SHOWNORMAL
            ..Default::default()
        };
        unsafe {
            let _ = ShellExecuteExW(&mut info);
        }
        // The pidl is freed as it drops.
    }

    /// Forward menu messages while a shell context menu is open, so "Send to" and "Open with" fill in. Call first in
    /// the `wnd_proc` of every window that shows shell menus (shelves, layers); true when handled.
    pub fn handle_menu_message(m: &mut Message) -> bool {
        if !matches!(m.msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
            return false;
        }
        // Cloned out: the handlers can run messages of their own.
        let menu2 = MENU2.with(|c| c.borrow().clone());
        let menu3 = MENU3.with(|c| c.borrow().clone());
        if m.msg == WM_INITMENUPOPUP && (menu2.is_some() || menu3.is_some()) {
            // A submenu (New, Send to) fills in now: let the handler fill it, then fix its icons too.
            let mut ignored = LRESULT(0);
            let handled = match (&menu3, &menu2) {
                (Some(c3), _) => unsafe { handle_menu_msg2(c3, m.msg, m.wparam, m.lparam, &mut ignored) }.0 == 0,
                (None, Some(c2)) => unsafe { handle_menu_msg(c2, m.msg, m.wparam, m.lparam) }.0 == 0,
                (None, None) => false,
            };
            ShellOps::fix_menu_bitmaps(HMENU(m.wparam.0 as *mut _), false);
            m.result = LRESULT(0);
            return handled;
        }
        if let Some(c3) = &menu3 {
            let mut r = LRESULT(0);
            if unsafe { handle_menu_msg2(c3, m.msg, m.wparam, m.lparam, &mut r) }.0 == 0 {
                m.result = r;
                return true;
            }
        } else if let Some(c2) = &menu2
            && unsafe { handle_menu_msg(c2, m.msg, m.wparam, m.lparam) }.0 == 0
        {
            m.result = LRESULT(0);
            return true;
        }
        false
    }

    /// Shows the shell's context menu for the items at a screen point and runs the choice. Returns the verb when the
    /// caller should handle it itself ("rename"), otherwise None.
    pub fn context_menu(hwnd: HWND, items: &ItemGroup, screen: Point, extended: bool) -> Option<String> {
        let cm: IContextMenu = match unsafe { items.folder.GetUIObjectOf(hwnd, &items.pidls, None) } {
            Ok(cm) => cm,
            Err(e) => {
                // C#: the COMException reached the UI handler, which logged it and dropped the action.
                Log::error_debug(&e);
                return None;
            }
        };
        let flags = 0x10 /* CMF_CANRENAME */ | if extended { 0x100 /* CMF_EXTENDEDVERBS */ } else { 0 };
        ShellOps::run_menu(hwnd, &cm, screen, flags).0
    }

    /// The desktop's own background menu (View, Sort by, Refresh, Paste, New, Display settings, Personalize and any
    /// entries added to it), taken from Explorer's desktop view and shown at a screen point. Returns the verb run, and
    /// whether the chosen command was a top-level one (C# `out bool topLevel`).
    pub fn background_menu(hwnd: HWND, view: &DesktopView, screen: Point, extended: bool) -> (Option<String>, bool) {
        let Some(sv) = view.shell_view() else { return (None, false) };
        let cm: IContextMenu = match unsafe { sv.GetItemObject(SVGIO_BACKGROUND) } {
            Ok(cm) => cm,
            Err(e) => {
                Log::error_debug(&e);
                return (None, false);
            }
        };
        let (verb, cmd, top) = ShellOps::run_menu(hwnd, &cm, screen, if extended { 0x100 } else { 0 });
        (verb, cmd > 0 && top.contains(&cmd))
    }

    /// Runs a verb from the desktop's background menu ("paste", "refresh") without showing it.
    pub fn background_verb(hwnd: HWND, view: &DesktopView, verb: &str) {
        let Some(sv) = view.shell_view() else { return };
        match unsafe { sv.GetItemObject::<IContextMenu>(SVGIO_BACKGROUND) } {
            Ok(cm) => ShellOps::invoke_verb(hwnd, &cm, verb, 0),
            Err(e) => Log::error_debug(&e),
        }
    }

    /// Shows a shell menu and runs the choice; returns the verb, the chosen id, and the ids not in a submenu.
    ///
    /// `TrackPopupMenuEx` runs a modal menu loop: the owner's `wnd_proc` gets the menu messages (passed on through
    /// `handle_menu_message`), and timers and other messages run meanwhile.
    pub(crate) fn run_menu(hwnd: HWND, cm: &IContextMenu, screen: Point, flags: u32) -> (Option<String>, i32, HashSet<i32>) {
        let mut top_level = HashSet::new();
        let menu2 = cm.cast::<IContextMenu2>().ok();
        let menu3 = cm.cast::<IContextMenu3>().ok();
        MENU2.with(|c| *c.borrow_mut() = menu2);
        MENU3.with(|c| *c.borrow_mut() = menu3);
        let hmenu = unsafe { CreatePopupMenu() }.unwrap_or_default();
        let _cleanup = MenuCleanup(hmenu);
        const FIRST: u32 = 1;
        const LAST: u32 = 0x7FFF;
        if unsafe { cm.QueryContextMenu(hmenu, 0, FIRST, LAST, flags) }.is_err() {
            return (None, 0, top_level);
        }
        ShellOps::fix_menu_bitmaps(hmenu, true);
        let n = unsafe { GetMenuItemCount(Some(hmenu)) };
        for i in 0..n {
            // A submenu answers -1, a separator 0.
            top_level.insert(unsafe { GetMenuItemID(hmenu, i) } as i32);
        }
        let cmd = unsafe {
            TrackPopupMenuEx(hmenu, 0x100 /* TPM_RETURNCMD */ | 0x2 /* TPM_RIGHTBUTTON */, screen.x, screen.y, hwnd, None)
        }
        .0;
        if cmd <= 0 {
            return (None, cmd, top_level);
        }
        let id = (cmd as u32).wrapping_sub(FIRST);
        let verb = ShellOps::verb(cm, id);
        // The caller shows its own rename box.
        if verb.as_deref() == Some("rename") {
            return (verb, cmd, top_level);
        }
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: 0x4000 /* CMIC_MASK_UNICODE */ | 0x2000_0000, /* CMIC_MASK_PTINVOKE */
            hwnd,
            lpVerb: PCSTR(id as usize as *const u8),
            lpVerbW: PCWSTR(id as usize as *const u16),
            nShow: 1,
            ptInvoke: POINT { x: screen.x, y: screen.y },
            ..Default::default()
        };
        // May show modal UI (Properties, a delete confirmation) and run messages; the result is not checked (C#).
        unsafe {
            let _ = cm.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO);
        }
        (verb, cmd, top_level)
    }

    /// For checking (--menu-icons): builds the desktop's background menu, fixes its icons, saves each as a PNG.
    pub fn dump_background_menu_icons(view: &DesktopView, dir: &Path) {
        let Some(sv) = view.shell_view() else { return };
        let Ok(cm) = (unsafe { sv.GetItemObject::<IContextMenu>(SVGIO_BACKGROUND) }) else { return };
        let Ok(hmenu) = (unsafe { CreatePopupMenu() }) else { return };
        unsafe {
            let _ = cm.QueryContextMenu(hmenu, 0, 1, 0x7FFF, 0);
        }
        ShellOps::fix_menu_bitmaps(hmenu, true);
        let _ = std::fs::create_dir_all(dir);
        let dump = |menu: HMENU, prefix: &str| {
            let n = unsafe { GetMenuItemCount(Some(menu)) };
            for i in 0..n {
                let mut mii = MENUITEMINFOW {
                    cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                    fMask: MENU_ITEM_MASK(0x80 | 0x100 /* FTYPE */ | 0x20 /* DATA */),
                    ..Default::default()
                };
                unsafe {
                    let _ = GetMenuItemInfoW(menu, i as u32, true, &mut mii);
                }
                if (-1..=11).contains(&(mii.hbmpItem.0 as isize)) {
                    continue;
                }
                let Some(ds) = dib_info(mii.hbmpItem) else { continue };
                // Only 32bpp sections: C# read any depth as 32bpp, past the end of a 24 or 8bpp buffer.
                let Some(bits) = dib_bits_32(&ds) else { continue };
                let (w, h) = (ds.dsBm.bmWidth, ds.dsBm.bmHeight);
                let bmp = unsafe { Bitmap::from_scan0(w, h, w * 4, PixelFormat::Format32bppPArgb, bits) };
                // Scaled up on a mid grey so the edges are easy to judge.
                let Some(big) = Bitmap::try_new(w * 8, h * 8, PixelFormat::Format32bppArgb) else { continue };
                {
                    let mut g = Graphics::from_image(&big);
                    g.clear(Color::from_rgb(200, 200, 200));
                    g.set_interpolation_mode(InterpolationMode::NearestNeighbor);
                    g.set_pixel_offset_mode(PixelOffsetMode::Half);
                    g.draw_image(&bmp, RectF::new(0.0, 0.0, (w * 8) as f32, (h * 8) as f32));
                }
                big.save_png(&dir.join(format!("{prefix}{i}.png")));
            }
        };
        dump(hmenu, "item");
        // Submenus fill in when opened (New): ask the menu to fill each, then fix and save those too.
        let menu2 = cm.cast::<IContextMenu2>().ok();
        let menu3 = cm.cast::<IContextMenu3>().ok();
        let n = unsafe { GetMenuItemCount(Some(hmenu)) };
        for i in 0..n {
            let mut sm =
                MENUITEMINFOW { cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32, fMask: MENU_ITEM_MASK(0x4), ..Default::default() };
            unsafe {
                let _ = GetMenuItemInfoW(hmenu, i as u32, true, &mut sm);
            }
            if sm.hSubMenu.is_invalid() {
                continue;
            }
            let w = WPARAM(sm.hSubMenu.0 as usize);
            let l = LPARAM(i as isize);
            if let Some(c3) = &menu3 {
                let mut r = LRESULT(0);
                let _ = unsafe { handle_menu_msg2(c3, WM_INITMENUPOPUP, w, l, &mut r) };
            } else if let Some(c2) = &menu2 {
                let _ = unsafe { handle_menu_msg(c2, WM_INITMENUPOPUP, w, l) };
            }
            ShellOps::fix_menu_bitmaps(sm.hSubMenu, false);
            dump(sm.hSubMenu, &format!("sub{i}-"));
        }
        unsafe {
            let _ = DestroyMenu(hmenu);
        }
        // As in C#, the bitmaps made for this menu are left to the process's end (a dev tool).
    }

    /// Menu icons made in Explorer (the desktop's background menu comes from there) lose their transparency when the
    /// menu is shown by another program, and draw on black. Each is copied into a bitmap of our own with its alpha
    /// kept, which menus draw properly.
    pub(crate) fn fix_menu_bitmaps(hmenu: HMENU, deep: bool) {
        let n = unsafe { GetMenuItemCount(Some(hmenu)) };
        for i in 0..n {
            let mut text = [0u16; 260];
            let mut mii = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MENU_ITEM_MASK(0x80 /* MIIM_BITMAP */ | 0x4 /* MIIM_SUBMENU */ | 0x40 /* MIIM_STRING */),
                dwTypeData: PWSTR(text.as_mut_ptr()),
                cch: text.len() as u32 - 1,
                ..Default::default()
            };
            if unsafe { GetMenuItemInfoW(hmenu, i as u32, true, &mut mii) }.is_err() {
                continue;
            }
            if deep && !mii.hSubMenu.is_invalid() {
                ShellOps::fix_menu_bitmaps(mii.hSubMenu, true);
            }
            let label = String::from_utf16_lossy(&text[..(mii.cch as usize).min(text.len())]).replace('&', "");
            let hbmp = mii.hbmpItem;
            let copy = if hbmp.0 as isize == -1 {
                // HBMMENU_CALLBACK: drawn by Explorer on request (the New submenu), which cannot reach across to this
                // program's menu: the entry's file type gives the icon instead; the first entry is Folder.
                ShellOps::new_item_icon(&label, i == 0)
            } else {
                // Small values are the system's own glyphs (HBMMENU_*), not bitmaps.
                if (-1..=11).contains(&(hbmp.0 as isize)) {
                    continue;
                }
                if MENU_BITMAPS.with(|b| b.borrow().contains(&hbmp)) {
                    continue;
                }
                let mut copy = ShellOps::verb_icon_bitmap(&label, hbmp);
                if copy.is_invalid() {
                    copy = ShellOps::alpha_copy(hbmp);
                }
                // A bitmap this program cannot even read (the New submenu's, made inside Explorer): by file type.
                if copy.is_invalid() && dib_info(hbmp).is_none() {
                    copy = ShellOps::new_item_icon(&label, i == 0 && ShellOps::is_new_menu(hmenu));
                }
                copy
            };
            if copy.is_invalid() {
                continue;
            }
            MENU_BITMAPS.with(|b| b.borrow_mut().push(copy));
            let set = MENUITEMINFOW { cbSize: mii.cbSize, fMask: MENU_ITEM_MASK(0x80), hbmpItem: copy, ..Default::default() };
            unsafe {
                let _ = SetMenuItemInfoW(hmenu, i as u32, true, &set);
            }
        }
    }

    /// A premultiplied 32-bit copy of a bitmap, or a null handle when it has no alpha to keep.
    pub(crate) fn alpha_copy(hbmp: HBITMAP) -> HBITMAP {
        let Some(ds) = dib_info(hbmp) else { return HBITMAP::default() };
        let (w, h) = (ds.dsBm.bmWidth, ds.dsBm.bmHeight);
        if w <= 0 || h <= 0 || w > 256 || h > 256 {
            return HBITMAP::default();
        }
        let mut pixels = vec![0u32; (w * h) as usize];
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let read = unsafe {
            let screen = GetDC(None);
            let r = GetDIBits(screen, hbmp, 0, h as u32, Some(pixels.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
            ReleaseDC(None, screen);
            r
        };
        if read == 0 {
            return HBITMAP::default();
        }
        if !menu_pixels(&mut pixels, w, h) {
            return HBITMAP::default();
        }
        ShellOps::to_dib(&pixels, w, h)
    }

    /// A top-down 32-bit DIB section holding premultiplied pixels.
    pub(crate) fn to_dib(pixels: &[u32], w: i32, h: i32) -> HBITMAP {
        if w <= 0 || h <= 0 || pixels.len() < (w * h) as usize {
            return HBITMAP::default();
        }
        let Some(dib) = DibSection::new(w, h) else { return HBITMAP::default() };
        dib.pixels().copy_from_slice(&pixels[..(w * h) as usize]);
        dib.into_hbitmap()
    }

    /// Clears the black fringe Explorer leaves at a flattened icon's edges.
    ///
    /// Black (no channel above 8) reached from the border becomes transparent; a pixel next to it keeps its colour and
    /// takes its brightness as alpha: blended over black, a rim pixel's colour is already its premultiplied value.
    pub(crate) fn clear_edge_black(px: &mut [u32], w: i32, h: i32) {
        if w <= 0 || h <= 0 || px.len() < (w * h) as usize {
            return;
        }
        let (w, h) = (w as usize, h as usize);
        let max = |p: u32| ((p >> 16) & 255).max((p >> 8) & 255).max(p & 255);
        let mut clear = vec![false; w * h];
        let mut stack: Vec<usize> = Vec::new();
        for x in 0..w {
            stack.push(x);
            stack.push((h - 1) * w + x);
        }
        for y in 0..h {
            stack.push(y * w);
            stack.push(y * w + w - 1);
        }
        while let Some(k) = stack.pop() {
            if clear[k] || max(px[k]) > 8 {
                continue;
            }
            clear[k] = true;
            let (x, y) = (k % w, k / w);
            if x > 0 {
                stack.push(k - 1);
            }
            if x < w - 1 {
                stack.push(k + 1);
            }
            if y > 0 {
                stack.push(k - w);
            }
            if y < h - 1 {
                stack.push(k + w);
            }
        }
        for k in 0..w * h {
            if clear[k] {
                px[k] = 0;
                continue;
            }
            let (x, y) = (k % w, k / w);
            let rim = (x > 0 && clear[k - 1]) || (x < w - 1 && clear[k + 1]) || (y > 0 && clear[k - w]) || (y < h - 1 && clear[k + w]);
            // Blended over black, a rim pixel's colour is already its premultiplied value; its alpha is its brightness.
            if rim {
                px[k] = (max(px[k]) << 24) | (px[k] & 0xFF_FFFF);
            }
        }
    }

    /// The desktop menu's own entries (Display settings, Personalize, New shelf, entries apps add) are registry verbs
    /// with an Icon value: their real icon, at the menu bitmap's size, beats one rebuilt from a flattened copy.
    pub(crate) fn verb_icon_bitmap(label: &str, like: HBITMAP) -> HBITMAP {
        if VERB_ICONS.with(|v| v.borrow().is_none()) {
            let icons = ShellOps::read_verb_icons();
            VERB_ICONS.with(|v| {
                let mut v = v.borrow_mut();
                if v.is_none() {
                    *v = Some(icons);
                }
            });
        }
        let key = ignore_case_key(label.trim());
        let Some(loc) = VERB_ICONS.with(|v| v.borrow().as_ref().and_then(|m| m.get(&key).cloned())) else { return HBITMAP::default() };
        let size = dib_info(like).map(|ds| ds.dsBm.bmWidth).unwrap_or(16);
        let (file, index) = split_icon_location(&expand_env(loc.trim_matches('"')));
        let Some(big) = extract_icon(&file, index, size) else { return HBITMAP::default() };
        let dib = ShellOps::icon_dib(big, size);
        unsafe {
            let _ = DestroyIcon(big);
        }
        dib
    }

    /// An icon drawn into a premultiplied DIB of `size` pixels, for a menu.
    ///
    /// As in C#: `Graphics.DrawIcon` on a bitmap's Graphics is `icon.ToBitmap()` (straight ARGB, mask icons made
    /// transparent through their mask) drawn with `DrawImage` (HighQualityBicubic) into a `size` x `size` PArgb bitmap,
    /// whose premultiplied pixels are then copied into a DIB.
    pub(crate) fn icon_dib(hicon: HICON, size: i32) -> HBITMAP {
        if size <= 0 {
            return HBITMAP::default();
        }
        let Some(ic) = Bitmap::from_hicon(hicon) else { return HBITMAP::default() };
        let Some(bmp) = Bitmap::try_new(size, size, PixelFormat::Format32bppPArgb) else { return HBITMAP::default() };
        {
            let mut g = Graphics::from_image(&bmp);
            g.set_interpolation_mode(InterpolationMode::HighQualityBicubic);
            g.draw_image(&ic, RectF::new(0.0, 0.0, size as f32, size as f32));
        }
        let mut pixels = Vec::with_capacity((size * size) as usize);
        {
            let Some(lock) = bmp.lock_bits(Rect::new(0, 0, size, size), ImageLockMode::ReadOnly, PixelFormat::Format32bppPArgb) else {
                return HBITMAP::default();
            };
            for y in 0..size {
                pixels.extend_from_slice(lock.row(y));
            }
        }
        ShellOps::to_dib(&pixels, size, size)
    }

    /// True for the New submenu: it holds the Shortcut entry (by its type name), which always comes second.
    pub(crate) fn is_new_menu(hmenu: HMENU) -> bool {
        let Some(shortcut) = file_type_name(".lnk") else { return false };
        let mut buf = [0u16; 260];
        let n = unsafe {
            GetMenuStringW(hmenu, 1, Some(&mut buf), MENU_ITEM_FLAGS(0x400 /* MF_BYPOSITION */))
        };
        if n <= 0 {
            return false;
        }
        let text = wide_str(&buf[..(n as usize).min(buf.len())]).replace('&', "");
        ignore_case_key(text.trim()) == ignore_case_key(&shortcut)
    }

    /// The icon for an entry of the New submenu: its file type's icon, by the type's name.
    pub(crate) fn new_item_icon(label: &str, first: bool) -> HBITMAP {
        // The system DPI's small icon size (as the C#'s GetSystemMetrics under PerMonitorV2).
        let size = unsafe { GetSystemMetrics(SYSTEM_METRICS_INDEX(49)) }; // SM_CXSMICON
        ShellOps::ensure_new_types();
        let key = ignore_case_key(label.trim());
        let ext = NEW_TYPES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key).cloned());
        let mut hicon = HICON::default();
        if let Some(ext) = ext {
            let mut fi = SHFILEINFOW::default();
            let r = unsafe {
                SHGetFileInfoW(
                    &HSTRING::from(format!("x{ext}")),
                    FILE_ATTRIBUTE_NORMAL,
                    Some(&mut fi),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_FLAGS(0x100 | 0x1 | 0x10), // ICON | SMALLICON | USEFILEATTRIBUTES
                )
            };
            if r != 0 {
                hicon = fi.hIcon;
            }
        } else if first {
            let mut info = SHSTOCKICONINFO { cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32, ..Default::default() };
            if unsafe {
                SHGetStockIconInfo(SHSTOCKICONID(3) /* SIID_FOLDER */, SHGSI_FLAGS(0x100 | 0x1), &mut info)
            }
            .is_ok()
            {
                hicon = info.hIcon;
            }
        }
        if hicon.is_invalid() {
            return HBITMAP::default();
        }
        let dib = ShellOps::icon_dib(hicon, size);
        unsafe {
            let _ = DestroyIcon(hicon);
        }
        dib
    }

    /// C# `newTypes ??= ReadNewTypes()`: reads them here when the warm-up has not finished (the lock is not held
    /// while reading; whichever read finishes first is kept, as the C#'s benign race).
    fn ensure_new_types() {
        if NEW_TYPES.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return;
        }
        let types = ShellOps::read_new_types();
        let mut slot = NEW_TYPES.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(types);
        }
    }

    /// Type name to extension for every type that offers a New entry (a ShellNew key), read once.
    ///
    /// Keys are `ignore_case_key`s of the names; the first name added wins.
    pub(crate) fn read_new_types() -> HashMap<String, String> {
        let mut res: HashMap<String, String> = HashMap::new();
        let add = |res: &mut HashMap<String, String>, name: &str, ext: &str| {
            res.entry(ignore_case_key(name)).or_insert_with(|| ext.to_string());
        };
        let mut later: Vec<String> = Vec::new();
        if let Some(root) = RegKey::open(Hive::ClassesRoot, "", false) {
            for ext in root.subkey_names() {
                if ext.encode_utf16().count() < 2 || !ext.starts_with('.') {
                    continue;
                }
                let Some(k) = root.open_sub(&ext, false) else { continue };
                let mut has_new = k.open_sub("ShellNew", false).is_some();
                if !has_new
                    && let Some(prog_id) = k.get_string("")
                    && !prog_id.is_empty()
                {
                    has_new = k.open_sub(&format!(r"{prog_id}\ShellNew"), false).is_some();
                }
                // Types without a ShellNew key can still be in New: packaged apps (Notepad, Paint) add theirs their
                // own way. Their names are added after the rest, so a ShellNew type wins a shared name.
                if !has_new {
                    later.push(ext);
                    continue;
                }
                if let Some(name) = file_type_name(&ext)
                    && !name.is_empty()
                {
                    add(&mut res, &name, &ext);
                }
                // The New menu names a type by its class's own name, which can differ from the name above when another
                // app now opens the type: add the class's names too.
                let classes = [k.get_string(""), k.open_sub("ShellNew", false).and_then(|sn| sn.get_string("ItemName"))];
                for cls in classes.into_iter().flatten() {
                    if cls.is_empty() {
                        continue;
                    }
                    if cls.starts_with('@') {
                        if let Some(t) = indirect(&cls) {
                            add(&mut res, &t, &ext);
                        }
                        continue;
                    }
                    let Some(ck) = root.open_sub(&cls, false) else { continue };
                    if let Some(ftn) = ck.get_string("FriendlyTypeName")
                        && let Some(f) = indirect(&ftn)
                    {
                        add(&mut res, &f, &ext);
                    }
                    if let Some(dn) = ck.get_string("")
                        && !dn.is_empty()
                    {
                        add(&mut res, &dn, &ext);
                    }
                }
            }
        }
        for ext in &later {
            if let Some(name) = file_type_name(ext)
                && !name.is_empty()
            {
                add(&mut res, &name, ext);
            }
        }
        // Paint's own New entry, whose name no file type carries.
        add(&mut res, "Bitmap image", ".bmp");
        res
    }

    /// Reads the New types in the background at startup, so the first New menu opens at once.
    pub fn warm_new_types() {
        crate::forms::app::spawn(
            || {
                let _ = std::panic::catch_unwind(|| {
                    if NEW_TYPES.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                        return;
                    }
                    // SHGetFileInfo needs COM on this thread (the C#'s thread-pool thread had an MTA).
                    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                    let types = ShellOps::read_new_types();
                    {
                        let mut slot = NEW_TYPES.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_none() {
                            *slot = Some(types);
                        }
                    }
                    if com.is_ok() {
                        unsafe { CoUninitialize() };
                    }
                });
            },
            |_| {},
        );
    }

    /// Registry verb labels to their Icon values (desktop background verbs).
    ///
    /// Keys are `ignore_case_key`s of the labels without `&`; the first one wins.
    pub(crate) fn read_verb_icons() -> HashMap<String, String> {
        let mut res: HashMap<String, String> = HashMap::new();
        for path in [r"DesktopBackground\Shell", r"Directory\Background\shell"] {
            let Some(root) = RegKey::open(Hive::ClassesRoot, path, false) else { continue };
            for name in root.subkey_names() {
                let Some(k) = root.open_sub(&name, false) else { continue };
                let Some(icon) = k.get_string("Icon").filter(|i| !i.is_empty()) else { continue };
                let Some(mut text) = k.get_string("MUIVerb").or_else(|| k.get_string("")) else { continue };
                if text.is_empty() {
                    continue;
                }
                if text.starts_with('@') {
                    let Some(t) = load_indirect(&text) else { continue };
                    text = t;
                }
                res.entry(ignore_case_key(text.replace('&', "").trim())).or_insert(icon);
            }
        }
        res
    }

    /// Runs one verb ("delete", "properties", ...) on the items without showing a menu.
    pub fn invoke(hwnd: HWND, items: &ItemGroup, verb: &str, shift: bool) {
        let cm: IContextMenu = match unsafe { items.folder.GetUIObjectOf(hwnd, &items.pidls, None) } {
            Ok(cm) => cm,
            Err(e) => {
                Log::error_debug(&e);
                return;
            }
        };
        ShellOps::invoke_verb(
            hwnd,
            &cm,
            verb,
            if shift {
                0x1000_0000 /* CMIC_MASK_SHIFT_DOWN */
            } else {
                0
            },
        );
    }

    /// QueryContextMenu + InvokeCommand with a verb string.
    pub(crate) fn invoke_verb(hwnd: HWND, cm: &IContextMenu, verb: &str, mask: u32) {
        let hmenu = unsafe { CreatePopupMenu() }.unwrap_or_default();
        // C# Marshal.StringToHGlobalAnsi / Uni (verbs are ASCII; anything else becomes '?').
        let ansi: Vec<u8> = verb.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).chain(std::iter::once(0)).collect();
        let wide: Vec<u16> = verb.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            // Some handlers only take a verb once their menu was built; the result does not matter.
            let _ = cm.QueryContextMenu(hmenu, 0, 1, 0x7FFF, 0 /* CMF_NORMAL */);
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: 0x4000 | mask,
                hwnd,
                lpVerb: PCSTR(ansi.as_ptr()),
                lpVerbW: PCWSTR(wide.as_ptr()),
                nShow: 1,
                ..Default::default()
            };
            let _ = cm.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO);
            let _ = DestroyMenu(hmenu);
        }
    }

    /// The canonical verb of a menu id (GetCommandString GCS_VERBW), or None.
    pub(crate) fn verb(cm: &IContextMenu, id: u32) -> Option<String> {
        let mut buf = [0u16; 256];
        let hr = unsafe {
            (Interface::vtable(cm).GetCommandString)(
                Interface::as_raw(cm),
                id as usize,
                4, // GCS_VERBW
                std::ptr::null(),
                PSTR(buf.as_mut_ptr() as *mut u8),
                256,
            )
        };
        (hr.0 == 0).then(|| wide_str(&buf))
    }

    /// The shell's drop target for an item (a folder, the Recycle Bin, a program) or, for a folder path, the folder
    /// itself: files dropped through it are moved, copied, linked or opened exactly as Explorer would.
    ///
    /// Bound in this process; the returned object lives as long as the caller holds it.
    pub fn drop_target(hwnd: HWND, parsing_name: &str) -> Option<IShellDropTarget> {
        let pidl = Shell32::parse_display_name(parsing_name)?;
        let (folder, child) = Shell32::bind_to_parent(&pidl)?;
        let dt = unsafe { folder.GetUIObjectOf::<IShellDropTarget>(hwnd, &[child], None) }.ok();
        drop(folder);
        drop(pidl);
        dt
    }

    /// The shell's data object for desktop items, as a drag of them carries.
    pub fn data_object(hwnd: HWND, items: &ItemGroup) -> Option<IDataObject> {
        unsafe { items.folder.GetUIObjectOf::<IDataObject>(hwnd, &items.pidls, None) }.ok()
    }

    /// True when the item takes drops (folders, drives, the Recycle Bin, programs), as SFGAO_DROPTARGET says.
    pub fn is_drop_target(view: &DesktopView, name: &str) -> bool {
        let Some(folder) = view.folder() else { return false };
        let p = view.pidls(&[name.to_string()]);
        if p.is_empty() {
            return false;
        }
        let ptrs: Vec<*const ITEMIDLIST> = p.iter().map(Pidl::as_ptr).collect();
        let mut attrs = 0x100u32; // SFGAO_DROPTARGET
        match unsafe { folder.GetAttributesOf(&ptrs, &mut attrs) } {
            Ok(()) => attrs & 0x100 != 0,
            Err(_) => false,
        }
    }

    /// True for shortcuts, which get the arrow overlay (SFGAO_LINK).
    pub fn is_link(parsing_name: &str) -> bool {
        ends_with_ignore_case(parsing_name, ".lnk") || ends_with_ignore_case(parsing_name, ".url")
    }

    /// The shortcut-arrow overlay at `px` pixels, as Windows draws it over a shortcut's icon.
    pub fn link_overlay(px: i32) -> Option<Bitmap> {
        let mut info = SHSTOCKICONINFO { cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32, ..Default::default() };
        // SIID_LINK, SHGSI_ICON (large)
        if unsafe { SHGetStockIconInfo(SHSTOCKICONID(29), SHGSI_FLAGS(0x100), &mut info) }.is_err() || info.hIcon.is_invalid() {
            return None;
        }
        // The overlay icon at the size asked for, from its own resource (it scales badly from 32 px).
        let bmp = if let Some(big) = extract_icon(&wide_str(&info.szPath), info.iIcon, px) {
            let b = Bitmap::from_hicon(big);
            unsafe {
                let _ = DestroyIcon(big);
            }
            b
        } else {
            Bitmap::from_hicon(info.hIcon)
        };
        unsafe {
            let _ = DestroyIcon(info.hIcon);
        }
        bmp
    }

    /// Renames through the shell (it keeps extensions hidden the way Explorer does, and handles conflicts).
    pub fn rename(hwnd: HWND, item: &ItemGroup, new_name: &str) -> bool {
        let Some(&pidl) = item.pidls.first() else { return false };
        let mut np: *mut ITEMIDLIST = std::ptr::null_mut();
        match unsafe { item.folder.SetNameOf(Some(hwnd), pidl, &HSTRING::from(new_name), SHGDN_NORMAL, Some(&mut np)) } {
            Ok(()) => {
                if !np.is_null() {
                    unsafe { CoTaskMemFree(Some(np as *const _)) };
                }
                true
            }
            Err(_) => false,
        }
    }

    /// Drags the items with the shell's own data object, drag image and drop source (SHDoDragDrop, modal). Returns the
    /// DROPEFFECT bits (C# `DragDropEffects`).
    ///
    /// The OLE drag loop blocks until the drop; our own drop targets are called inside it, on this thread.
    pub fn drag(hwnd: HWND, items: &ItemGroup) -> u32 {
        let data: IDataObject = match unsafe { items.folder.GetUIObjectOf(hwnd, &items.pidls, None) } {
            Ok(d) => d,
            Err(e) => {
                Log::error_debug(&e);
                return 0;
            }
        };
        // copy, move, link; the shell supplies the drop source.
        match unsafe { SHDoDragDrop(Some(hwnd), &data, None::<&IDropSource>, DROPEFFECT(1 | 2 | 4)) } {
            Ok(effect) => effect.0,
            Err(_) => 0,
        }
    }

    /// The Recycle Bin's icon for its real state. Windows keeps the icon to show in the registry and only Explorer
    /// keeps that entry current; it can be left on "full" with the bin empty, so the bin itself is asked instead and
    /// the matching icon (the "empty" or "full" entry beside it) is loaded.
    pub(crate) fn recycle_bin_icon(px: i32) -> Option<Bitmap> {
        let empty = ShellOps::recycle_bin_empty()?;
        let value = if empty { "Empty" } else { "Full" };
        let places = [
            (
                Hive::CurrentUser,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\DefaultIcon",
            ),
            (Hive::ClassesRoot, r"CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\DefaultIcon"),
        ];
        let loc = places
            .iter()
            .find_map(|&(hive, path)| RegKey::open(hive, path, false).and_then(|k| k.get_string(value)).filter(|v| !v.is_empty()))?;
        let (file, index) = split_icon_location(&expand_env(loc.trim_matches('"')));
        let big = extract_icon(&file, index, px)?;
        let bmp = Bitmap::from_hicon(big);
        unsafe {
            let _ = DestroyIcon(big);
        }
        bmp
    }

    /// True when every Recycle Bin is empty, false when any holds something, None if Windows cannot tell.
    pub fn recycle_bin_empty() -> Option<bool> {
        let mut q = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
        unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut q) }.ok()?;
        Some(q.i64NumItems == 0)
    }

    /// Explorer's "Copy as path" (Ctrl+Shift+C): the items' full paths in quotes, one per line.
    pub fn copy_as_path(names: &[String]) {
        let text = names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join("\r\n");
        // C# Clipboard.SetText("") threw (logged by the UI handler) and left the clipboard as it was.
        if text.is_empty() {
            Log::error(&"Copy as path: no items");
            return;
        }
        if !crate::forms::clipboard::set_text(&text) {
            // the clipboard is held by another program
            Log::error(&"Copy as path: the clipboard is held by another program");
        }
    }

    /// The item's display name in one of the shell's forms, or None.
    fn shell_name(parsing_name: &str, sigdn: SIGDN) -> Option<String> {
        let si: IShellItem = Shell32::create_item(parsing_name)?;
        let p = unsafe { si.GetDisplayName(sigdn) }.ok()?;
        if p.is_null() {
            return None;
        }
        let s = unsafe { p.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    }

    /// The name as Explorer puts it in its rename box (with the extension when it shows extensions).
    pub fn edit_name(parsing_name: &str, fallback: &str) -> String {
        // The C#'s literal 0x31001 is kept (the SDK's SIGDN_PARENTRELATIVEEDITING is 0x80031001); whatever the shell
        // makes of it, the result (or the fallback) is the C#'s.
        ShellOps::shell_name(parsing_name, SIGDN(0x31001) /* SIGDN_PARENTRELATIVEEDITING */).unwrap_or_else(|| fallback.to_string())
    }

    /// The item's name as Explorer shows it (extensions hidden or not, as the user set).
    pub fn display_name(parsing_name: &str) -> String {
        ShellOps::shell_name(parsing_name, SIGDN(0) /* SIGDN_NORMALDISPLAY */).unwrap_or_else(|| file_name_without_extension(parsing_name))
    }

    /// The item's icon or thumbnail at `px` pixels, as Explorer would draw it, or None.
    pub fn icon(parsing_name: &str, px: i32) -> Option<Bitmap> {
        if eq_ignore_case(parsing_name, ShellOps::RECYCLE_BIN_NAME)
            && let Some(bin) = ShellOps::recycle_bin_icon(px)
        {
            return Some(bin);
        }
        let f: IShellItemImageFactory = unsafe { SHCreateItemFromParsingName(&HSTRING::from(parsing_name), None) }.ok()?;
        // SIIGBF_BIGGERSIZEOK: a sharper bigger image is fine, it is scaled down when drawn.
        let hbmp = unsafe { f.GetImage(SIZE { cx: px, cy: px }, SIIGBF(0x1)) }.ok()?;
        if hbmp.is_invalid() {
            return None;
        }
        let bmp = ShellOps::from_hbitmap(hbmp);
        unsafe {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
        }
        bmp
    }

    /// Copies a 32-bit DIB section into a bitmap. The shell returns icons with straight (not premultiplied) alpha, so
    /// soft edges keep their full colour; reading them as premultiplied made those edges hard and bright. A bitmap
    /// whose colours never exceed their alpha may be premultiplied (some thumbnails), and is kept as is.
    pub(crate) fn from_hbitmap(hbmp: HBITMAP) -> Option<Bitmap> {
        let ds = match dib_info(hbmp) {
            Some(ds) if !ds.dsBm.bmBits.is_null() && ds.dsBm.bmBitsPixel == 32 => ds,
            _ => return Bitmap::from_hbitmap(hbmp),
        };
        let (w, h, stride) = (ds.dsBm.bmWidth, ds.dsBm.bmHeight, ds.dsBm.bmWidthBytes as isize);
        if w <= 0 || h <= 0 {
            return None;
        }
        let bottom_up = ds.dsBmih.biHeight > 0;
        let bits = ds.dsBm.bmBits as *const u8;
        let row = |y: i32| -> &[u32] { unsafe { std::slice::from_raw_parts(bits.offset(y as isize * stride) as *const u32, w as usize) } };
        let (any_alpha, straight) = alpha_kind((0..h).flat_map(|y| row(y).iter().copied()));
        let format = if straight || !any_alpha { PixelFormat::Format32bppArgb } else { PixelFormat::Format32bppPArgb };
        let bmp = Bitmap::try_new(w, h, format)?;
        {
            let lock = bmp.lock_bits(Rect::new(0, 0, w, h), ImageLockMode::WriteOnly, format)?;
            for y in 0..h {
                let src = row(if bottom_up { h - 1 - y } else { y });
                let dst = lock.row_mut(y);
                for (d, &s) in dst.iter_mut().zip(src) {
                    // No alpha at all: an old icon drawn opaque.
                    *d = if any_alpha { s } else { s | 0xFF00_0000 };
                }
            }
        }
        Some(bmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
        (a << 24) | (r << 16) | (g << 8) | b
    }

    #[test]
    fn clear_edge_black_clears_border_black_and_fades_the_rim() {
        // 5x5: a black frame, a dark rim ring at brightness 100 and a bright centre.
        let (w, h) = (5, 5);
        let mut px = vec![argb(255, 0, 0, 0); 25];
        for y in 1..4 {
            for x in 1..4 {
                px[y * 5 + x] = argb(255, 100, 40, 20);
            }
        }
        px[12] = argb(255, 250, 200, 10);
        ShellOps::clear_edge_black(&mut px, w, h);
        // The black frame is transparent now.
        for k in [0, 1, 2, 3, 4, 5, 9, 10, 14, 15, 19, 20, 21, 22, 23, 24] {
            assert_eq!(px[k], 0, "pixel {k}");
        }
        // Rim pixels keep their colour and take their brightest channel as alpha.
        assert_eq!(px[6], argb(100, 100, 40, 20));
        assert_eq!(px[8], argb(100, 100, 40, 20));
        // The centre touches no clear pixel: unchanged.
        assert_eq!(px[12], argb(255, 250, 200, 10));
    }

    #[test]
    fn clear_edge_black_keeps_enclosed_black_and_respects_the_threshold() {
        // 5x5 bright frame around a black middle: black not reached from the border stays.
        let mut px = vec![argb(255, 200, 200, 200); 25];
        px[12] = argb(255, 0, 0, 0);
        ShellOps::clear_edge_black(&mut px, 5, 5);
        assert_eq!(px[12], argb(255, 0, 0, 0));
        assert!(px.iter().all(|&p| p >> 24 == 255));
        // Max 8 still counts as black, 9 does not.
        let mut px = vec![argb(255, 8, 8, 8), argb(255, 9, 0, 0), argb(255, 0, 0, 0)];
        ShellOps::clear_edge_black(&mut px, 3, 1);
        assert_eq!(px[0], 0);
        assert_eq!(px[1], argb(9, 9, 0, 0));
        assert_eq!(px[2], 0);
    }

    #[test]
    fn menu_pixels_rules() {
        // Nothing readable: no alpha and all black.
        let mut px = vec![0u32; 4];
        assert!(!menu_pixels(&mut px, 2, 2));
        // Straight alpha is premultiplied with truncating integer maths.
        let mut px = vec![argb(128, 255, 100, 3), argb(0, 0, 0, 0), argb(255, 10, 20, 30), argb(128, 10, 10, 10)];
        assert!(menu_pixels(&mut px, 2, 2));
        assert_eq!(px[0], argb(128, 255 * 128 / 255, 100 * 128 / 255, 3 * 128 / 255));
        assert_eq!(px[2], argb(255, 10, 20, 30));
        // Already premultiplied (no colour above its alpha): kept as is.
        let mut px = vec![argb(128, 100, 50, 0), argb(255, 255, 0, 0)];
        let before = px.clone();
        assert!(menu_pixels(&mut px, 2, 1));
        assert_eq!(px, before);
        // No alpha but colours: made opaque; corners not black, so nothing cleared.
        let mut px = vec![argb(0, 50, 60, 70), argb(0, 0, 0, 0), argb(0, 1, 2, 3)];
        assert!(menu_pixels(&mut px, 3, 1));
        assert_eq!(px, vec![argb(255, 50, 60, 70), argb(255, 0, 0, 0), argb(255, 1, 2, 3)]);
        // No alpha, black corners: flattened onto black, so the edge black is cleared.
        let mut px = vec![0, argb(0, 200, 100, 50), 0];
        assert!(menu_pixels(&mut px, 3, 1));
        assert_eq!(px, vec![0, argb(200, 200, 100, 50), 0]);
    }

    #[test]
    fn icon_dib_holds_the_icon_premultiplied() {
        use windows::Win32::Graphics::Gdi::CreateBitmap;
        use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};
        crate::gfx::startup();
        // A 4x4 icon with straight alpha (as icons carry it): opaque red, half-transparent green, clear, opaque blue.
        let mut px = vec![argb(255, 200, 0, 0); 16];
        px[5] = argb(128, 0, 200, 0);
        px[6] = 0;
        px[15] = argb(255, 0, 0, 255);
        let color = ShellOps::to_dib(&px, 4, 4);
        let mask = unsafe { CreateBitmap(4, 4, 1, 1, None) };
        let ii = ICONINFO { fIcon: true.into(), hbmColor: color, hbmMask: mask, ..Default::default() };
        let icon = unsafe { CreateIconIndirect(&ii) }.unwrap();
        unsafe {
            let _ = DeleteObject(HGDIOBJ(color.0));
            let _ = DeleteObject(HGDIOBJ(mask.0));
        }
        let dib = ShellOps::icon_dib(icon, 4);
        unsafe {
            let _ = DestroyIcon(icon);
        }
        assert!(!dib.is_invalid());
        let ds = dib_info(dib).unwrap();
        let got = unsafe { std::slice::from_raw_parts(ds.dsBm.bmBits as *const u32, 16) }.to_vec();
        unsafe {
            let _ = DeleteObject(HGDIOBJ(dib.0));
        }
        // Drawn 1:1, premultiplied, top row first.
        assert_eq!(got[0], argb(255, 200, 0, 0));
        assert_eq!(got[5] >> 24, 128);
        assert_eq!((got[5] >> 8) & 255, 200 * 128 / 255);
        assert_eq!(got[6], 0);
        assert_eq!(got[15], argb(255, 0, 0, 255));
        assert!(ShellOps::icon_dib(icon, 0).is_invalid());
    }

    #[test]
    fn alpha_kind_tells_straight_from_premultiplied() {
        assert_eq!(alpha_kind([argb(0, 0, 0, 0)].into_iter()), (false, false));
        assert_eq!(alpha_kind([argb(0, 5, 0, 0)].into_iter()), (false, true));
        assert_eq!(alpha_kind([argb(100, 100, 99, 0)].into_iter()), (true, false));
        assert_eq!(alpha_kind([argb(100, 101, 0, 0)].into_iter()), (true, true));
    }

    #[test]
    fn icon_locations_split_like_csharp() {
        assert_eq!(split_icon_location(r"C:\Windows\System32\imageres.dll,-55"), (r"C:\Windows\System32\imageres.dll".into(), -55));
        assert_eq!(split_icon_location(r#""C:\x y\a.exe", 3"#), (r#""C:\x y\a.exe""#.trim_matches('"').into(), 3));
        assert_eq!(split_icon_location(r"C:\a.ico"), (r"C:\a.ico".into(), 0));
        // Not a number after the comma: the whole text is the file.
        assert_eq!(split_icon_location(r"C:\a,b.ico"), (r"C:\a,b.ico".into(), 0));
        // The comma must be past the second character.
        assert_eq!(split_icon_location("a,5"), ("a,5".into(), 0));
        assert_eq!(split_icon_location("ab,5"), ("ab".into(), 5));
    }

    #[test]
    fn display_name_fallback_is_the_file_name_without_extension() {
        assert_eq!(file_name_without_extension(r"C:\Users\A\Desktop\report.final.docx"), "report.final");
        assert_eq!(file_name_without_extension(r"C:\Users\A\Desktop\Folder"), "Folder");
        assert_eq!(file_name_without_extension(ShellOps::RECYCLE_BIN_NAME), ShellOps::RECYCLE_BIN_NAME);
        assert_eq!(file_name_without_extension("C:x.txt"), "x");
        assert_eq!(file_name_without_extension("a/b.c"), "b");
    }

    #[test]
    fn links_by_extension() {
        assert!(ShellOps::is_link(r"C:\x\App.LNK"));
        assert!(ShellOps::is_link(r"C:\x\site.url"));
        assert!(!ShellOps::is_link(r"C:\x\a.lnk.txt"));
    }

    #[test]
    fn to_dib_keeps_pixels() {
        crate::gfx::startup();
        let px = vec![argb(255, 1, 2, 3), argb(128, 4, 5, 6), 0, argb(10, 1, 1, 1)];
        let h = ShellOps::to_dib(&px, 2, 2);
        assert!(!h.is_invalid());
        let ds = dib_info(h).unwrap();
        assert_eq!((ds.dsBm.bmWidth, ds.dsBm.bmHeight, ds.dsBm.bmBitsPixel), (2, 2, 32));
        let got = unsafe { std::slice::from_raw_parts(ds.dsBm.bmBits as *const u32, 4) };
        assert_eq!(got, &px[..]);
        // Read back through alpha_copy: already premultiplied, so the same pixels.
        let copy = ShellOps::alpha_copy(h);
        assert!(!copy.is_invalid());
        let ds2 = dib_info(copy).unwrap();
        let got2 = unsafe { std::slice::from_raw_parts(ds2.dsBm.bmBits as *const u32, 4) };
        assert_eq!(got2, &px[..]);
        unsafe {
            let _ = DeleteObject(HGDIOBJ(h.0));
            let _ = DeleteObject(HGDIOBJ(copy.0));
        }
        assert!(ShellOps::to_dib(&px, 0, 2).is_invalid());
    }

    #[test]
    fn only_32bpp_dib_sections_are_read_as_32bpp() {
        use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection};
        crate::gfx::startup();
        let section = |bits: u16| -> HBITMAP {
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 3,
                    biHeight: 2,
                    biPlanes: 1,
                    biBitCount: bits,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut p = std::ptr::null_mut();
            unsafe { CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut p, None, 0) }.unwrap()
        };
        let free = |h: HBITMAP| unsafe {
            let _ = DeleteObject(HGDIOBJ(h.0));
        };
        let h32 = section(32);
        assert!(dib_bits_32(&dib_info(h32).unwrap()).is_some());
        free(h32);
        // A 24bpp section holds 3 rows of 12 bytes (padded), not 3 * 4 * 2: refused.
        let h24 = section(24);
        assert!(dib_bits_32(&dib_info(h24).unwrap()).is_none());
        free(h24);
        let h8 = section(8);
        assert!(dib_bits_32(&dib_info(h8).unwrap()).is_none());
        free(h8);
        // A device bitmap has no bits to read.
        let dev = unsafe { CreateBitmap(3, 2, 1, 32, None) };
        assert!(dib_bits_32(&dib_info(dev).unwrap()).is_none());
        free(dev);
    }

    #[test]
    fn from_hbitmap_reads_straight_alpha_top_down() {
        use windows::Win32::Graphics::Gdi::CreateDIBSection;
        crate::gfx::startup();
        // A bottom-up 2x2 DIB section, as the shell hands out: memory starts with the bottom row.
        let bottom_up = |rows_in_memory: [u32; 4]| -> HBITMAP {
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 2,
                    biHeight: 2,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let h = unsafe { CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0) }.unwrap();
            unsafe { std::ptr::copy_nonoverlapping(rows_in_memory.as_ptr(), bits as *mut u32, 4) };
            h
        };
        let free = |h: HBITMAP| unsafe {
            let _ = DeleteObject(HGDIOBJ(h.0));
        };
        // Straight alpha (a colour above its alpha): read as ARGB, so GetPixel gives it back unchanged, top row first.
        let h = bottom_up([argb(0, 0, 0, 0), argb(64, 0, 0, 200), argb(128, 255, 0, 0), argb(255, 0, 255, 0)]);
        let bmp = ShellOps::from_hbitmap(h).unwrap();
        assert_eq!(bmp.pixel_format(), PixelFormat::Format32bppArgb.gp());
        assert_eq!(bmp.get_pixel(0, 0), Color::from_argb(128, 255, 0, 0));
        assert_eq!(bmp.get_pixel(1, 0), Color::from_argb(255, 0, 255, 0));
        assert_eq!(bmp.get_pixel(1, 1), Color::from_argb(64, 0, 0, 200));
        free(h);
        // Premultiplied (no colour above its alpha): kept as PArgb.
        let h = bottom_up([argb(255, 1, 2, 3), argb(255, 1, 2, 3), argb(128, 100, 50, 0), argb(0, 0, 0, 0)]);
        let bmp = ShellOps::from_hbitmap(h).unwrap();
        assert_eq!(bmp.pixel_format(), PixelFormat::Format32bppPArgb.gp());
        free(h);
        // No alpha anywhere: an old opaque icon.
        let h = bottom_up([argb(0, 9, 9, 9), argb(0, 9, 9, 9), argb(0, 10, 20, 30), argb(0, 0, 0, 0)]);
        let bmp = ShellOps::from_hbitmap(h).unwrap();
        assert_eq!(bmp.get_pixel(0, 0), Color::from_argb(255, 10, 20, 30));
        assert_eq!(bmp.get_pixel(1, 0), Color::from_argb(255, 0, 0, 0));
        free(h);
    }
}
