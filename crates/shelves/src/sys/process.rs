//! `System.Diagnostics.Process` / `System.Threading.Mutex` / `WindowsPrincipal` pieces the app uses.

use std::path::Path;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenMutexW, OpenProcessToken, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE,
    WaitForSingleObject,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjects, QS_ALLINPUT, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR};

/// C# `System.Threading.Mutex` (named), released and closed on drop.
pub struct NamedMutex {
    handle: HANDLE,
    owned: bool,
}

/// How a wait for a [`NamedMutex`] ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MutexWait {
    /// We own it now.
    Acquired,
    /// The previous owner died holding it (C# `AbandonedMutexException`): we own it now.
    Abandoned,
    /// Someone else still holds it.
    TimedOut,
}

impl NamedMutex {
    /// C# `new Mutex(false, name)`: opens or creates the mutex without taking it.
    pub fn new(name: &str) -> Option<NamedMutex> {
        let h = unsafe { CreateMutexW(None, false, &HSTRING::from(name)) }.ok()?;
        Some(NamedMutex { handle: h, owned: false })
    }
    /// C# `Mutex.TryOpenExisting(name, out _)`: true when some process created it.
    pub fn exists(name: &str) -> bool {
        match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(name)) } {
            Ok(h) => {
                unsafe {
                    let _ = CloseHandle(h);
                }
                true
            }
            Err(_) => false,
        }
    }
    /// C# `WaitOne(timeout)`.
    pub fn wait(&mut self, timeout_ms: u32) -> MutexWait {
        let r = unsafe { WaitForSingleObject(self.handle, timeout_ms) };
        if r == WAIT_OBJECT_0 {
            self.owned = true;
            MutexWait::Acquired
        } else if r == WAIT_ABANDONED {
            self.owned = true;
            MutexWait::Abandoned
        } else {
            let _ = WAIT_TIMEOUT;
            MutexWait::TimedOut
        }
    }
}

impl Drop for NamedMutex {
    fn drop(&mut self) {
        unsafe {
            if self.owned {
                let _ = ReleaseMutex(self.handle);
            }
            let _ = CloseHandle(self.handle);
        }
    }
}

/// C# `Process.Start(exe, args)`: false if it could not start.
pub fn start(exe: &Path, args: &[&str]) -> bool {
    std::process::Command::new(exe).args(args).spawn().is_ok()
}

/// C# `Process.Start(new ProcessStartInfo(target) { UseShellExecute = true })`: opens a URL, file or folder.
pub fn shell_open(target: &str) -> bool {
    let file = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info).is_ok() }
}

/// C# `Process.Start(new ProcessStartInfo(exe, args) { UseShellExecute = true, Verb = "runas" })` + `WaitForExit()`:
/// asks for admin rights (UAC) and waits for the child, pumping messages meanwhile (the C# blocked the UI thread,
/// which starved the mouse hook). Returns the exit code, or None when refused (ERROR_CANCELLED) or failed.
pub fn run_elevated_and_wait(exe: &Path, args: &str) -> Option<u32> {
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(args);
    let verb = HSTRING::from("runas");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).ok()?;
        let h = info.hProcess;
        if h.is_invalid() {
            return None;
        }
        loop {
            let r = MsgWaitForMultipleObjects(Some(&[h]), false, INFINITE, QS_ALLINPUT);
            if r == WAIT_OBJECT_0 {
                break;
            }
            crate::forms::app::do_events();
        }
        let mut code = 1u32;
        let _ = GetExitCodeProcess(h, &mut code);
        let _ = CloseHandle(h);
        Some(code)
    }
}

/// C# `WindowsPrincipal.IsInRole(Administrator)` as UAC makes it: true only when this process runs elevated.
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut e as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && e.TokenIsElevated != 0
    }
}

/// Connects stdout/stderr to the console the app was started from, so the dev command lines that print
/// (`--drop-test`) show their output there (the exe is a GUI-subsystem program, as the C# WinExe was).
pub fn attach_parent_console() -> bool {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS).is_ok() }
}
