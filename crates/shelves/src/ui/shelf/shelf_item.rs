//! `ShelfItem`, `IconCache` and `DropNames`.

use crate::common::eq_ignore_case;
use crate::desktop::shell_com::{IDataObject, ITEMIDLIST};
use crate::desktop::shell_ops::ShellOps;
use crate::gfx::{Bitmap, Rect};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::Com::{CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, ReleaseStgMedium};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP, ILCombine, ILFree, SHGetNameFromIDList, SIGDN_DESKTOPABSOLUTEPARSING};
use windows::core::w;

/// One icon shown in a shelf: a desktop item, or a file in a portal's folder.
#[derive(Clone, Debug, PartialEq)]
pub struct ShelfItem {
    /// Parsing name: a full path, or ::{GUID} for virtual items such as the Recycle Bin.
    pub name: String,
    pub label: String,
    /// Where it is drawn, in shelf client coordinates (before scrolling).
    pub cell: Rect,
}

impl ShelfItem {
    pub fn new(name: &str, label: &str) -> ShelfItem {
        ShelfItem { name: name.to_string(), label: label.to_string(), cell: Rect::default() }
    }
}

/// An icon cache key: (name, px).
type IconKey = (String, i32);

thread_local! {
    /// Icons by (name, px), case-sensitive like the C# tuple key (`Dictionary<(string, int), Bitmap?>`).
    pub(crate) static ICONS: RefCell<HashMap<IconKey, Option<Rc<Bitmap>>>> = RefCell::new(HashMap::new());
    /// Labels by name, case-insensitive (C# `Dictionary<string, string>(OrdinalIgnoreCase)`).
    pub(crate) static LABELS: RefCell<shelves_core::compat::CiMap<String>> = RefCell::new(shelves_core::compat::CiMap::new());
}

/// Shell icons by name and size, loaded once (UI thread only).
pub struct IconCache;

impl IconCache {
    /// The cache key's name: C# `name.ToLowerInvariant()`.
    fn key(name: &str, px: i32) -> (String, i32) {
        (lower_invariant(name), px)
    }

    /// The item's icon at `px` (`ShellOps::icon`, the Recycle Bin by its real state), cached.
    pub fn get(name: &str, px: i32) -> Option<Rc<Bitmap>> {
        let key = Self::key(name, px);
        if let Some(hit) = ICONS.with(|c| c.borrow().get(&key).cloned()) {
            return hit;
        }
        // Not under a borrow: the shell call may run messages that read the cache.
        let bmp = ShellOps::icon(name, px).map(Rc::new);
        ICONS.with(|c| c.borrow_mut().insert(key, bmp.clone()));
        bmp
    }

    /// The item's display name (`ShellOps::display_name`), cached.
    pub fn label(name: &str) -> String {
        if let Some(l) = LABELS.with(|c| c.borrow().get(name).cloned()) {
            return l;
        }
        let l = ShellOps::display_name(name);
        LABELS.with(|c| c.borrow_mut().insert(name, l.clone()));
        l
    }

    /// Forgets one item (it changed on disk), or everything (None).
    pub fn forget(name: Option<&str>) {
        let Some(name) = name else {
            // Dropping the bitmaps disposes them (C# `b?.Dispose()`), once nothing else holds them.
            let old = ICONS.with(|c| std::mem::take(&mut *c.borrow_mut()));
            drop(old);
            LABELS.with(|c| c.borrow_mut().clear());
            return;
        };
        let removed: Vec<Option<Rc<Bitmap>>> = ICONS.with(|c| {
            let mut c = c.borrow_mut();
            let keys: Vec<(String, i32)> = c.keys().filter(|k| eq_ignore_case(&k.0, name)).cloned().collect();
            keys.iter().filter_map(|k| c.remove(k)).collect()
        });
        drop(removed);
        LABELS.with(|c| c.borrow_mut().remove(name));
    }
}

/// C# `ToLowerInvariant()`: each char by its simple lower-case mapping. Rust's `str::to_lowercase` uses the full
/// mappings (`\u{130}` becomes two chars, a final sigma depends on context), which would make a key that
/// `forget`'s ignore-case comparison with the name no longer matches.
pub(crate) fn lower_invariant(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii() {
                return c.to_ascii_lowercase();
            }
            let mut l = c.to_lowercase();
            match (l.next(), l.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
        .collect()
}

/// Reads the names of the items in a drag: real paths, and shell items such as the Recycle Bin.
pub struct DropNames;

impl DropNames {
    /// CF_HDROP paths, or the shell ID list (CIDA) turned into parsing names.
    pub fn from(data: &IDataObject) -> Vec<String> {
        let mut res = Vec::new();
        let shell_id_list = unsafe { RegisterClipboardFormatW(w!("Shell IDList Array")) } as u16;
        if shell_id_list != 0
            && let Some(bytes) = with_hglobal(data, shell_id_list, hglobal_bytes).flatten()
        {
            res.extend(Self::from_id_list(&bytes));
        }
        if res.is_empty()
            && let Some(files) = with_hglobal(data, CF_HDROP.0, |h| drop_files(HDROP(h.0)))
        {
            res.extend(files);
        }
        res
    }

    /// A CIDA: a count, offsets, the parent folder's pidl, then each item's pidl relative to it.
    pub(crate) fn from_id_list(cida: &[u8]) -> Vec<String> {
        let mut res = Vec::new();
        let Some((parent, children)) = cida_offsets(cida) else { return res };
        let base = cida.as_ptr();
        let parent = unsafe { base.add(parent) } as *const ITEMIDLIST;
        for off in children {
            // A child pidl that runs past the buffer is skipped like one ILCombine refuses.
            let Some(off) = off else { continue };
            let child = unsafe { base.add(off) } as *const ITEMIDLIST;
            let abs = unsafe { ILCombine(Some(parent), Some(child)) };
            if abs.is_null() {
                continue;
            }
            if let Ok(name) = unsafe { SHGetNameFromIDList(abs, SIGDN_DESKTOPABSOLUTEPARSING) }
                && !name.is_null()
            {
                // C# PtrToStringUni keeps unpaired surrogates; they become U+FFFD here rather than an empty name.
                res.push(String::from_utf16_lossy(unsafe { name.as_wide() }));
                unsafe { CoTaskMemFree(Some(name.0 as *const _)) };
            }
            unsafe { ILFree(Some(abs)) };
        }
        res
    }
}

/// The CIDA's parent pidl offset and its children's offsets (None for a child whose pidl does not fit in the
/// buffer), or None when the header itself is short (C#: under 8 bytes, or fewer offsets than the count says).
/// The C# trusted the offsets; they are checked here so a broken drag cannot make us read past the buffer.
pub(crate) fn cida_offsets(cida: &[u8]) -> Option<(usize, Vec<Option<usize>>)> {
    if cida.len() < 8 {
        return None;
    }
    let u32_at = |i: usize| u32::from_le_bytes([cida[i], cida[i + 1], cida[i + 2], cida[i + 3]]);
    let n = u32_at(0) as u64;
    if 8 + n * 4 > cida.len() as u64 {
        return None;
    }
    let offset = |i: usize| u32_at(4 + i * 4) as usize;
    let parent = offset(0);
    if !pidl_fits(cida, parent) {
        return None;
    }
    let children = (1..=n as usize).map(|i| Some(offset(i)).filter(|&o| pidl_fits(cida, o))).collect();
    Some((parent, children))
}

/// A pidl at `off`: a chain of SHITEMIDs (a u16 size each, at least 2) ended by a zero u16, all inside `buf`.
pub(crate) fn pidl_fits(buf: &[u8], off: usize) -> bool {
    let mut i = off;
    loop {
        if i.checked_add(2).is_none_or(|e| e > buf.len()) {
            return false;
        }
        let cb = u16::from_le_bytes([buf[i], buf[i + 1]]) as usize;
        if cb == 0 {
            return true;
        }
        if cb < 2 {
            return false;
        }
        i += cb;
    }
}

/// Gets a format of the data as an HGLOBAL and runs `f` on it before the medium is released.
fn with_hglobal<R>(data: &IDataObject, cf: u16, f: impl FnOnce(HGLOBAL) -> R) -> Option<R> {
    let fmt =
        FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    let mut medium = unsafe { data.GetData(&fmt) }.ok()?;
    let out = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        let h = unsafe { medium.u.hGlobal };
        if h.is_invalid() { None } else { Some(f(h)) }
    } else {
        None
    };
    unsafe { ReleaseStgMedium(&mut medium) };
    out
}

/// The bytes of an HGLOBAL (C# `MemoryStream.ToArray()` of the format's data).
fn hglobal_bytes(h: HGLOBAL) -> Option<Vec<u8>> {
    unsafe {
        let p = GlobalLock(h) as *const u8;
        if p.is_null() {
            return None;
        }
        let n = GlobalSize(h);
        let v = std::slice::from_raw_parts(p, n).to_vec();
        let _ = GlobalUnlock(h);
        Some(v)
    }
}

/// The paths of a CF_HDROP (C# `GetData(DataFormats.FileDrop) as string[]`).
fn drop_files(h: HDROP) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let n = DragQueryFileW(h, u32::MAX, None);
        for i in 0..n {
            let len = DragQueryFileW(h, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            let got = DragQueryFileW(h, i, Some(&mut buf)) as usize;
            out.push(String::from_utf16_lossy(&buf[..got.min(len)]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A CIDA with `n` items: header, then each pidl as given (raw bytes).
    fn cida(pidls: &[&[u8]]) -> Vec<u8> {
        let n = pidls.len() - 1;
        let mut v = Vec::new();
        v.extend((n as u32).to_le_bytes());
        let mut off = 4 + 4 * pidls.len();
        for p in pidls {
            v.extend((off as u32).to_le_bytes());
            off += p.len();
        }
        for p in pidls {
            v.extend_from_slice(p);
        }
        v
    }

    #[test]
    fn short_headers_give_nothing() {
        assert!(cida_offsets(&[]).is_none());
        assert!(cida_offsets(&[1, 0, 0, 0, 8, 0, 0]).is_none());
        // Count 2 needs 3 offsets (16 bytes).
        assert!(cida_offsets(&[2, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0]).is_none());
    }

    #[test]
    fn offsets_of_a_good_cida() {
        let desktop: &[u8] = &[0, 0];
        let item: &[u8] = &[4, 0, 0xAB, 0xCD, 0, 0];
        let v = cida(&[desktop, item, item]);
        let (parent, children) = cida_offsets(&v).unwrap();
        assert_eq!(parent, 16);
        assert_eq!(children, vec![Some(18), Some(24)]);
    }

    #[test]
    fn broken_pidls_are_refused() {
        // A child whose size runs past the end.
        let desktop: &[u8] = &[0, 0];
        let bad: &[u8] = &[40, 0, 1, 2];
        let v = cida(&[desktop, bad]);
        let (_, children) = cida_offsets(&v).unwrap();
        assert_eq!(children, vec![None]);
        // A size of 1 would never move on.
        assert!(!pidl_fits(&[1, 0, 0, 0], 0));
        assert!(pidl_fits(&[2, 0, 0, 0], 0));
        assert!(!pidl_fits(&[0], 0));
        assert!(!pidl_fits(&[0, 0], 5));
    }

    #[test]
    fn cache_keys_lower_each_char_simply() {
        assert_eq!(lower_invariant("C:\\Users\\A.TXT"), "c:\\users\\a.txt");
        // Final sigma stays a plain sigma, and the dotted capital I keeps itself (one char each).
        assert_eq!(lower_invariant("ΟΔΟΣ"), "οδοσ");
        assert_eq!(lower_invariant("\u{130}x"), "\u{130}x");
        assert!(eq_ignore_case(&lower_invariant("\u{130}STANBUL.lnk"), "\u{130}stanbul.LNK"));
    }

    #[test]
    fn empty_id_list_reads_nothing() {
        assert!(DropNames::from_id_list(&[0, 0, 0]).is_empty());
    }
}
