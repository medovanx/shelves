//! `DesktopItem` and `DesktopView`.

use crate::common::{CiSet, Pt, ci_set};
use crate::desktop::shell_com::{
    IFolderView2, IServiceProvider, IShellBrowser, IShellFolder, IShellView, IShellWindows, ITEMIDLIST, Pidl, SID_STopLevelBrowser, STRRET,
    Shell32, ShellWindows,
};
use crate::gfx::{Point, Rect, Size};
use crate::interop::native::Native;
use crate::services::Log;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, IDispatch};
use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_ACCESS_RIGHTS};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Controls::{LVHITTESTINFO, LVITEMW};
use windows::Win32::UI::Shell::{FOLDERVIEWMODE, SHGDN_FORPARSING, SVGIO_ALLVIEW, SWC_DESKTOP, SWFO_NEEDDISPATCH};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, SEND_MESSAGE_TIMEOUT_FLAGS, SendMessageTimeoutW};
use windows::core::{BOOL, Interface, PWSTR};

/// One icon on Explorer's desktop (C# `sealed record DesktopItem(string Name, int Index, Pt Pos)`).
///
/// `name` is the SHGDN_FORPARSING parsing name (a full path, or `::{CLSID}` for virtual items); `index` is the
/// IFolderView2 index, which the app treats as the SysListView32 index; `pos` is the list-view position.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct DesktopItem {
    pub name: String,
    pub index: i32,
    pub pos: Pt,
}

/// Explorer's desktop icons, read through the shell's IFolderView2 and moved through the desktop list view's own
/// messages (IFolderView's SelectAndPositionItems does not stick on current Windows). Hiding an icon parks it far off
/// screen; Explorer's F5 or a restart brings it back, and `IconKeeper` parks it again.
///
/// Shared as `Rc<DesktopView>` (app, keeper, layers, shelves). COM proxies are cloned out of their `RefCell` before
/// every call (the call pumps messages; see the reentrancy rule).
pub struct DesktopView {
    pub(crate) view: RefCell<Option<IFolderView2>>,
    pub(crate) folder: RefCell<Option<IShellFolder>>,
    /// Explorer's process handle (VM_OPERATION | VM_READ | VM_WRITE).
    pub(crate) process: Cell<HANDLE>,
    /// Remote 64-byte buffer in Explorer for POINT/RECT/LVHITTESTINFO messages.
    pub(crate) buffer: Cell<usize>,
    /// Remote LVITEMW + 1024-byte text buffer in Explorer.
    pub(crate) text_buffer: Cell<usize>,
    pub(crate) list_view: Cell<HWND>,
    pub(crate) def_view: Cell<HWND>,
    pub(crate) spacing: Cell<Size>,
}

// List-view messages (SysListView32), sent across to Explorer.
const LVM_GETITEMCOUNT: u32 = 0x1004;
const LVM_GETNEXTITEM: u32 = 0x100C;
const LVM_GETITEMRECT: u32 = 0x100E;
const LVM_SETITEMPOSITION: u32 = 0x100F;
const LVM_GETITEMPOSITION: u32 = 0x1010;
const LVM_HITTEST: u32 = 0x1012;
const LVM_GETITEMTEXTW: u32 = 0x1073;
const LVM_CANCELEDITLABEL: u32 = 0x10B3;
/// The failure sentinel of `send` (timeout or a hung/missing list view).
const SEND_FAILED: isize = -2;

/// C# `(IntPtr)(((p.Y & 0xFFFF) << 16) | (p.X & 0xFFFF))`: MAKELPARAM of the 16-bit coordinates, computed as a C#
/// int and sign-extended into the pointer-sized lParam.
fn pos_lparam(p: Pt) -> isize {
    (((p.y & 0xFFFF) << 16) | (p.x & 0xFFFF)) as isize
}

/// C# `(IntPtr)index`: the int sign-extended into the pointer-sized wParam.
fn index_wparam(i: i32) -> usize {
    i as isize as usize
}

impl DesktopView {
    pub const FWF_AUTOARRANGE: u32 = 0x1;
    pub const FWF_SNAPTOGRID: u32 = 0x4;
    /// "Show desktop icons" off (C# used the literal 0x1000).
    pub const FWF_NOICONS: u32 = 0x1000;

    /// The off-screen spot for the n-th hidden icon. Each gets its own, a grid cell apart, because with "Align icons
    /// to grid" on Explorer spreads icons that share a spot back onto the screen. Stays inside the 16-bit range the
    /// list view accepts, and at or past 20000 so `is_parked` knows it.
    pub fn park_slot(n: i32, spacing: Size) -> Pt {
        let w = spacing.width.max(40);
        let h = spacing.height.max(40);
        let per_row = ((32000 - 20000) / w).max(1);
        Pt { x: 20000 + (n % per_row) * w, y: 20000 + (n / per_row) * h }
    }

    /// True for a parked (hidden) position.
    pub fn is_parked(p: Pt) -> bool {
        p.x >= 20000 || p.y >= 20000
    }

    /// Not attached; spacing defaults to 76 x 103.
    pub fn new() -> DesktopView {
        DesktopView {
            view: RefCell::new(None),
            folder: RefCell::new(None),
            process: Cell::new(HANDLE::default()),
            buffer: Cell::new(0),
            text_buffer: Cell::new(0),
            list_view: Cell::new(HWND::default()),
            def_view: Cell::new(HWND::default()),
            spacing: Cell::new(Size::new(76, 103)),
        }
    }

    /// C# `ListView`: the desktop's SysListView32 (zero when detached).
    pub fn list_view(&self) -> HWND {
        self.list_view.get()
    }
    /// C# `DefView`: SHELLDLL_DefView (zero when detached).
    pub fn def_view(&self) -> HWND {
        self.def_view.get()
    }
    /// C# `Spacing`: the icon grid spacing (76 x 103 until read).
    pub fn spacing(&self) -> Size {
        self.spacing.get()
    }
    /// C# `Attached`: a view and a live list-view window.
    pub fn attached(&self) -> bool {
        self.view.borrow().is_some() && Native::is_window(self.list_view.get())
    }

    /// The view proxy, cloned out of its cell (AddRef) so no borrow is held across the cross-process call.
    fn view_proxy(&self) -> Option<IFolderView2> {
        self.view.borrow().clone()
    }

    /// Finds the desktop view. False while Explorer is not running (or still starting).
    pub fn attach(&self) -> bool {
        self.detach();
        // The shell half. Every call here is a cross-process call into Explorer, which runs our messages while it
        // waits; nothing is stored until the end, so a nested attach (a timer inside a wait) cannot be overwritten
        // half-way.
        let shell = (|| -> windows::core::Result<(IFolderView2, IShellFolder)> {
            unsafe {
                let sw: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
                let mut loc = VARIANT::default(); // 0 = CSIDL_DESKTOP
                (*loc.Anonymous.Anonymous).vt = VT_I4;
                (*loc.Anonymous.Anonymous).Anonymous.lVal = 0;
                let root = VARIANT::default(); // VT_EMPTY
                let mut hwnd = 0i32;
                // With no desktop yet (Explorer not running, or still starting) this answers S_FALSE and no
                // dispatch, which arrives here as an error.
                let disp: IDispatch = sw.FindWindowSW(&loc, &root, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
                let sp: IServiceProvider = disp.cast()?;
                let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser)?;
                let sv = browser.QueryActiveShellView()?;
                let view: IFolderView2 = sv.cast()?;
                // The merged desktop folder (user and public desktops).
                let folder: IShellFolder = view.GetFolder()?;
                Ok((view, folder))
            }
        })();
        let (view, folder) = match shell {
            Ok(v) => v,
            Err(e) => {
                Log::error_debug(&e);
                self.detach();
                return false;
            }
        };
        let mut sp = POINT::default();
        let spacing_ok = unsafe { view.GetSpacing(&mut sp) };
        if let Err(e) = spacing_ok {
            Log::error_debug(&e);
            self.detach();
            return false;
        }
        if sp.x > 0 && sp.y > 0 {
            self.spacing.set(Size::new(sp.x, sp.y));
        }

        let list_view = DesktopView::find_list_view();
        if list_view.is_invalid() {
            self.detach();
            return false;
        }
        // Whatever a nested attach stored while the calls above waited is let go before this one's is kept.
        self.detach();
        *self.view.borrow_mut() = Some(view);
        *self.folder.borrow_mut() = Some(folder);
        self.list_view.set(list_view);
        self.def_view.set(Native::get_parent(list_view));
        let (_, pid) = Native::window_thread_process_id(list_view);
        // VM_OPERATION | VM_READ | VM_WRITE
        let process = unsafe { OpenProcess(PROCESS_ACCESS_RIGHTS(0x0008 | 0x0010 | 0x0020), false, pid) }.unwrap_or_default();
        self.process.set(process);
        // C# quirk kept: when the process cannot be opened or the memory not allocated, this returns false but stays
        // attached (view and list view set), so the reads that need the buffers degrade instead.
        let alloc = |size: usize| -> usize {
            if process.is_invalid() {
                return 0;
            }
            unsafe { VirtualAllocEx(process, None, size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize }
        };
        self.buffer.set(alloc(64));
        // An LVITEM (first 128 bytes) and its text (the rest), for reading icon labels.
        self.text_buffer.set(alloc(128 + 1024));
        self.buffer.get() != 0
    }

    /// The desktop's SysListView32: under Progman, or under a WorkerW on older builds.
    pub(crate) fn find_list_view() -> HWND {
        let progman = Native::find_window("Progman");
        // As in C#, a missing Progman (zero) searches the top-level windows instead.
        let mut dv = Native::find_window_ex(progman, HWND::default(), "SHELLDLL_DefView");
        if dv.is_invalid() {
            unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
                crate::forms::guard(|| {
                    if Native::class_of(h) != "WorkerW" {
                        return BOOL(1);
                    }
                    let found = Native::find_window_ex(h, HWND::default(), "SHELLDLL_DefView");
                    unsafe { *(l.0 as *mut HWND) = found };
                    BOOL(found.is_invalid() as i32)
                })
                .unwrap_or(BOOL(0))
            }
            unsafe {
                let _ = EnumWindows(Some(each), LPARAM(&mut dv as *mut HWND as isize));
            }
        }
        if dv.is_invalid() { HWND::default() } else { Native::find_window_ex(dv, HWND::default(), "SysListView32") }
    }

    /// Releases the view, frees Explorer-side buffers, closes the process handle.
    pub fn detach(&self) {
        let process = self.process.get();
        let buffer = self.buffer.replace(0);
        if buffer != 0 {
            unsafe {
                let _ = VirtualFreeEx(process, buffer as *mut _, 0, MEM_RELEASE);
            }
        }
        let text = self.text_buffer.replace(0);
        if text != 0 {
            unsafe {
                let _ = VirtualFreeEx(process, text as *mut _, 0, MEM_RELEASE);
            }
        }
        if !process.is_invalid() {
            unsafe {
                let _ = CloseHandle(process);
            }
            self.process.set(HANDLE::default());
        }
        // Taken out first: dropping a proxy releases it (a call into Explorer).
        let view = self.view.borrow_mut().take();
        let folder = self.folder.borrow_mut().take();
        drop(view);
        drop(folder);
        self.list_view.set(HWND::default());
        self.def_view.set(HWND::default());
    }
    /// C# `Dispose()` (= Detach).
    pub fn dispose(&self) {
        self.detach();
    }
    /// The desktop's view as an IShellView, for its background menu.
    pub fn shell_view(&self) -> Option<IShellView> {
        self.view_proxy()?.cast::<IShellView>().ok()
    }
    /// The size Explorer draws desktop icons at (View, Large/Medium/Small, or Ctrl+wheel), in pixels.
    pub fn icon_size(&self) -> i32 {
        let Some(view) = self.view_proxy() else { return 0 };
        let mut mode = FOLDERVIEWMODE::default();
        let mut size = 0i32;
        match unsafe { view.GetViewModeAndIconSize(&mut mode, &mut size) } {
            Ok(()) => size,
            Err(_) => 0,
        }
    }
    /// Has Explorer save the icon positions it holds now. Moves made through list-view messages are only in its list
    /// until it saves; a Refresh (or a restart) reloads what was saved, undoing them.
    pub fn save_state(&self) {
        if let Some(sv) = self.shell_view()
            && let Err(e) = unsafe { sv.SaveViewState() }
        {
            Log::error_debug(&e);
        }
    }
    /// Ends an in-place rename Explorer started (after "New folder" it waits for a name in its own list).
    pub fn cancel_edit(&self) {
        if !self.list_view.get().is_invalid() {
            self.send(LVM_CANCELEDITLABEL, 0, 0, 1000);
        }
    }
    /// The desktop's shell folder (user and public desktops merged), for context menus and drags.
    pub fn folder(&self) -> Option<IShellFolder> {
        self.folder.borrow().clone()
    }
    /// Every desktop icon with its parsing name and list-view position.
    pub fn items(&self) -> Vec<DesktopItem> {
        let mut list = Vec::new();
        let (Some(view), Some(folder)) = (self.view_proxy(), self.folder()) else { return list };
        let r = (|| -> windows::core::Result<()> {
            let n = unsafe { view.ItemCount(SVGIO_ALLVIEW) }?;
            for i in 0..n {
                // Freed when it drops, whatever happens below.
                let pidl = unsafe { Pidl::from_raw(view.Item(i)?) };
                let pt = unsafe { view.GetItemPosition(pidl.as_ptr()) }?;
                let name = DesktopView::name_in(&folder, pidl.as_ptr())?;
                list.push(DesktopItem { name, index: i, pos: Pt { x: pt.x, y: pt.y } });
            }
            Ok(())
        })();
        // A failure part-way (Explorer restarting) logs and keeps what was read.
        if let Err(e) = r {
            Log::error_debug(&e);
        }
        list
    }
    /// Child pidls (relative to `folder`) for the named items (freed when dropped; C# freed them with `Free`).
    ///
    /// In view order, not in `names` order; names not found are missing. The C# let a COM failure propagate to the UI
    /// action (which was abandoned and logged): here it logs and returns none.
    pub fn pidls(&self, names: &[String]) -> Vec<Pidl> {
        let mut want: CiSet = ci_set(names.iter().map(String::as_str));
        let mut res = Vec::new();
        let Some(view) = self.view_proxy() else { return res };
        let folder = self.folder();
        let r = (|| -> windows::core::Result<()> {
            let n = unsafe { view.ItemCount(SVGIO_ALLVIEW) }?;
            let mut i = 0;
            while i < n && !want.is_empty() {
                let pidl = unsafe { Pidl::from_raw(view.Item(i)?) };
                let name = match &folder {
                    Some(f) => DesktopView::name_in(f, pidl.as_ptr())?,
                    None => return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_POINTER)),
                };
                // A match is kept; any other is freed as it drops.
                if want.remove(&name).is_some() {
                    res.push(pidl);
                }
                i += 1;
            }
            Ok(())
        })();
        match r {
            Ok(()) => res,
            Err(e) => {
                Log::error_debug(&e);
                Vec::new()
            }
        }
    }
    /// C# `NameOf`: the folder's SHGDN_FORPARSING name for a child pidl (the C# threw on failure).
    fn name_in(folder: &IShellFolder, pidl: *const ITEMIDLIST) -> windows::core::Result<String> {
        let mut sr = STRRET::default();
        unsafe { folder.GetDisplayNameOf(pidl, SHGDN_FORPARSING, &mut sr) }?;
        Ok(Shell32::strret_to_string(&mut sr, pidl).unwrap_or_default())
    }
    /// C# `Count`: LVM_GETITEMCOUNT (0 when detached, -2 when Explorer did not answer).
    pub fn count(&self) -> i32 {
        if self.list_view.get().is_invalid() { 0 } else { self.send(LVM_GETITEMCOUNT, 0, 0, 1000) as i32 }
    }
    /// Positions of every list-view item, fast (no COM), for spotting icons Explorer put back.
    ///
    /// A count Explorer did not answer (-2) reads as no items (the C# threw an OverflowException there).
    pub fn positions(&self) -> Vec<Pt> {
        let n = self.count().max(0);
        (0..n).map(|i| self.position_of(i)).collect()
    }
    /// One item's list-view position (LVM_GETITEMPOSITION through the remote buffer).
    pub fn position_of(&self, index: i32) -> Pt {
        let buffer = self.buffer.get();
        if buffer == 0 {
            return Pt::default();
        }
        // The answer is not checked (as in C#): on a timeout the buffer still holds the last position read.
        self.send(LVM_GETITEMPOSITION, index_wparam(index), buffer as isize, 1000);
        let mut p = POINT::default();
        unsafe {
            let _ = ReadProcessMemory(self.process.get(), buffer as *const _, &mut p as *mut POINT as *mut _, 8, None);
        }
        Pt { x: p.x, y: p.y }
    }
    /// The label Explorer shows for the icon at a list-view index, read with plain list-view messages (no COM), or
    /// None if it cannot be read. Used to check an index still holds the icon it held at the last sync.
    pub fn label(&self, index: i32) -> Option<String> {
        let text_buffer = self.text_buffer.get();
        if text_buffer == 0 {
            return None;
        }
        let process = self.process.get();
        let item = LVITEMW { iSubItem: 0, pszText: PWSTR((text_buffer + 128) as *mut u16), cchTextMax: 511, ..Default::default() };
        unsafe {
            WriteProcessMemory(process, text_buffer as *const _, &item as *const LVITEMW as *const _, std::mem::size_of::<LVITEMW>(), None)
                .ok()?;
        }
        let len = self.send(LVM_GETITEMTEXTW, index_wparam(index), text_buffer as isize, 200);
        if len < 0 {
            return None;
        }
        let mut chars = vec![0u16; len.min(511) as usize];
        if !chars.is_empty() {
            unsafe {
                ReadProcessMemory(process, (text_buffer + 128) as *const _, chars.as_mut_ptr() as *mut _, chars.len() * 2, None).ok()?;
            }
        }
        Some(String::from_utf16_lossy(&chars))
    }
    /// List-view indices of the selected icons (the ones a drag carries).
    pub fn selected_indices(&self) -> HashSet<i32> {
        let mut res = HashSet::new();
        if self.list_view.get().is_invalid() {
            return res;
        }
        let mut i = -1i32;
        for _guard in 0..10000 {
            i = self.send(LVM_GETNEXTITEM, index_wparam(i), 2 /* LVNI_SELECTED */, 1000) as i32;
            if i < 0 {
                break;
            }
            res.insert(i);
        }
        res
    }
    /// Like `move_item` but does not wait for Explorer: the move is queued and applied as soon as Explorer's thread is
    /// free (while it handles a drop it answers nothing, so waiting on each move costs hundreds of ms).
    pub fn post_move(&self, index: i32, p: Pt) {
        let lv = self.list_view.get();
        if !lv.is_invalid() {
            Native::post_message(lv, LVM_SETITEMPOSITION, index_wparam(index), pos_lparam(p));
        }
    }
    /// C# `Move(index, p)`: LVM_SETITEMPOSITION through SendMessageTimeout.
    pub fn move_item(&self, index: i32, p: Pt) {
        self.send(LVM_SETITEMPOSITION, index_wparam(index), pos_lparam(p), 1000);
    }
    /// The item's bounds (icon and label) in list-view client coordinates, or None.
    pub fn bounds(&self, index: i32) -> Option<Rect> {
        self.item_rect(index, 0 /* LVIR_BOUNDS */)
    }
    /// One of the item's rectangles (0 bounds, 1 icon, 2 label) in list-view client coordinates, or None.
    ///
    /// A timeout (-2) reads as None (the C# took it for success and read whatever the buffer held).
    pub fn item_rect(&self, index: i32, code: i32) -> Option<Rect> {
        let buffer = self.buffer.get();
        if buffer == 0 {
            return None;
        }
        let process = self.process.get();
        let mut r = RECT { left: code, ..Default::default() };
        unsafe {
            let _ = WriteProcessMemory(process, buffer as *const _, &r as *const RECT as *const _, 16, None);
        }
        let res = self.send(LVM_GETITEMRECT, index_wparam(index), buffer as isize, 1000);
        if res == 0 || res == SEND_FAILED {
            return None;
        }
        unsafe {
            let _ = ReadProcessMemory(process, buffer as *const _, &mut r as *mut RECT as *mut _, 16, None);
        }
        Some(Rect::from_ltrb(r.left, r.top, r.right, r.bottom))
    }
    /// The item under a screen point, or -1 (empty desktop), using the list view's own hit test.
    pub fn hit_test(&self, screen: Point) -> i32 {
        let buffer = self.buffer.get();
        if buffer == 0 {
            return -1;
        }
        let mut p = POINT { x: screen.x, y: screen.y };
        unsafe {
            let _ = ScreenToClient(self.list_view.get(), &mut p);
        }
        let info = LVHITTESTINFO { pt: p, iItem: -1, ..Default::default() };
        unsafe {
            let _ = WriteProcessMemory(
                self.process.get(),
                buffer as *const _,
                &info as *const LVHITTESTINFO as *const _,
                std::mem::size_of::<LVHITTESTINFO>(),
                None,
            );
        }
        let r = self.send(LVM_HITTEST, 0, buffer as isize, 100);
        // -2: the call timed out
        if r == SEND_FAILED { -1 } else { r as i32 }
    }
    /// True while an icon's name is being edited on the desktop (a visible child Edit; no messages sent).
    pub fn renaming(&self) -> bool {
        let lv = self.list_view.get();
        if lv.is_invalid() {
            return false;
        }
        let e = Native::find_window_ex(lv, HWND::default(), "Edit");
        !e.is_invalid() && Native::is_window_visible(e)
    }
    /// The list view's top-left on screen; item positions are relative to it.
    pub fn origin(&self) -> Point {
        let mut p = POINT::default();
        unsafe {
            let _ = ClientToScreen(self.list_view.get(), &mut p);
        }
        Point::new(p.x, p.y)
    }
    /// IFolderView2::GetCurrentFolderFlags (0 when detached).
    pub fn folder_flags(&self) -> u32 {
        let Some(view) = self.view_proxy() else { return 0 };
        unsafe { view.GetCurrentFolderFlags() }.unwrap_or(0)
    }
    /// IFolderView2::SetCurrentFolderFlags(mask, flags).
    pub fn set_folder_flags(&self, mask: u32, flags: u32) {
        let Some(view) = self.view_proxy() else { return };
        if let Err(e) = unsafe { view.SetCurrentFolderFlags(mask, flags) } {
            Log::error_debug(&e);
        }
    }
    /// SendMessageTimeout(SMTO_ABORTIFHUNG) to the list view; -2 on timeout or failure.
    ///
    /// While it waits, this thread still runs messages other threads send to its windows.
    pub(crate) fn send(&self, msg: u32, w: usize, l: isize, timeout_ms: u32) -> isize {
        let mut r = 0usize;
        let ok = unsafe {
            SendMessageTimeoutW(
                self.list_view.get(),
                msg,
                WPARAM(w),
                LPARAM(l),
                SEND_MESSAGE_TIMEOUT_FLAGS(0x2), // SMTO_ABORTIFHUNG
                timeout_ms,
                Some(&mut r),
            )
        };
        if ok.0 != 0 { r as isize } else { SEND_FAILED }
    }
}

impl Default for DesktopView {
    fn default() -> Self {
        DesktopView::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn park_slots_are_distinct_and_parked() {
        let s = Size::new(76, 103);
        let a = DesktopView::park_slot(0, s);
        let b = DesktopView::park_slot(1, s);
        assert_eq!(a, Pt { x: 20000, y: 20000 });
        assert_eq!(b, Pt { x: 20076, y: 20000 });
        // 12000 / 76 = 157 per row: the 157th wraps to the next row.
        assert_eq!(DesktopView::park_slot(157, s), Pt { x: 20000, y: 20103 });
        assert!(DesktopView::is_parked(a) && DesktopView::is_parked(Pt { x: 5, y: 20000 }));
        assert!(!DesktopView::is_parked(Pt { x: 19999, y: 19999 }));
        // Tiny spacing is raised to 40.
        assert_eq!(DesktopView::park_slot(1, Size::new(0, 0)), Pt { x: 20040, y: 20000 });
    }

    #[test]
    fn move_lparam_packs_16_bit_coordinates_like_csharp() {
        assert_eq!(pos_lparam(Pt { x: 10, y: 20 }), (20 << 16) | 10);
        // A parked spot stays positive in 16 bits each.
        assert_eq!(pos_lparam(Pt { x: 20000, y: 20103 }), (20103 << 16) | 20000);
        // Negative x keeps only its low word; y >= 0x8000 makes the C# int negative, sign-extended.
        assert_eq!(pos_lparam(Pt { x: -1, y: 0 }), 0xFFFF);
        assert_eq!(pos_lparam(Pt { x: 0, y: 0x8000 }), (0x8000_0000u32 as i32) as isize);
        assert!(pos_lparam(Pt { x: 0, y: -1 }) < 0);
        assert_eq!(index_wparam(-1), usize::MAX);
        assert_eq!(index_wparam(7), 7);
    }

    #[test]
    fn detached_view_degrades_quietly() {
        let v = DesktopView::new();
        assert!(!v.attached());
        assert_eq!(v.count(), 0);
        assert!(v.positions().is_empty());
        assert_eq!(v.position_of(3), Pt::default());
        assert_eq!(v.label(0), None);
        assert!(v.selected_indices().is_empty());
        assert_eq!(v.bounds(0), None);
        assert_eq!(v.hit_test(Point::new(5, 5)), -1);
        assert!(!v.renaming());
        assert!(v.items().is_empty());
        assert!(v.pidls(&["x".to_string()]).is_empty());
        assert_eq!(v.folder_flags(), 0);
        assert_eq!(v.icon_size(), 0);
        assert!(v.shell_view().is_none());
        v.detach();
        assert_eq!(v.spacing(), Size::new(76, 103));
    }
}
