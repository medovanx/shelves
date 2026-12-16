//! `System.IO.FileSystemWatcher` (non-recursive, the default filters FileName | DirectoryName | LastWrite, 8 KB
//! buffer): `ReadDirectoryChangesW` on a worker thread; events are handed to the UI thread, where the handler runs
//! (C# handlers ran on the thread pool and every one of them `BeginInvoke`d to the UI thread first, so this keeps
//! that order). A buffer overflow loses events silently, as the C# (no `Error` handler) did.

use crate::forms::app::{UiRef, ui_sender};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::core::HSTRING;

/// One change, with full paths (C# `FullPath`, `OldFullPath`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsEvent {
    Created(String),
    Deleted(String),
    Changed(String),
    Renamed { old: String, new: String },
}

/// The watcher's handler, owned by the UI thread and reached from the worker.
type FsHandler = Arc<UiRef<Rc<dyn Fn(FsEvent)>>>;

/// A running watcher; stops on drop (C# `Dispose`), without waiting for the worker: cancelling the read on a slow or
/// lost network share can take long, and the UI thread (with the low-level mouse hook) must not block meanwhile.
pub struct FolderWatcher {
    stop: Arc<Event>,
}

/// An event handle shared by the watcher and its worker, closed by whichever lets go last (so `SetEvent` never meets a
/// closed handle).
struct Event(HANDLE);
// SAFETY: the event handle is only signalled, waited on and closed.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// SAFETY: the directory handle is used by the worker alone, which closes it.
struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}

impl FolderWatcher {
    /// Starts watching `dir` (None when it does not exist or cannot be opened). `handler` runs on the UI thread.
    pub fn new(dir: &Path, handler: impl Fn(FsEvent) + 'static) -> Option<FolderWatcher> {
        if !dir.is_dir() {
            return None;
        }
        let handle = unsafe {
            CreateFileW(
                &HSTRING::from(dir.as_os_str()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .ok()?;
        let stop = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(e) => Arc::new(Event(e)),
            Err(_) => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return None;
            }
        };
        let handler: FsHandler = Arc::new(UiRef::new(Rc::new(handler)));
        let dir = dir.to_path_buf();
        let (h, s) = (SendHandle(handle), stop.clone());
        // Detached: the worker closes its own handles when it ends.
        std::thread::spawn(move || {
            let (h, s) = (h, s);
            watch(h.0, s.0, &dir, &handler);
            unsafe {
                let _ = CloseHandle(h.0);
            }
            drop(s);
            // The handler (and what it captured) belongs to the UI thread: hand the worker's reference back there, so
            // the last one is never dropped here, where `UiRef` would have to leak it.
            ui_sender().send(move || drop(handler));
        });
        Some(FolderWatcher { stop })
    }
}

impl Drop for FolderWatcher {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
    }
}

fn watch(dir_handle: HANDLE, stop: HANDLE, dir: &Path, handler: &FsHandler) {
    let Ok(io_event) = (unsafe { CreateEventW(None, true, false, None) }) else { return };
    let mut buf = vec![0u64; 8192 / 8];
    let mut pending_old: Option<String> = None;
    let sender = ui_sender();
    loop {
        let mut ov = OVERLAPPED { hEvent: io_event, ..Default::default() };
        let started = unsafe {
            ReadDirectoryChangesW(
                dir_handle,
                buf.as_mut_ptr() as *mut _,
                (buf.len() * 8) as u32,
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE,
                None,
                Some(&mut ov),
                None,
            )
        };
        if started.is_err() {
            break;
        }
        let r = unsafe { WaitForMultipleObjects(&[io_event, stop], false, INFINITE) };
        if r != WAIT_OBJECT_0 {
            unsafe {
                let _ = CancelIoEx(dir_handle, Some(&ov));
                let mut n = 0u32;
                let _ = GetOverlappedResult(dir_handle, &ov, &mut n, true);
            }
            break;
        }
        let mut n = 0u32;
        if unsafe { GetOverlappedResult(dir_handle, &ov, &mut n, false) }.is_err() {
            break;
        }
        if n == 0 {
            // Overflow: events were lost (C# raised Error, which the app did not handle).
            continue;
        }
        let base = buf.as_ptr() as *const u8;
        let mut offset = 0usize;
        loop {
            let info = unsafe { &*(base.add(offset) as *const FILE_NOTIFY_INFORMATION) };
            let len = info.FileNameLength as usize / 2;
            let name = unsafe { std::slice::from_raw_parts(info.FileName.as_ptr(), len) };
            let full = dir.join(String::from_utf16_lossy(name)).to_string_lossy().into_owned();
            let ev = match info.Action {
                FILE_ACTION_ADDED => Some(FsEvent::Created(full)),
                FILE_ACTION_REMOVED => Some(FsEvent::Deleted(full)),
                FILE_ACTION_MODIFIED => Some(FsEvent::Changed(full)),
                FILE_ACTION_RENAMED_OLD_NAME => {
                    pending_old = Some(full);
                    None
                }
                FILE_ACTION_RENAMED_NEW_NAME => Some(FsEvent::Renamed { old: pending_old.take().unwrap_or_default(), new: full }),
                _ => None,
            };
            if let Some(ev) = ev {
                let h = handler.clone();
                sender.send(move || (h.get())(ev));
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            offset += info.NextEntryOffset as usize;
        }
    }
    unsafe {
        let _ = CloseHandle(io_event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watcher_starts_and_stops_without_waiting_for_its_worker() {
        assert!(FolderWatcher::new(Path::new("Z:/no/such/folder/for/shelves"), |_| {}).is_none());
        let dir = std::env::temp_dir().join(format!("shelves-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let w = FolderWatcher::new(&dir, |_| {}).expect("watcher");
        let t = std::time::Instant::now();
        drop(w);
        assert!(t.elapsed() < std::time::Duration::from_secs(1));
        let _ = std::fs::remove_dir(&dir);
    }
}
