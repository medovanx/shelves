//! WinForms `AllowDrop` + `OnDragEnter/Over/Leave/Drop`: an OLE `IDropTarget` registered for a window.
//!
//! windows-rs requires `#[implement]` objects to be `Send + Sync`, so the COM object only holds the window handle; each
//! call finds the window's Rust [`DropTarget`] in a UI-thread map (OLE calls drop targets on the thread that registered
//! them, the UI thread). Every call is wrapped in `app::guard`.
//!
//! WinForms handed handlers a wrapped `IDataObject`; here `e.data` is the raw shell data object, which is what the C#
//! forwarded to shell drop targets and the drop helper anyway.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT, IDropTarget, IDropTarget_Impl, RegisterDragDrop, RevokeDragDrop};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::core::{Ref, implement};

/// `DROPEFFECT` values (C# `DragDropEffects`).
pub const DROPEFFECT_NONE: u32 = 0;
pub const DROPEFFECT_COPY: u32 = 1;
pub const DROPEFFECT_MOVE: u32 = 2;
pub const DROPEFFECT_LINK: u32 = 4;

pub const MK_SHIFT: u32 = 4;
pub const MK_CONTROL: u32 = 8;

/// C# `DragEventArgs`. `x`/`y` are screen coordinates; set `effect` to answer.
pub struct DragEventArgs {
    /// The dragged data (drag-over gets the one drag-enter brought, as WinForms gave it).
    pub data: Option<IDataObject>,
    pub key_state: u32,
    pub x: i32,
    pub y: i32,
    /// C# `AllowedEffect`: what the source allows (DROPEFFECT bits).
    pub allowed_effect: u32,
    /// C# `Effect`: what the target will do (DROPEFFECT bits).
    pub effect: Cell<u32>,
}

/// A window that takes drops (C# overrides of `OnDragEnter`, `OnDragOver`, `OnDragLeave`, `OnDragDrop`).
pub trait DropTarget {
    fn on_drag_enter(&self, e: &DragEventArgs);
    fn on_drag_over(&self, e: &DragEventArgs);
    fn on_drag_leave(&self);
    fn on_drag_drop(&self, e: &DragEventArgs);
}

thread_local! {
    static TARGETS: RefCell<HashMap<isize, Weak<dyn DropTarget>>> = RefCell::new(HashMap::new());
    static CURRENT_DATA: RefCell<HashMap<isize, IDataObject>> = RefCell::new(HashMap::new());
}

/// C# `AllowDrop = true` for a made window: registers `target` (kept weakly) for drops on `hwnd`.
pub fn register(hwnd: HWND, target: Weak<dyn DropTarget>) -> windows::core::Result<()> {
    TARGETS.with(|t| t.borrow_mut().insert(hwnd.0 as isize, target));
    let com: IDropTarget = DropTargetCom { hwnd: hwnd.0 as isize }.into();
    unsafe { RegisterDragDrop(hwnd, &com) }
}

/// Undoes [`register`] (call before the window is destroyed, e.g. in `on_handle_destroyed`).
pub fn revoke(hwnd: HWND) {
    TARGETS.with(|t| t.borrow_mut().remove(&(hwnd.0 as isize)));
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

fn target(hwnd: isize) -> Option<Rc<dyn DropTarget>> {
    TARGETS.with(|t| t.borrow().get(&hwnd).and_then(|w| w.upgrade()))
}

#[implement(IDropTarget)]
struct DropTargetCom {
    hwnd: isize,
}

impl DropTargetCom_Impl {
    fn call(&self, data: Option<IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT, which: u8) {
        let data = match (which, data) {
            (0, Some(d)) => {
                CURRENT_DATA.with(|c| c.borrow_mut().insert(self.hwnd, d.clone()));
                Some(d)
            }
            (1, None) => CURRENT_DATA.with(|c| c.borrow().get(&self.hwnd).cloned()),
            (2, d) => {
                CURRENT_DATA.with(|c| c.borrow_mut().remove(&self.hwnd));
                d
            }
            (_, d) => d,
        };
        let allowed = if effect.is_null() { 0 } else { unsafe { (*effect).0 } };
        let e = DragEventArgs { data, key_state: keys.0, x: pt.x, y: pt.y, allowed_effect: allowed, effect: Cell::new(DROPEFFECT_NONE) };
        let answered = super::app::guard(|| {
            let Some(t) = target(self.hwnd) else { return false };
            match which {
                0 => t.on_drag_enter(&e),
                1 => t.on_drag_over(&e),
                _ => t.on_drag_drop(&e),
            }
            true
        })
        .unwrap_or(false);
        if !effect.is_null() {
            unsafe { *effect = DROPEFFECT(if answered { e.effect.get() } else { DROPEFFECT_NONE }) };
        }
    }
}

impl IDropTarget_Impl for DropTargetCom_Impl {
    fn DragEnter(
        &self,
        pdataobj: Ref<IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        self.call(pdataobj.cloned(), grfkeystate, pt, pdweffect, 0);
        Ok(())
    }
    fn DragOver(&self, grfkeystate: MODIFIERKEYS_FLAGS, pt: &POINTL, pdweffect: *mut DROPEFFECT) -> windows::core::Result<()> {
        self.call(None, grfkeystate, pt, pdweffect, 1);
        Ok(())
    }
    fn DragLeave(&self) -> windows::core::Result<()> {
        CURRENT_DATA.with(|c| c.borrow_mut().remove(&self.hwnd));
        super::app::guard(|| {
            if let Some(t) = target(self.hwnd) {
                t.on_drag_leave();
            }
        });
        Ok(())
    }
    fn Drop(
        &self,
        pdataobj: Ref<IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        self.call(pdataobj.cloned(), grfkeystate, pt, pdweffect, 2);
        Ok(())
    }
}
