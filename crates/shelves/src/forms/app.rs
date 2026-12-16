//! The UI thread's runtime: `Application.Run`/`Exit`, `Control.BeginInvoke`, marshalling from worker threads,
//! the hidden top-level message window (timers, broadcasts, system events, tray callbacks) and the panic guard every
//! Windows callback runs inside.
//!
//! One UI thread (the main thread, STA): [`init`] must run on it before any window, timer or invoke.

use super::{system_events, timer, tray};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Controls::{ICC_STANDARD_CLASSES, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// Posted to the message window when callbacks are queued.
pub(crate) const WM_INVOKE: u32 = WM_APP + 0x101;
/// The tray icons' callback message.
pub(crate) const WM_TRAY: u32 = WM_APP + 0x102;

static MSG_HWND: AtomicIsize = AtomicIsize::new(0);
static REMOTE: Mutex<VecDeque<Box<dyn FnOnce() + Send>>> = Mutex::new(VecDeque::new());

/// A registered-message handler (`on_registered_message`).
type MessageHandler = Rc<dyn Fn(WPARAM, LPARAM)>;
/// `Progress`'s UI-thread handler.
type ProgressHandler<T> = Rc<dyn Fn(T)>;

thread_local! {
    static QUEUE: RefCell<VecDeque<Box<dyn FnOnce()>>> = const { RefCell::new(VecDeque::new()) };
    static REGISTERED: RefCell<Vec<(u32, MessageHandler)>> = const { RefCell::new(Vec::new()) };
    static DIALOGS: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
    static UI_THREAD: Cell<Option<ThreadId>> = const { Cell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// Sets up the UI thread: per-monitor v2 DPI awareness, OLE (drag and drop, clipboard, shell COM, STA), common
/// controls, GDI+, the window classes and the hidden message window. Call once, first thing in `main`.
pub fn init() -> windows::core::Result<()> {
    unsafe {
        // Also declared in the manifest; this covers a manifest-less test build.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_WIN95_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }
    crate::gfx::startup();
    UI_THREAD.with(|t| t.set(Some(std::thread::current().id())));
    super::control::register_classes();
    create_message_window()?;
    Ok(())
}

/// True on the UI thread (after [`init`]).
#[cfg(test)]
pub fn is_ui_thread() -> bool {
    UI_THREAD.with(|t| t.get()) == Some(std::thread::current().id())
}

fn create_message_window() -> windows::core::Result<()> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("ShelvesMessageWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(message_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // A real top-level window, not HWND_MESSAGE: broadcasts (TaskbarCreated, the Shelves.* messages from a second
        // launch, WM_SETTINGCHANGE, WM_DISPLAYCHANGE, WM_QUERYENDSESSION) only reach top-level windows.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Shelves.Messages"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        MSG_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        TASKBAR_CREATED.with(|t| t.set(RegisterWindowMessageW(w!("TaskbarCreated"))));
    }
    Ok(())
}

thread_local! {
    static TASKBAR_OWNER: Cell<isize> = const { Cell::new(0) };
}

/// The hidden window that owns every window shown with no taskbar button, as WinForms' `ShowInTaskbar = false` does.
/// Windows reports the activation of unowned top-level windows to the taskbar as an app becoming active; owned,
/// the shelves and desktop layers never take that role, so a click on an app's taskbar button still minimizes it.
pub fn taskbar_owner() -> HWND {
    let have = TASKBAR_OWNER.with(|o| o.get());
    if have != 0 {
        return HWND(have as *mut _);
    }
    let made = unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return HWND::default() };
        let class = w!("ShelvesTaskbarOwner");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(owner_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // WinForms' parking owner: a hidden captioned tool window.
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_WINDOWEDGE,
            class,
            PCWSTR::null(),
            WS_CAPTION | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    };
    let Ok(h) = made else { return HWND::default() };
    TASKBAR_OWNER.with(|o| o.set(h.0 as isize));
    h
}

/// The owner never closes on a WM_CLOSE from outside (`taskkill` without /F): its windows would go with it.
unsafe extern "system" fn owner_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_CLOSE {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// The hidden top-level window that owns timers, the tray icon and the invoke queue (C# `MessageWindow`/`Invoker`).
pub fn message_hwnd() -> HWND {
    HWND(MSG_HWND.load(Ordering::SeqCst) as *mut _)
}

/// C# `Application.Run(context)`: the message loop, until [`exit`] (`PostQuitMessage`). Messages for a window
/// registered with [`register_dialog`] go through `IsDialogMessageW` (Tab, Enter = accept, Esc = cancel).
pub fn run() -> i32 {
    let mut msg = MSG::default();
    loop {
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 == 0 || r.0 == -1 {
            break;
        }
        if dialog_message(&msg) {
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    msg.wParam.0 as i32
}

/// C# `Application.ExitThread()`'s last step: ends [`run`].
pub fn exit() {
    unsafe { PostQuitMessage(0) };
}

/// C# `Application.DoEvents()`: handles every message waiting now, then returns.
pub fn do_events() {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                PostQuitMessage(msg.wParam.0 as i32);
                break;
            }
            if dialog_message(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Runs a nested message loop until `done()` is true (or WM_QUIT arrives, which is re-posted).
#[cfg(test)]
pub fn modal_loop(mut done: impl FnMut() -> bool) {
    let mut msg = MSG::default();
    while !done() {
        unsafe {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 == 0 {
                PostQuitMessage(msg.wParam.0 as i32);
                return;
            }
            if r.0 == -1 {
                return;
            }
            if dialog_message(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn dialog_message(msg: &MSG) -> bool {
    if msg.hwnd.is_invalid() {
        return false;
    }
    let dialogs = DIALOGS.with(|d| d.borrow().clone());
    for d in dialogs {
        unsafe {
            if (d == msg.hwnd || IsChild(d, msg.hwnd).as_bool()) && IsDialogMessageW(d, msg).as_bool() {
                return true;
            }
        }
    }
    false
}

/// Routes a top-level window's keyboard messages through `IsDialogMessageW` (C# Form with AcceptButton/CancelButton
/// and Tab navigation). Unregistered automatically when the window is destroyed.
pub fn register_dialog(hwnd: HWND) {
    DIALOGS.with(|d| {
        let mut d = d.borrow_mut();
        if !d.contains(&hwnd) {
            d.push(hwnd);
        }
    });
}

pub fn unregister_dialog(hwnd: HWND) {
    DIALOGS.with(|d| d.borrow_mut().retain(|h| *h != hwnd));
}

/// C# `Control.BeginInvoke(action)` on the UI thread: always deferred (never runs inside the caller), first in first
/// out, ahead of WM_TIMER, and also run inside nested modal loops (menus, dialogs, COM calls).
pub fn invoke(f: impl FnOnce() + 'static) {
    QUEUE.with(|q| q.borrow_mut().push_back(Box::new(f)));
    post_wake();
}

fn post_wake() {
    let h = message_hwnd();
    if !h.is_invalid() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_INVOKE, WPARAM(0), LPARAM(0));
        }
    }
}

/// A handle worker threads use to run closures on the UI thread (C# `invoker.BeginInvoke` from a thread-pool thread,
/// or an `await` continuation). Cheap to clone; `Send + Sync`.
#[derive(Clone, Copy, Debug)]
pub struct UiSender;

impl UiSender {
    /// Queues `f` to run on the UI thread (dropped silently if the app already exited).
    pub fn send(&self, f: impl FnOnce() + Send + 'static) {
        REMOTE.lock().unwrap_or_else(|e| e.into_inner()).push_back(Box::new(f));
        let h = MSG_HWND.load(Ordering::SeqCst);
        if h != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(h as *mut _)), WM_INVOKE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// See [`UiSender`].
pub fn ui_sender() -> UiSender {
    UiSender
}

/// A value made on the UI thread that may travel through other threads but is only touched on the UI thread (to carry
/// `Rc`s and closures through [`spawn`]). Dropped off the UI thread it is leaked rather than dropped there.
pub struct UiRef<T> {
    value: std::mem::ManuallyDrop<T>,
    thread: ThreadId,
}

// SAFETY: the value is only reached through `get`/`into_inner`, which check the thread; Drop off-thread leaks it.
unsafe impl<T> Send for UiRef<T> {}
unsafe impl<T> Sync for UiRef<T> {}

impl<T> UiRef<T> {
    pub fn new(value: T) -> UiRef<T> {
        UiRef { value: std::mem::ManuallyDrop::new(value), thread: std::thread::current().id() }
    }
    /// The value; panics off the thread that made it.
    pub fn get(&self) -> &T {
        assert_eq!(std::thread::current().id(), self.thread, "UiRef used off the UI thread");
        &self.value
    }
    pub fn into_inner(self) -> T {
        assert_eq!(std::thread::current().id(), self.thread, "UiRef used off the UI thread");
        let mut me = std::mem::ManuallyDrop::new(self);
        unsafe { std::mem::ManuallyDrop::take(&mut me.value) }
    }
}

impl<T> Drop for UiRef<T> {
    fn drop(&mut self) {
        if std::thread::current().id() == self.thread {
            unsafe { std::mem::ManuallyDrop::drop(&mut self.value) };
        }
    }
}

/// C# `var r = await Task.Run(work); done(r);`: `work` runs on a new background thread, then `done` runs with its result
/// on the UI thread (later, from the message loop). If `work` panics (the panic hook logs it), `done` is not called but
/// is still dropped on the UI thread, so what it captured is freed; a caller that must hear about failures catches them
/// inside `work` (as `Updater` does).
pub fn spawn<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    let done = UiRef::new(Box::new(done) as Box<dyn FnOnce(T)>);
    let sender = ui_sender();
    std::thread::spawn(move || match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
        Ok(r) => sender.send(move || (done.into_inner())(r)),
        Err(_) => sender.send(move || drop(done)),
    });
}

/// C# `Progress<T>` made on the UI thread: `report` may be called from any thread; the handler runs on the UI thread.
pub struct Progress<T: Send + 'static> {
    handler: Arc<UiRef<ProgressHandler<T>>>,
}

impl<T: Send + 'static> Clone for Progress<T> {
    fn clone(&self) -> Self {
        Progress { handler: self.handler.clone() }
    }
}

impl<T: Send + 'static> Progress<T> {
    pub fn new(f: impl Fn(T) + 'static) -> Progress<T> {
        Progress { handler: Arc::new(UiRef::new(Rc::new(f) as Rc<dyn Fn(T)>)) }
    }
    pub fn report(&self, v: T) {
        let h = self.handler.clone();
        ui_sender().send(move || (h.get())(v));
    }
}

/// Runs a Windows callback body, turning a panic into `None` (the panic hook has already logged it). Every
/// `extern "system"` function in the app wraps its body in this: unwinding into Windows would abort the process.
/// This is the C# `Application.ThreadException` behaviour: log, abandon the current message, keep running.
pub fn guard<R>(f: impl FnOnce() -> R) -> Option<R> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

/// Calls `f(wparam, lparam)` on the UI thread whenever the registered window message `name` arrives at the message
/// window (C# `MessageWindow.WndProc` comparing `RegisterWindowMessage` ids). Returns the message id.
pub fn on_registered_message(name: &str, f: impl Fn(WPARAM, LPARAM) + 'static) -> u32 {
    let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let id = unsafe { RegisterWindowMessageW(PCWSTR(w.as_ptr())) };
    REGISTERED.with(|r| r.borrow_mut().push((id, Rc::new(f))));
    id
}

fn drain_invokes() {
    loop {
        let next = QUEUE.with(|q| q.borrow_mut().pop_front());
        let Some(f) = next else { break };
        guard(f);
    }
    loop {
        let next = REMOTE.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        let Some(f) = next else { break };
        guard(f);
    }
}

unsafe extern "system" fn message_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = guard(|| -> Option<LRESULT> {
        match msg {
            WM_INVOKE => {
                drain_invokes();
                Some(LRESULT(0))
            }
            WM_TIMER => {
                timer::dispatch(wp.0);
                Some(LRESULT(0))
            }
            WM_TRAY => {
                tray::dispatch(wp, lp);
                Some(LRESULT(0))
            }
            WM_QUERYENDSESSION => {
                system_events::session_ending();
                Some(LRESULT(1))
            }
            WM_ENDSESSION => {
                system_events::session_end(wp.0 != 0);
                Some(LRESULT(0))
            }
            // `taskkill` without /F (or any tool) closing our top-level windows must not destroy this one: it carries
            // every timer, the invokes, the tray and the broadcasts (WinForms kept its timers on message-only windows
            // such a WM_CLOSE never reaches). The app keeps running and `--exit` still works.
            WM_CLOSE => Some(LRESULT(0)),
            WM_DISPLAYCHANGE => {
                system_events::display_settings_changed();
                None
            }
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
                system_events::preference_message(msg, wp, lp);
                None
            }
            _ if msg >= 0xC000 => {
                if msg == TASKBAR_CREATED.with(|t| t.get()) {
                    tray::readd_all();
                }
                let handlers: Vec<MessageHandler> =
                    REGISTERED.with(|r| r.borrow().iter().filter(|(id, _)| *id == msg).map(|(_, f)| f.clone()).collect());
                for f in handlers {
                    f(wp, lp);
                }
                None
            }
            _ => None,
        }
    })
    .flatten();
    match handled {
        Some(r) => r,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forms::{Control, CreateParams, Form, Label, Timer};
    use crate::gfx::Rect;
    use std::time::{Duration, Instant};

    /// The only test that makes windows (the message window is per process): invoke order, a timer, a form with a
    /// child label, disposal.
    #[test]
    fn runtime_invokes_timers_and_windows() {
        init().unwrap();
        assert!(is_ui_thread());
        let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let (l1, l2, l3) = (log.clone(), log.clone(), log.clone());
        invoke(move || l1.borrow_mut().push("a"));
        invoke(move || l2.borrow_mut().push("b"));
        let _t = Timer::once(30, move || l3.borrow_mut().push("timer"));
        // Invokes are deferred: nothing ran yet.
        assert!(log.borrow().is_empty());

        let form = Form::new(CreateParams::popup());
        form.base().set_bounds(Rect::new(-2000, -2000, 200, 100));
        assert!(form.base().create_handle());
        let label = Label::new();
        label.base().set_text("Hello");
        form.base().add_child(&label.as_control());
        assert!(label.base().is_handle_created());
        assert!(label.preferred_size().width > 10);
        assert_eq!(crate::forms::child_controls(form.base().handle()).len(), 1);

        let deadline = Instant::now() + Duration::from_secs(3);
        let _wake = Timer::once(3000, || {});
        let l4 = log.clone();
        modal_loop(move || l4.borrow().len() >= 3 || Instant::now() > deadline);
        assert_eq!(*log.borrow(), vec!["a", "b", "timer"]);

        let worker_log = log.clone();
        let done = Rc::new(Cell::new(false));
        let d2 = done.clone();
        spawn(
            || 21 * 2,
            move |v| {
                assert_eq!(v, 42);
                worker_log.borrow_mut().push("spawn");
                d2.set(true);
            },
        );
        let d3 = done.clone();
        modal_loop(move || d3.get() || Instant::now() > deadline + Duration::from_secs(3));
        assert!(done.get());

        form.base().dispose();
        assert!(!form.base().is_handle_created());
        assert!(!label.base().is_handle_created());

        // A WM_CLOSE (taskkill without /F) leaves the message window, and with it the timers and invokes, alive.
        let mw = message_hwnd();
        unsafe { SendMessageW(mw, WM_CLOSE, None, None) };
        assert!(unsafe { IsWindow(Some(mw)) }.as_bool());
    }
}
