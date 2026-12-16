//! `System.Windows.Forms.Timer`: `SetTimer` on the hidden message window, ticks delivered as WM_TIMER on the UI thread.
//!
//! Same behaviour as WinForms: the resolution is the system timer's (~15.6 ms, so 10 ms timers tick every ~16 ms),
//! WM_TIMER comes only when the queue is otherwise empty (posted callbacks run first), ticks keep coming inside nested
//! modal loops (menus, dialogs, drags, COM calls), and a running timer stays alive by itself (as WinForms roots an
//! enabled timer) until stopped, even if every `Timer` handle was dropped. Stop your timers when their owner closes,
//! as the C# disposed them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

/// A timer's tick handler.
type TickFn = Rc<dyn Fn(&Timer)>;

struct TimerInner {
    id: usize,
    interval: Cell<u32>,
    enabled: Cell<bool>,
    tick: RefCell<Option<TickFn>>,
}

/// C# `System.Windows.Forms.Timer`. Clones share one timer.
#[derive(Clone)]
pub struct Timer(Rc<TimerInner>);

thread_local! {
    static RUNNING: RefCell<HashMap<usize, Rc<TimerInner>>> = RefCell::new(HashMap::new());
    static NEXT_ID: Cell<usize> = const { Cell::new(0x5000) };
}

impl Timer {
    /// C# `new Timer { Interval = ms }` (stopped).
    pub fn new(interval_ms: u32) -> Timer {
        let id = NEXT_ID.with(|n| {
            let v = n.get();
            n.set(v + 1);
            v
        });
        Timer(Rc::new(TimerInner { id, interval: Cell::new(interval_ms.max(1)), enabled: Cell::new(false), tick: RefCell::new(None) }))
    }
    /// C# `timer.Tick += ...` (one handler; setting another replaces it). The handler gets the timer, so it can stop it
    /// without capturing its own handle (which would keep it alive forever).
    pub fn on_tick(&self, f: impl Fn(&Timer) + 'static) {
        *self.0.tick.borrow_mut() = Some(Rc::new(f));
    }
    /// C# `Start()` / `Enabled = true` (no-op when running).
    pub fn start(&self) {
        if self.0.enabled.get() {
            return;
        }
        self.0.enabled.set(true);
        RUNNING.with(|r| r.borrow_mut().insert(self.0.id, self.0.clone()));
        unsafe { SetTimer(Some(super::app::message_hwnd()), self.0.id, self.0.interval.get(), None) };
    }
    /// C# `Stop()` / `Enabled = false` / `Dispose()`.
    pub fn stop(&self) {
        if !self.0.enabled.get() {
            return;
        }
        self.0.enabled.set(false);
        unsafe {
            let _ = KillTimer(Some(super::app::message_hwnd()), self.0.id);
        }
        // The map's reference goes last, after the flag, in case this was it.
        let removed = RUNNING.with(|r| r.borrow_mut().remove(&self.0.id));
        drop(removed);
    }
    /// C# `Enabled`.
    pub fn enabled(&self) -> bool {
        self.0.enabled.get()
    }
    pub fn set_enabled(&self, on: bool) {
        if on { self.start() } else { self.stop() }
    }
    /// A one-shot: runs `f` once after `ms` (C# `new Timer { Interval = ms }` whose Tick stops and disposes it).
    pub fn once(ms: u32, f: impl FnOnce() + 'static) -> Timer {
        let t = Timer::new(ms);
        let f = RefCell::new(Some(f));
        t.on_tick(move |t| {
            t.stop();
            let g = f.borrow_mut().take();
            if let Some(g) = g {
                g();
            }
        });
        t.start();
        t
    }
}

/// WM_TIMER on the message window.
pub(crate) fn dispatch(id: usize) {
    let inner = RUNNING.with(|r| r.borrow().get(&id).cloned());
    let Some(inner) = inner else { return };
    if !inner.enabled.get() {
        return;
    }
    let tick = inner.tick.borrow().clone();
    if let Some(tick) = tick {
        tick(&Timer(inner));
    }
}
