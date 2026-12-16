//! `ShelvesApp` (the running app), its `MessageWindow`, `DesktopMenu` and `Autostart`.
//! The layer-mode half of the class is in `shelves_app_layers.rs` (its fields in `LayersState`).

use crate::common::{CiSet, CoreBox, Pt, eq_ignore_case};
use crate::desktop::{DesktopInput, DesktopView, FencesReader, IconKeeper, ShellOps, Wallpaper};
use crate::forms::dialogs::{self, DialogResult, MessageBoxButtons, MessageBoxDefaultButton, MessageBoxIcon};
use crate::forms::{MenuItem, MouseButtons, NotifyIcon, Screen, Timer, ToolTipIcon, UserPreferenceCategory};
use crate::gfx::{Icon, Point, Rect};
use crate::interop::native::Native;
use crate::localization::L;
use crate::services::Log;
use crate::services::updater::Updater;
use crate::shelves_app_layers::LayersState;
use crate::sys::registry::{self, Hive, RegKey};
use crate::sys::{FolderWatcher, FsEvent};
use crate::ui::controls::ThemedMenuRenderer;
use crate::ui::settings_form::SettingsForm;
use crate::ui::shelf::IconCache;
use crate::ui::shelf::shelf_window::ShelfWindow;
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use shelves_core::compat::DateTime;
use shelves_core::compat::text::ignore_case_key;
use shelves_core::geometry::{Edge, ShelfGeometry};
use shelves_core::model::{Health, Layout, LayoutStore, Settings, ShelfModel, Snapshot, SnapshotStore};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Instant;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, PROCESSENTRY32W, Process32FirstW, Process32NextW,
    TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};

thread_local! {
    /// The running app, for callbacks without a user pointer (WinEvent hooks, the panic path).
    static CURRENT: RefCell<Weak<ShelvesApp>> = const { RefCell::new(Weak::new()) };
}

/// The running app: the tray icon, every shelf window, Explorer's desktop view, and the timers and hooks that keep
/// shelved icons hidden and shelves above the desktop. (C# `sealed partial class ShelvesApp : ApplicationContext`.)
///
/// One `Rc<ShelvesApp>` for the process (plus throwaway ones in --shots). Windows hold `Weak<ShelvesApp>`. Every
/// method takes `&self`; state is in cells (never hold a borrow across a call that may pump messages; see `forms::control`).
pub struct ShelvesApp {
    pub(crate) me: Weak<ShelvesApp>,
    /// C# `Settings` (the live object; SettingsForm.Save edits it in place).
    pub settings: RefCell<Settings>,
    /// C# `Layout`: shared with the keeper; `restore_snapshot` replaces its contents.
    pub layout: Rc<RefCell<Layout>>,
    /// C# `Theme` (refreshed on preference changes; --shots sets it).
    pub theme: Cell<Theme>,
    /// Whether icon labels get a shadow, as Windows draws them on the desktop.
    pub label_shadows: Cell<bool>,
    pub wallpaper: Rc<Wallpaper>,
    pub view: Rc<DesktopView>,
    pub keeper: Rc<IconKeeper>,
    pub snapshots: SnapshotStore,
    /// C# `Windows`: every shelf window.
    pub windows: RefCell<Vec<Rc<ShelfWindow>>>,
    /// The user's desktop folder (physical path).
    pub desktop_dir: String,
    pub(crate) public_desktop: String,
    pub(crate) messages: RefCell<Option<MessageWindow>>,
    pub(crate) tray: NotifyIcon,
    /// The tray icon's image (kept alive while shown).
    pub(crate) tray_icon: RefCell<Option<Icon>>,
    /// True when the last balloon shown was "an update is available": only then does a click on the balloon open the
    /// Updates page. (The C# subscribed `BalloonTipClicked` on the first update balloon and never let go, so a click on
    /// any later balloon opened Settings too.)
    pub(crate) last_balloon_update: Cell<bool>,
    pub(crate) input: RefCell<Option<Rc<DesktopInput>>>,
    pub(crate) check_timer: Timer,
    pub(crate) save_timer: Timer,
    pub(crate) slow_timer: Timer,
    pub(crate) watchers: RefCell<Vec<FolderWatcher>>,
    pub(crate) foreground_hook: Cell<HWINEVENTHOOK>,
    pub(crate) move_hook: Cell<HWINEVENTHOOK>,
    pub(crate) check_queued: Cell<bool>,
    /// Screen rectangles of the visible icons (read by the low-level mouse hook: never borrow it mutably across calls).
    pub(crate) icon_rects: RefCell<Vec<Rect>>,
    pub(crate) hidden_all: Cell<bool>,
    pub(crate) auto_arrange_was_on: Cell<bool>,
    pub(crate) exiting: Cell<bool>,
    /// Set once the saved icon spots were put back, so a save never records Explorer's shuffle over them.
    pub(crate) desk_known: Cell<bool>,
    pub(crate) last_positions: Cell<u64>,
    /// For --shots: draws shelves off screen, without Explorer, hooks, tray or saving.
    pub shot_mode: bool,
    /// Dropping an icon on the desktop makes Explorer pull every off-screen icon back on screen, and its list view does
    /// not report it. After a release on the desktop, check often for half a second, so shelved icons are hidden again
    /// within a frame or two instead of showing until the next one-second check. (C# `Action? endBurst`.)
    pub(crate) end_burst: RefCell<Option<Rc<dyn Fn()>>>,
    pub(crate) last_desktop_menu_at: Cell<Option<Point>>,
    pub(crate) settings_form: RefCell<Option<Rc<SettingsForm>>>,
    /// Re-entrancy guard for `tick` (COM calls inside it pump messages, timers included).
    pub(crate) in_tick: Cell<bool>,
    /// The state of the desktop Shelves draws (`shelves_app_layers`).
    pub(crate) layers: LayersState,
}

/// Resets a re-entrancy flag when it goes out of scope (also when a panic unwinds through it).
struct FlagGuard<'a>(&'a Cell<bool>);

impl Drop for FlagGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// The window classes of Explorer's desktop (Show desktop and clicks on it bring one of them to the foreground).
fn is_desktop_class(c: &str) -> bool {
    matches!(c, "Progman" | "WorkerW" | "SysListView32" | "SHELLDLL_DefView")
}

/// C# `string.Contains(part, StringComparison.OrdinalIgnoreCase)`.
fn contains_ignore_case(s: &str, part: &str) -> bool {
    ignore_case_key(s).contains(&ignore_case_key(part))
}

/// The settle rule of the burst after a drop: drawing comes back once every shelved icon is hidden again and has
/// stayed hidden for 80 ms. Returns the new "hidden since" time (-1 when not all are hidden) and whether it settled.
fn burst_settled(all_hidden: bool, settled_since: i64, now_ms: i64) -> (i64, bool) {
    let since = if !all_hidden {
        -1
    } else if settled_since < 0 {
        now_ms
    } else {
        settled_since
    };
    (since, since >= 0 && now_ms - since >= 80)
}

/// A new shelf over a screen rectangle: at least 160 x 120 (scaled), inside the work area, docked to an edge it is
/// within 12 px (scaled) of. (The geometry part of C# `NewShelf`.)
fn new_shelf_box(r: Rect, work: CoreBox, s: f32) -> (CoreBox, Edge) {
    let b = CoreBox::new(r.x, r.y, r.width.max((160.0 * s) as i32), r.height.max((120.0 * s) as i32)).clamp_into(work);
    let edge = ShelfGeometry::near_edge(b, work, (12.0 * s) as i32);
    (b, edge)
}

/// A 320 x 240 (scaled) shelf in the middle of a work area (C# `NewShelfNear`).
fn centered_shelf_rect(wa: Rect, s: f32) -> Rect {
    Rect::new(wa.x + wa.width / 2 - (160.0 * s) as i32, wa.y + wa.height / 2 - (120.0 * s) as i32, (320.0 * s) as i32, (240.0 * s) as i32)
}

/// The tray's label for a snapshot: automatic ones show when they were taken, named ones their name.
fn snapshot_label(snap: &Snapshot, auto_name: &str, when: impl FnOnce(DateTime) -> String) -> String {
    if snap.auto { format!("{auto_name}  {}", when(snap.time)) } else { snap.name.clone() }
}

/// The burst after a drop on the desktop (the locals and local functions of C# `CheckBurst`).
struct Burst {
    app: Weak<ShelvesApp>,
    icon_drag: bool,
    /// The hook took LockWindowUpdate on the list view: drawing must come back (`thaw`).
    frozen: Cell<bool>,
    press: Point,
    release: Point,
    /// The list view when the burst began.
    lv: HWND,
    sw: Instant,
    settled_since: Cell<i64>,
    restored: Cell<bool>,
    ended: Cell<bool>,
    /// The 10 ms timer (taken out when the burst stops, which also ends the timer -> closure -> burst cycle).
    timer: RefCell<Option<Timer>>,
    /// This burst's `finish` as stored in `end_burst`, to clear it only if it is still ours.
    finish: RefCell<Option<Weak<dyn Fn()>>>,
}

impl Burst {
    fn elapsed_ms(&self) -> i64 {
        self.sw.elapsed().as_millis() as i64
    }
    /// C# local `Stop()`.
    fn stop(&self) {
        if self.ended.replace(true) {
            return;
        }
        let t = self.timer.borrow_mut().take();
        if let Some(t) = t {
            t.stop();
        }
        if self.frozen.replace(false) {
            ShelvesApp::thaw(self.lv);
        }
        let Some(app) = self.app.upgrade() else { return };
        let mine = self.finish.borrow().as_ref().and_then(|w| w.upgrade());
        let is_mine = match (&mine, app.end_burst.borrow().as_ref()) {
            (Some(m), Some(cur)) => Rc::ptr_eq(m, cur),
            _ => false,
        };
        if is_mine {
            // The caller holds its own Rc of the closure while it runs, so dropping this one is safe.
            let old = app.end_burst.borrow_mut().take();
            drop(old);
        }
    }
    /// C# local `Settle()`: the drop's work, done once: undo Explorer's shuffle, snap to the grid, and learn where the
    /// icons are now, so a press on an icon that was just dropped counts as a press on an icon.
    fn settle(&self, app: &ShelvesApp) {
        if self.restored.replace(true) {
            return;
        }
        if self.icon_drag {
            app.keeper.restore_shoved(self.press, self.release);
        }
        let align = app.settings.borrow().align_to_grid;
        if align {
            app.keeper.snap_visible();
        }
        app.refresh_icon_rects();
    }
    /// C# local `Finish()`: the next press or release comes before the drop is done: finish it now, before that one
    /// starts.
    fn finish(&self) {
        if self.ended.get() {
            return;
        }
        self.stop();
        let Some(app) = self.app.upgrade() else { return };
        if app.keeper.needs_confirm() {
            app.keeper.sync();
        }
        self.settle(&app);
        app.keeper.forget_visible();
    }
    /// One tick of the 10 ms timer.
    fn tick(&self) {
        if self.ended.get() {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            self.stop();
            return;
        };
        app.keeper.check();
        // Explorer pulls every hidden icon on screen while it handles a drop, a few at a time, and only takes our
        // moves once it is done. Drawing comes back once all are hidden again and stay hidden for 80 ms (so a late
        // batch does not show), and in any case within 1.2 s.
        if !self.restored.get() {
            let all_hidden = app.keeper.all_hidden();
            let (since, settled) = burst_settled(all_hidden, self.settled_since.get(), self.elapsed_ms());
            self.settled_since.set(since);
            // Undo Explorer's shuffle before drawing comes back, so it is never seen.
            if settled {
                self.settle(&app);
            }
            if self.frozen.get() && (settled || self.elapsed_ms() > 1200) {
                ShelvesApp::thaw(self.lv);
                self.frozen.set(false);
            }
        }
        if self.elapsed_ms() > 1300 {
            self.stop();
            // Re-hidden by index during the drop: confirm by name now that Explorer is idle.
            if app.keeper.needs_confirm() {
                app.keeper.sync();
            }
            // Shelved icons still on screen: the restore and the grid would work from a half-shuffled desktop.
            if app.keeper.all_hidden() {
                self.settle(&app);
            }
            app.keeper.forget_visible();
            app.refresh_icon_rects();
        }
    }
}

/// Show desktop (Win+D) and clicks on the desktop raise it over everything: lift the shelves with it.
/// (C# `winEvent`, EVENT_SYSTEM_FOREGROUND, out of context.)
unsafe extern "system" fn foreground_event(_hook: HWINEVENTHOOK, _ev: u32, hwnd: HWND, _obj: i32, _child: i32, _thread: u32, _time: u32) {
    let _ = crate::forms::guard(|| {
        let Some(app) = ShelvesApp::current() else { return };
        if is_desktop_class(&Native::class_of(hwnd)) {
            app.place_soon();
        }
    });
}

/// Explorer moves every off-screen icon back on screen when an icon is dropped on the desktop. Its list view reports
/// the moves at once; hide the shelved icons again on the spot, not at the next timer tick. (C# `moveEvent`.)
unsafe extern "system" fn move_event(_hook: HWINEVENTHOOK, _ev: u32, hwnd: HWND, _obj: i32, _child: i32, _thread: u32, _time: u32) {
    let _ = crate::forms::guard(|| {
        let Some(app) = ShelvesApp::current() else { return };
        if hwnd != app.view.list_view() || app.check_queued.get() {
            return;
        }
        app.check_queued.set(true);
        let weak = app.me.clone();
        crate::forms::invoke(move || {
            if let Some(app) = weak.upgrade() {
                app.check_queued.set(false);
                app.keeper.check();
            }
        });
    });
}

impl ShelvesApp {
    pub const SHOW_MESSAGE: &'static str = "Shelves.Show";
    pub const EXIT_MESSAGE: &'static str = "Shelves.Exit";
    pub const IMPORT_MESSAGE: &'static str = "Shelves.ImportFences";
    pub const NEW_SHELF_MESSAGE: &'static str = "Shelves.NewShelf";

    /// Where layout, settings and snapshots live: `SHELVES_DATA` when set (a test run), else `%APPDATA%\Shelves`.
    pub fn dir() -> PathBuf {
        match crate::sys::env::var("SHELVES_DATA") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => crate::sys::env::app_data().join("Shelves"),
        }
    }
    pub fn layout_path() -> PathBuf {
        ShelvesApp::dir().join("layout.json")
    }
    pub fn settings_path() -> PathBuf {
        ShelvesApp::dir().join("settings.json")
    }

    /// The running app (None before construction, in another thread, or after exit).
    pub fn current() -> Option<Rc<ShelvesApp>> {
        CURRENT.with(|c| c.borrow().upgrade())
    }
    pub(crate) fn set_current(app: &Rc<ShelvesApp>) {
        CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(app));
    }
    /// This app as an Rc (for closures: capture `self.me.clone()`, upgrade inside).
    pub fn rc(&self) -> Rc<ShelvesApp> {
        self.me.upgrade().expect("ShelvesApp alive")
    }

    /// C# `new ShelvesApp(updated, shot, compose)`: loads settings and layout, sets up the keeper, message window,
    /// tray, mouse hook, WinEvent hook, timers, system events; for a real run also watchers, update cleanup, balloons,
    /// autostart, `attach`, the shelf windows and the timers.
    pub fn new(updated: bool, shot: bool, compose: bool) -> Rc<ShelvesApp> {
        // --compose draws the user's real layout off screen: no Explorer, hooks or tray, but the real data.
        let real_data = !shot || compose;
        let shot = shot || compose;
        let dir = ShelvesApp::dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            Log::error(&e);
        }
        let settings = if real_data { Settings::load(&ShelvesApp::settings_path()) } else { Settings::default() };
        if !shot {
            L::apply(&settings.language);
            // Writes back any upgrade from an older version (C# SaveSettings()).
            if let Err(e) = settings.save(&ShelvesApp::settings_path()) {
                Log::error(&e);
            }
        }
        let layout = Rc::new(RefCell::new(if real_data { LayoutStore::load(&ShelvesApp::layout_path()) } else { Layout::new() }));
        let view = Rc::new(DesktopView::new());
        let keeper = Rc::new(IconKeeper::new(view.clone(), layout.clone()));

        let app = Rc::new_cyclic(|me: &Weak<ShelvesApp>| ShelvesApp {
            me: me.clone(),
            settings: RefCell::new(settings),
            layout,
            theme: Cell::new(Theme::current()),
            label_shadows: Cell::new(Native::label_shadows()),
            wallpaper: Rc::new(Wallpaper::new()),
            view,
            keeper,
            snapshots: SnapshotStore::new(dir.join("snapshots")),
            windows: RefCell::new(Vec::new()),
            desktop_dir: crate::sys::env::path_string(&crate::sys::env::desktop_dir()),
            public_desktop: crate::sys::env::path_string(&crate::sys::env::common_desktop_dir()),
            messages: RefCell::new(None),
            tray: NotifyIcon::new(),
            tray_icon: RefCell::new(None),
            last_balloon_update: Cell::new(false),
            input: RefCell::new(None),
            check_timer: Timer::new(1000),
            save_timer: Timer::new(800),
            slow_timer: Timer::new(60_000),
            watchers: RefCell::new(Vec::new()),
            foreground_hook: Cell::new(HWINEVENTHOOK::default()),
            move_hook: Cell::new(HWINEVENTHOOK::default()),
            check_queued: Cell::new(false),
            icon_rects: RefCell::new(Vec::new()),
            hidden_all: Cell::new(false),
            auto_arrange_was_on: Cell::new(false),
            exiting: Cell::new(false),
            desk_known: Cell::new(false),
            last_positions: Cell::new(0),
            shot_mode: shot,
            end_burst: RefCell::new(None),
            last_desktop_menu_at: Cell::new(None),
            settings_form: RefCell::new(None),
            in_tick: Cell::new(false),
            layers: LayersState::new(),
        });
        ShelvesApp::set_current(&app);
        let weak = Rc::downgrade(&app);

        {
            let w = weak.clone();
            app.keeper.homes_changed.add(move |_| {
                if let Some(a) = w.upgrade() {
                    a.save_soon();
                }
            });
            let w = weak.clone();
            app.keeper.synced.add(move |_| {
                if let Some(a) = w.upgrade() {
                    a.refresh_icon_rects();
                    a.refresh();
                }
            });
        }
        {
            let w = weak.clone();
            ShelfWindow::set_floor(Some(Rc::new(move || w.upgrade().map(|a| a.desktop_floor()).unwrap_or_default())));
        }

        *app.messages.borrow_mut() = Some(MessageWindow::new(weak.clone()));
        let icon = ShelvesApp::app_icon();
        if let Some(i) = &icon {
            app.tray.set_icon(i.handle());
        }
        *app.tray_icon.borrow_mut() = icon;
        app.tray.set_text(&L::t("AppName"));
        app.tray.set_visible(!shot);
        {
            let w = weak.clone();
            app.tray.mouse_up().add(move |b| {
                if (*b == MouseButtons::RIGHT || *b == MouseButtons::LEFT)
                    && let Some(a) = w.upgrade()
                {
                    a.show_tray_menu();
                }
            });
            let w = weak.clone();
            app.tray.balloon_tip_clicked().add(move |_| {
                if let Some(a) = w.upgrade()
                    && a.last_balloon_update.get()
                {
                    a.open_updates();
                }
            });
        }

        let input = {
            let w = weak.clone();
            DesktopInput::new(move |p| w.upgrade().map(|a| a.empty_desktop_at(p)).unwrap_or(false), !shot)
        };
        {
            let w = weak.clone();
            input.theme.set(move |_: ()| w.upgrade().map(|a| a.theme.get()).unwrap_or_else(Theme::current));
            let w = weak.clone();
            input.box_drawn.add(move |(r, at)| {
                if let Some(a) = w.upgrade() {
                    a.on_box_drawn(*r, *at, None);
                }
            });
            let w = weak.clone();
            input.desktop_double_click.add(move |_| {
                if let Some(a) = w.upgrade() {
                    let hides = a.settings.borrow().double_click_hides;
                    if hides {
                        a.toggle_hide_all();
                    }
                }
            });
            let w = weak.clone();
            input.is_desktop.set(move |p| w.upgrade().map(|a| a.is_explorer_desktop_at(p)).unwrap_or(false));
            let view = app.view.clone();
            input.list_view.set(move |_: ()| view.list_view());
            let layout = app.layout.clone();
            input
                .any_shelved
                .set(move |_: ()| layout.try_borrow().map(|l| l.shelves.iter().any(|s| s.all_items().next().is_some())).unwrap_or(false));
            let w = weak.clone();
            input.desktop_release.add(move |(icon_drag, frozen, press, release)| {
                if let Some(a) = w.upgrade() {
                    a.check_burst(*icon_drag, *frozen, *press, *release);
                }
            });
            let w = weak.clone();
            input.icon_pressed.add(move |p| {
                let Some(a) = w.upgrade() else { return };
                // A new drag begins: finish the last drop's work first, so it never applies to this one.
                let end = a.end_burst.borrow().clone();
                if let Some(end) = end {
                    end();
                }
                if !a.keeper.paused() {
                    a.keeper.remember_visible(*p);
                }
            });
            let w = weak.clone();
            input.desktop_right_click.add(move |p| {
                if let Some(a) = w.upgrade() {
                    a.last_desktop_menu_at.set(Some(*p));
                }
            });
        }
        *app.input.borrow_mut() = Some(input);

        if !shot {
            // EVENT_SYSTEM_FOREGROUND, every process and thread, WINEVENT_OUTOFCONTEXT.
            let h = unsafe { SetWinEventHook(3, 3, None, Some(foreground_event), 0, 0, 0) };
            app.foreground_hook.set(h);
        }

        {
            let w = weak.clone();
            app.check_timer.on_tick(move |t| match w.upgrade() {
                Some(a) => a.tick(),
                None => t.stop(),
            });
            let w = weak.clone();
            app.save_timer.on_tick(move |t| {
                t.stop();
                if let Some(a) = w.upgrade() {
                    a.save_now();
                }
            });
            let w = weak.clone();
            app.slow_timer.on_tick(move |t| match w.upgrade() {
                Some(a) => a.slow_tick(),
                None => t.stop(),
            });
            let w = weak.clone();
            app.wallpaper.changed.add(move |_| {
                if let Some(a) = w.upgrade() {
                    let windows = a.windows.borrow().clone();
                    for win in windows {
                        win.repaint();
                    }
                }
            });
        }
        {
            // Signing out or shutting down: put every icon back first, so the desktop is never left with hidden icons.
            let w = weak.clone();
            crate::forms::system_events::on_session_ending(move || {
                if let Some(a) = w.upgrade() {
                    a.save_now();
                    // From here until the session ends nothing hides an icon again: not the one-second tick (it would
                    // rebuild the layers and run a sync), and not a keeper check this message interrupted.
                    a.keeper.set_ending(true);
                    a.restore_explorer();
                }
            });
            let w = weak.clone();
            crate::forms::system_events::on_session_end_cancelled(move || {
                if let Some(a) = w.upgrade()
                    && a.keeper.ending()
                {
                    a.keeper.set_ending(false);
                    // Not ending after all: the next tick attaches again and hides the shelved icons.
                    a.view.detach();
                }
            });
            let w = weak.clone();
            crate::forms::system_events::on_display_settings_changed(move || {
                let w = w.clone();
                crate::forms::invoke(move || {
                    if let Some(a) = w.upgrade() {
                        a.display_changed();
                    }
                });
            });
            let w = weak.clone();
            crate::forms::system_events::on_user_preference_changed(move |c| {
                let w = w.clone();
                crate::forms::invoke(move || {
                    if let Some(a) = w.upgrade() {
                        a.preference_changed(c);
                    }
                });
            });
        }

        if shot {
            return app;
        }
        app.watch_desktop(Path::new(&app.desktop_dir));
        app.watch_desktop(Path::new(&app.public_desktop));
        Updater::cleanup_old();
        ShellOps::warm_new_types();
        if updated {
            app.balloon(4000, &L::f("Updated", &[&Updater::current_text()]), ToolTipIcon::Info, false);
        }
        if ShelvesApp::fences_running() {
            app.balloon(8000, &L::t("FencesRunning"), ToolTipIcon::Warning, false);
        }
        let start = app.settings.borrow().start_with_windows;
        Autostart::apply(start, false);

        // From `attach` on, shelved icons are off screen, but `main` gets the app only once this returns: a panic here
        // puts the desktop back before it goes on to `main` (C# left the icons hidden then).
        let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            app.attach();
            let ids: Vec<String> = app.layout.borrow().shelves.iter().map(|m| m.id.clone()).collect();
            for id in ids {
                app.add_window(&id);
            }
            app.check_timer.start();
            app.slow_timer.start();
            app.slow_tick();
        }));
        if let Err(e) = started {
            let _ = crate::forms::guard(|| app.restore_explorer());
            std::panic::resume_unwind(e);
        }
        app
    }

    /// C# `AppIcon()`: the app icon at the small icon size.
    pub fn app_icon() -> Option<Icon> {
        Icon::app_small()
    }

    /// A tray balloon (C# `tray.ShowBalloonTip(ms, "Shelves", text, icon)`); `update` marks the update balloon, the
    /// only one a click acts on.
    fn balloon(&self, timeout_ms: u32, text: &str, icon: ToolTipIcon, update: bool) {
        self.last_balloon_update.set(update);
        self.tray.show_balloon_tip(timeout_ms, &L::t("AppName"), text, icon);
    }

    /// Asks an OK/Cancel question with Shelves' caption (Cancel is the default): true for OK.
    fn confirm(text: &str) -> bool {
        dialogs::message_box(
            None,
            text,
            &L::t("AppName"),
            MessageBoxButtons::OkCancel,
            MessageBoxIcon::Question,
            MessageBoxDefaultButton::Button2,
            L::ar(),
        ) == DialogResult::Ok
    }

    /// An automatic snapshot of the layout now (C# `Snapshots.Save(Layout, L.T("AutoSnapshot"), auto: true, Now)`).
    /// False (logged) when it could not be written: the C# threw, abandoning what came after it.
    fn auto_snapshot(&self) -> bool {
        let layout = self.layout.borrow().clone();
        match self.snapshots.save(&layout, &L::t("AutoSnapshot"), true, DateTime::now()) {
            Ok(_) => true,
            Err(e) => {
                Log::error(&e);
                false
            }
        }
    }

    // ---- Explorer ------------------------------------------------------------------------------------------------

    /// Connects to Explorer's desktop and hides shelved icons. Retried by the timer until it works.
    pub(crate) fn attach(&self) -> bool {
        if !self.view.attach() {
            return false;
        }
        self.hook_list_view();
        let flags = self.view.folder_flags();
        if flags & DesktopView::FWF_AUTOARRANGE != 0 {
            // Auto arrange would put parked icons straight back; it returns when Shelves exits.
            self.auto_arrange_was_on.set(true);
            self.view.set_folder_flags(DesktopView::FWF_AUTOARRANGE, 0);
            self.balloon(6000, &L::t("AutoArrangeOff"), ToolTipIcon::Info, false);
        }
        self.take_over_grid();
        self.keeper.sync();
        // Explorer reloads its own copy of the icon spots, which it keeps badly (see Layout.Desk): use ours.
        let desk = self.layout.borrow().desk.clone();
        self.keeper.put_back(&desk);
        self.desk_known.set(true);
        let align = self.settings.borrow().align_to_grid;
        if align {
            self.keeper.snap_visible();
        }
        let last = self.keeper.last();
        let present: CiSet = last.iter().map(|i| (i.name.clone(), ())).collect();
        let (scrambled, missing) = {
            let l = self.layout.borrow();
            let scrambled = Health::looks_scrambled(&l, |n| present.contains_key(n));
            (scrambled, l.all_shelved().filter(|n| !present.contains_key(n)).count())
        };
        if scrambled {
            self.balloon(8000, &L::f("MissingItems", &[&missing]), ToolTipIcon::Warning, false);
        }
        if self.hidden_all.get() {
            self.show_explorer_list(false);
        }
        self.ensure_layers();
        self.place_all();
        true
    }
    /// After a release on the desktop: re-hide what Explorer pulled back and undo its shuffle (10 ms ticks, 80 ms
    /// settle, 1200 ms forced thaw, 1300 ms end). See `end_burst`.
    pub(crate) fn check_burst(&self, icon_drag: bool, frozen: bool, press: Point, release: Point) {
        let end = self.end_burst.borrow().clone();
        if let Some(end) = end {
            end();
        }
        if !icon_drag {
            self.keeper.forget_visible();
        }
        let burst = Rc::new(Burst {
            app: self.me.clone(),
            icon_drag,
            frozen: Cell::new(frozen),
            press,
            release,
            lv: self.view.list_view(),
            sw: Instant::now(),
            settled_since: Cell::new(-1),
            restored: Cell::new(false),
            ended: Cell::new(false),
            timer: RefCell::new(None),
            finish: RefCell::new(None),
        });
        let finish: Rc<dyn Fn()> = {
            let b = burst.clone();
            Rc::new(move || b.finish())
        };
        *burst.finish.borrow_mut() = Some(Rc::downgrade(&finish));
        *self.end_burst.borrow_mut() = Some(finish);
        let t = Timer::new(10);
        {
            let b = burst.clone();
            t.on_tick(move |_| b.tick());
        }
        *burst.timer.borrow_mut() = Some(t.clone());
        t.start();
    }
    /// Releases the system-wide LockWindowUpdate and repaints the list view (RDW_INVALIDATE|ERASE|ALLCHILDREN).
    pub(crate) fn thaw(lv: HWND) {
        if lv.is_invalid() {
            return;
        }
        Native::lock_window_update(HWND::default());
        Native::redraw_window(lv, 0x1 | 0x4 | 0x80 /* INVALIDATE | ERASE | ALLCHILDREN */);
    }
    /// Listens for icon moves in Explorer's desktop list view (out of context: nothing is loaded into Explorer).
    pub(crate) fn hook_list_view(&self) {
        if self.shot_mode {
            return;
        }
        let old = self.move_hook.replace(HWINEVENTHOOK::default());
        if !old.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(old);
            }
        }
        let (_, pid) = Native::window_thread_process_id(self.view.list_view());
        // EVENT_OBJECT_REORDER (0x8004) through EVENT_OBJECT_LOCATIONCHANGE (0x800B).
        let h = unsafe { SetWinEventHook(0x8004, 0x800B, None, Some(move_event), pid, 0, 0) };
        self.move_hook.set(h);
    }
    /// Explorer restarted (the taskbar came back): find the new desktop and hide icons again (the tray icon is added
    /// again by `forms::tray` itself).
    pub fn explorer_restarted(&self) {
        self.view.detach();
        let retry = Timer::new(1500);
        let tries = Cell::new(0);
        let w = self.me.clone();
        retry.on_tick(move |t| {
            let Some(a) = w.upgrade() else {
                t.stop();
                return;
            };
            if a.attach() || {
                tries.set(tries.get() + 1);
                tries.get() > 20
            } {
                t.stop();
            }
        });
        retry.start();
    }
    /// The one-second check (attach, recycle bin, grid takeover, keeper check, positions hash, icon rects, layers,
    /// shelves above a raised desktop).
    pub(crate) fn tick(&self) {
        if self.in_tick.replace(true) {
            return;
        }
        let _reset = FlagGuard(&self.in_tick);
        if self.keeper.ending() {
            return;
        }
        if !self.view.attached() {
            if !self.exiting.get() {
                self.attach();
            }
            return;
        }
        self.check_recycle_bin();
        // "Align icons to grid" turned on from the desktop's menu: Shelves takes it over (see take_over_grid).
        if self.take_over_grid() {
            self.keeper.sync();
            self.keeper.snap_visible();
        }
        if self.keeper.check() {
            let align = self.settings.borrow().align_to_grid;
            if align {
                self.keeper.snap_visible();
            }
        }
        // Icons moved (by Shelves, Explorer or a sort): save where they are now.
        let positions = self.positions_hash();
        if positions != self.last_positions.get() {
            self.last_positions.set(positions);
            self.save_soon();
        }
        self.refresh_icon_rects();
        self.tick_layers();
        // While the desktop is in front (Show desktop), keep the shelves above it.
        if ShelvesApp::desktop_in_front() {
            self.place_all();
        }
    }
    /// Windows' "Align icons to grid" will not let any icon sit off screen, so with it on Shelves cannot hide icons.
    /// When it is on, Shelves turns it off and snaps icons to the grid itself instead; Windows' switch is set back to
    /// match Shelves' setting when Shelves exits. Returns true when it just took the switch over.
    pub(crate) fn take_over_grid(&self) -> bool {
        if self.shot_mode || self.view.folder_flags() & DesktopView::FWF_SNAPTOGRID == 0 {
            return false;
        }
        self.view.set_folder_flags(DesktopView::FWF_SNAPTOGRID, 0);
        let align = self.settings.borrow().align_to_grid;
        if !align {
            self.settings.borrow_mut().align_to_grid = true;
            self.save_settings();
        }
        true
    }
    /// Turns Shelves' own grid snapping on or off (tray menu, settings).
    pub fn set_align_to_grid(&self, on: bool) {
        self.settings.borrow_mut().align_to_grid = on;
        self.save_settings();
        if on {
            self.keeper.snap_visible();
        }
        for l in self.layers() {
            l.render_all();
        }
    }
    /// True when the foreground window is the desktop (Show desktop raised it).
    pub(crate) fn desktop_in_front() -> bool {
        is_desktop_class(&Native::class_of(Native::foreground_window()))
    }
    /// Show desktop raises the desktop in steps, some after the foreground change is reported: place the shelves now
    /// and again a little later (150, 400, 900 ms), so the last word is theirs.
    pub(crate) fn place_soon(&self) {
        self.place_all();
        for ms in [150u32, 400, 900] {
            let w = self.me.clone();
            Timer::once(ms, move || {
                if let Some(a) = w.upgrade() {
                    a.place_all();
                }
            });
        }
    }
    /// The one-minute tick: wallpaper poll, daily snapshot, update check.
    pub(crate) fn slow_tick(&self) {
        self.wallpaper.poll();
        let has_shelves = !self.layout.borrow().shelves.is_empty();
        if self.snapshots.needs_daily(DateTime::now()) && has_shelves {
            let layout = self.layout.borrow().clone();
            if let Err(e) = self.snapshots.save(&layout, &L::t("AutoSnapshot"), true, DateTime::now()) {
                // The C# threw out of the tick here, so the update check below waited for the next one.
                Log::error(&e);
                return;
            }
        }
        let due = {
            let s = self.settings.borrow();
            s.check_updates && (DateTime::utc_now() - s.last_update_check).total_hours() >= 24.0
        };
        if due {
            self.check_updates_quietly();
        }
    }
    /// Where the visible icons are on screen, so a press on the desktop can tell an icon from empty space (an icon drag
    /// gets the freeze and the undo of Explorer's shuffle). Read straight from the list view, so it follows icons the
    /// user moved since the last full sync; refreshed every second and after every drop.
    pub(crate) fn refresh_icon_rects(&self) {
        if !self.view.attached() {
            return;
        }
        let origin = self.view.origin();
        let positions = self.view.positions();
        let mut rects = Vec::with_capacity(positions.len());
        for (i, p) in positions.iter().enumerate() {
            if DesktopView::is_parked(*p) {
                continue;
            }
            if let Some(r) = self.view.bounds(i as i32) {
                rects.push(r.offset(origin.x, origin.y));
            }
        }
        *self.icon_rects.borrow_mut() = rects;
    }
    /// True when the point is on Explorer's desktop and on no icon (and no icon is being renamed). Runs inside the
    /// low-level mouse hook: no COM, no SendMessage, `try_borrow` only.
    pub(crate) fn empty_desktop_at(&self, p: Point) -> bool {
        if !self.is_explorer_desktop_at(p) {
            return false;
        }
        // Busy (being replaced right now): count it as an icon, so nothing is started on the desktop.
        let on_icon = self.icon_rects.try_borrow().map(|r| r.iter().any(|r| r.contains(p))).unwrap_or(true);
        !on_icon && !self.view.renaming()
    }
    /// True when the point is on the desktop: Explorer's, or the icons Shelves draws over it.
    pub fn is_desktop_at(&self, p: Point) -> bool {
        self.is_explorer_desktop_at(p) || self.layer_at(p).is_some()
    }
    /// True when the point is on Explorer's own desktop windows (not on Shelves' layer over them).
    pub(crate) fn is_explorer_desktop_at(&self, p: Point) -> bool {
        let h = Native::window_from_point(p);
        !h.is_invalid()
            && (h == self.view.list_view() || h == self.view.def_view() || matches!(Native::class_of(h).as_str(), "Progman" | "WorkerW"))
    }
    /// The shelf whose window is under a screen point (as drawn now, rolled or open), or None.
    pub fn shelf_at(&self, p: Point) -> Option<Rc<ShelfWindow>> {
        let h = Native::window_from_point(p);
        let windows = self.windows.borrow().clone();
        windows.into_iter().find(|w| w.base.is_handle_created() && w.base.handle() == h)
    }
    /// True when a desktop item with that name exists (in the keeper's last sync).
    pub fn is_desktop_item(&self, name: &str) -> bool {
        self.keeper.last().iter().any(|i| eq_ignore_case(&i.name, name))
    }
    /// True when Stardock Fences is running (a rundll32 with a module under \Stardock\Fences\); any failure is false.
    pub(crate) fn fences_running() -> bool {
        fn rundll_pids() -> Vec<u32> {
            let mut out = Vec::new();
            unsafe {
                let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
                let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
                let mut ok = Process32FirstW(snap, &mut e).is_ok();
                while ok {
                    let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                    let exe = String::from_utf16_lossy(&e.szExeFile[..end]);
                    // C# GetProcessesByName("rundll32"): the name without ".exe", any case.
                    if eq_ignore_case(&exe, "rundll32.exe") || eq_ignore_case(&exe, "rundll32") {
                        out.push(e.th32ProcessID);
                    }
                    ok = Process32NextW(snap, &mut e).is_ok();
                }
                let _ = CloseHandle(snap);
            }
            out
        }
        /// The process's modules (C# `MainModule` and `Modules` both need this to work; a failure is false).
        fn has_fences(pid: u32) -> bool {
            unsafe {
                let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) else { return false };
                let mut m = MODULEENTRY32W { dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
                let mut ok = Module32FirstW(snap, &mut m).is_ok();
                let mut found = false;
                while ok && !found {
                    let end = m.szExePath.iter().position(|&c| c == 0).unwrap_or(m.szExePath.len());
                    let path = String::from_utf16_lossy(&m.szExePath[..end]);
                    found = contains_ignore_case(&path, r"\Stardock\Fences\");
                    ok = Module32NextW(snap, &mut m).is_ok();
                }
                let _ = CloseHandle(snap);
                found
            }
        }
        crate::forms::guard(|| rundll_pids().into_iter().any(has_fences)).unwrap_or(false)
    }
    /// Watches a desktop folder: renames move the item in its shelf, deletes and changes drop cached icons.
    pub(crate) fn watch_desktop(&self, dir: &Path) {
        if !dir.is_dir() {
            return;
        }
        let w = self.me.clone();
        // The watcher hands every event to the UI thread itself (C# BeginInvoke from the thread pool).
        let watcher = FolderWatcher::new(dir, move |ev| {
            let Some(a) = w.upgrade() else { return };
            match ev {
                FsEvent::Renamed { old, new } => {
                    IconCache::forget(Some(&old));
                    let renamed = a.layout.borrow_mut().rename(&old, &new);
                    if renamed {
                        a.save_soon();
                    }
                    a.keeper.sync();
                }
                // A deleted item stays in its shelf's list but is not shown: launchers often delete a shortcut and
                // write it again on update, and it should come back to the same shelf.
                FsEvent::Deleted(path) => {
                    IconCache::forget(Some(&path));
                    a.keeper.sync();
                }
                FsEvent::Changed(path) => IconCache::forget(Some(&path)),
                // Not handled (as in C#): new files are found by the keeper's check (the item count changes).
                FsEvent::Created(_) => {}
            }
        });
        if let Some(watcher) = watcher {
            self.watchers.borrow_mut().push(watcher);
        }
    }

    // ---- Shelves -------------------------------------------------------------------------------------------------

    /// Makes the window for a shelf (shown unless everything is hidden or in --shots).
    pub fn add_window(&self, model_id: &str) -> Rc<ShelfWindow> {
        let w = ShelfWindow::new(&self.rc(), model_id);
        self.windows.borrow_mut().push(w.clone());
        if !self.hidden_all.get() && !self.shot_mode {
            w.base.show();
        }
        w
    }
    /// Every layer, then every shelf, right above the desktop.
    pub fn place_all(&self) {
        // The layers first, right above the desktop, then the shelves above them.
        for l in self.layers() {
            l.place_above_desktop();
        }
        let windows = self.windows.borrow().clone();
        for w in windows {
            w.place_above_desktop();
        }
    }
    /// Every shelf re-reads its items, then the layers reload.
    pub fn refresh(&self) {
        let windows = self.windows.borrow().clone();
        for w in windows {
            w.load_items();
        }
        self.reload_layers(false);
    }
    /// The menu after a box is drawn; `closed` runs when it closes (the box can go then).
    pub(crate) fn on_box_drawn(&self, r: Rect, at: Point, closed: Option<Box<dyn FnOnce()>>) {
        let mut m = ThemedMenuRenderer::menu(self.theme.get(), L::ar());
        let w = self.me.clone();
        m.add(MenuItem::new(&L::t("CreateShelfHere")).glyph(Art::ICON_ADD).on_click(move || {
            if let Some(a) = w.upgrade() {
                a.new_shelf(r);
            }
        }));
        m.add(MenuItem::new(&L::t("Cancel")));
        // Deferred, so the chosen item's click runs first and then the box goes (C# Closed + BeginInvoke).
        m.on_closed(move || {
            crate::forms::invoke(move || {
                if let Some(c) = closed {
                    c();
                }
            })
        });
        m.show(at);
    }
    /// "New shelf" from the desktop's right-click menu: a shelf where the menu was opened.
    pub fn new_shelf_at_menu(&self) {
        let at = self.last_desktop_menu_at.take().unwrap_or_else(crate::forms::cursor_position);
        let scr = Screen::from_point(at);
        let s = ShelvesApp::get_scale(&scr);
        self.new_shelf(Rect::new(at.x, at.y, (320.0 * s) as i32, (240.0 * s) as i32));
    }
    /// A new, empty shelf over a screen rectangle; its title is ready to type.
    pub fn new_shelf(&self, r: Rect) -> Rc<ShelfWindow> {
        let scr = Screen::from_rectangle(r);
        let work = scr.working_area.to_box();
        let s = if scr.bounds.width > 0 { ShelvesApp::get_scale(&scr) } else { 1.0 };
        let (b, edge) = new_shelf_box(r, work, s);
        let icon_size = self.settings.borrow().default_icon_size;
        let m =
            ShelfModel { monitor: scr.device_name.clone(), rel: ShelfGeometry::to_rel(b, work), icon_size, edge, ..ShelfModel::default() };
        let id = m.id.clone();
        self.layout.borrow_mut().shelves.push(m);
        self.save_soon();
        let w = self.add_window(&id);
        // Deferred, so the name box opens once the window is up. (The C# threw here while everything was hidden, as
        // the window had no handle; posting it anyway is harmless.)
        let ww = Rc::downgrade(&w);
        crate::forms::invoke(move || {
            if let Some(w) = ww.upgrade() {
                w.start_title_rename();
            }
        });
        w
    }
    /// C# `GetScale(screen)`: the monitor's DPI over 96.
    pub fn get_scale(s: &Screen) -> f32 {
        s.scale()
    }
    /// A new shelf in the middle of a shelf's monitor (or the main one).
    pub fn new_shelf_near(&self, w: Option<&ShelfWindow>) {
        let scr = w.map(|w| w.monitor()).unwrap_or_else(Screen::primary_screen);
        let s = ShelvesApp::get_scale(&scr);
        self.new_shelf(centered_shelf_rect(scr.working_area, s));
    }
    /// Removes a shelf's model (by id) and window from the app, and closes the window.
    fn remove_shelf(&self, w: &Rc<ShelfWindow>) {
        w.detach();
        {
            let mut l = self.layout.borrow_mut();
            if let Some(i) = l.index_of_id(w.model_id()) {
                l.shelves.remove(i);
            }
        }
        self.windows.borrow_mut().retain(|x| !Rc::ptr_eq(x, w));
        w.base.close();
        w.base.dispose();
    }
    /// Deletes a shelf after asking; its icons go back to the desktop.
    pub fn delete_shelf(&self, w: &ShelfWindow) {
        let title = {
            let t = w.model().title;
            if t.is_empty() { L::t("DefaultTitle") } else { t }
        };
        if !ShelvesApp::confirm(&L::f("DeleteShelfAsk", &[&title])) {
            return;
        }
        let items: Vec<String> = w.model().all_items().map(String::from).collect();
        for n in &items {
            self.layout.borrow_mut().unshelve(n);
            self.keeper.unhide(n, None);
        }
        // Keep the window alive until it is closed (the caller may only hold a reference).
        let rc = self.windows.borrow().iter().find(|x| std::ptr::eq(Rc::as_ptr(x), w)).cloned();
        match rc {
            Some(rc) => self.remove_shelf(&rc),
            None => {
                // A detached window's shelf is already gone; a shelf now under the same id (put back by a restore
                // while this box was open) is another shelf and stays (C# removed the window's own object, a no-op).
                if !w.is_detached() {
                    let mut l = self.layout.borrow_mut();
                    if let Some(i) = l.index_of_id(w.model_id()) {
                        l.shelves.remove(i);
                    }
                }
                w.base.close();
                w.base.dispose();
            }
        }
        self.save_soon();
    }
    /// Hides (or shows again) every shelf and every desktop icon.
    pub fn toggle_hide_all(&self) {
        let hidden = !self.hidden_all.get();
        self.hidden_all.set(hidden);
        if self.view.attached() && !self.layer_mode() {
            self.show_explorer_list(!hidden);
        }
        for l in self.layers() {
            if hidden {
                l.base.hide();
            } else if !self.no_icons() {
                l.base.show();
                l.place_above_desktop();
            }
        }
        let windows = self.windows.borrow().clone();
        for w in windows {
            if hidden {
                w.base.hide();
            } else {
                w.base.show();
                w.place_above_desktop();
            }
        }
    }
    /// Monitors changed (deferred from WM_DISPLAYCHANGE).
    pub(crate) fn display_changed(&self) {
        let windows = self.windows.borrow().clone();
        for w in windows {
            w.relayout();
        }
        self.wallpaper.reset();
        self.keeper.sync();
        self.ensure_layers();
        self.repaint_desktop();
        // A game leaving full screen changes the mode more than once; paint again once it has settled.
        let w = self.me.clone();
        Timer::once(1500, move || {
            if let Some(a) = w.upgrade() {
                a.repaint_desktop();
            }
        });
    }
    /// Theme, colours or desktop settings changed (deferred from WM_SETTINGCHANGE and friends).
    pub(crate) fn preference_changed(&self, c: UserPreferenceCategory) {
        use UserPreferenceCategory::*;
        if matches!(c, General | Color | VisualStyle | Desktop) {
            self.theme.set(Theme::current());
            Native::refresh_dark_mode();
            self.label_shadows.set(Native::label_shadows());
            self.wallpaper.reset();
        }
    }

    // ---- Saving, snapshots ---------------------------------------------------------------------------------------

    /// Saves the layout 800 ms after the last change (each call restarts the wait). No-op in --shots.
    pub fn save_soon(&self) {
        if self.shot_mode {
            return;
        }
        self.save_timer.stop();
        self.save_timer.start();
    }
    /// A hash of every list-view position (compared within the process only).
    pub(crate) fn positions_hash(&self) -> u64 {
        hash_positions(&self.view.positions())
    }
    /// Writes layout.json now (with the desk spots once they are known).
    pub(crate) fn save_now(&self) {
        if self.desk_known.get() && self.view.attached() && !self.keeper.paused() {
            let spots = self.keeper.desk_spots();
            self.layout.borrow_mut().desk = spots;
        }
        let r = LayoutStore::save(&ShelvesApp::layout_path(), &self.layout.borrow());
        if let Err(e) = r {
            Log::error(&e);
        }
    }
    /// Writes settings.json (IO errors logged).
    pub fn save_settings(&self) {
        let r = self.settings.borrow().save(&ShelvesApp::settings_path());
        if let Err(e) = r {
            Log::error(&e);
        }
    }
    /// A named snapshot of the layout now ("Snapshot <date time>").
    pub fn save_snapshot(&self) {
        let name = L::f("SnapshotName", &[&L::format_g(DateTime::now())]);
        let layout = self.layout.borrow().clone();
        if let Err(e) = self.snapshots.save(&layout, &name, false, DateTime::now()) {
            Log::error(&e);
        }
    }
    /// Puts a snapshot's layout back (after asking; an automatic snapshot of the current one first).
    pub fn restore_snapshot(&self, snap: &Snapshot) {
        if !ShelvesApp::confirm(&L::f("RestoreSnapshotAsk", &[&snap.name])) {
            return;
        }
        // So the restore can be undone.
        if !self.auto_snapshot() {
            return;
        }
        let mut next = snap.layout.clone();
        // Keep every saved home: icons parked now must still find their way back.
        for (k, v) in self.layout.borrow().home.iter() {
            next.home.try_add(k, *v);
        }
        let windows = self.windows.borrow().clone();
        for w in &windows {
            w.detach();
            w.base.close();
            w.base.dispose();
        }
        self.windows.borrow_mut().clear();
        let mut next = LayoutStore::migrate(next);
        next.make_ids_unique();
        *self.layout.borrow_mut() = next;
        self.keeper.sync();
        let ids: Vec<String> = self.layout.borrow().shelves.iter().map(|m| m.id.clone()).collect();
        for id in ids {
            self.add_window(&id);
        }
        self.save_soon();
    }
    /// Adds Stardock Fences' fences as shelves (a snapshot is taken first, so it can be undone).
    pub fn import_fences(&self) {
        let size = self.settings.borrow().default_icon_size;
        self.add_imported(FencesReader::read(size));
    }
    /// Asks for one of Fences' backup files (its daily snapshots, or a .reg export) and imports it.
    pub fn import_fences_backup(&self) {
        let title = L::t("ImportFencesFile");
        let title = title.trim_end_matches('…');
        let filter = format!("{} (*.xml;*.reg)|*.xml;*.reg", L::t("FencesBackupFilter"));
        let backups = FencesReader::backup_folder();
        let initial = if backups.is_dir() { backups } else { crate::sys::env::documents_dir() };
        let Some(file) = dialogs::open_file(None, title, &filter, Some(&initial)) else { return };
        let size = self.settings.borrow().default_icon_size;
        let shelves = FencesReader::read_file(&file, size);
        if shelves.is_empty() {
            dialogs::message_box(
                None,
                &L::t("NotFencesBackup"),
                &L::t("AppName"),
                MessageBoxButtons::Ok,
                MessageBoxIcon::Warning,
                MessageBoxDefaultButton::Button1,
                L::ar(),
            );
            return;
        }
        self.add_imported(shelves);
    }
    /// Imports a Fences backup file without asking (--import-fences-file at start).
    pub fn import_fences_file(&self, path: &Path) {
        let size = self.settings.borrow().default_icon_size;
        self.add_imported(FencesReader::read_file(path, size));
    }
    /// Adds imported shelves (replacing earlier imports with the same title), then syncs and saves.
    pub(crate) fn add_imported(&self, shelves: Vec<ShelfModel>) {
        if shelves.is_empty() {
            return;
        }
        if !self.auto_snapshot() {
            return;
        }
        let count = shelves.len();
        for m in shelves {
            // Importing again replaces the shelf of the same name rather than adding a second one.
            let windows = self.windows.borrow().clone();
            let same: Vec<Rc<ShelfWindow>> = windows
                .iter()
                .filter(|w| {
                    let wm = w.model();
                    wm.title == m.title && wm.portal_ref().is_none()
                })
                .cloned()
                .collect();
            for w in &same {
                self.remove_shelf(w);
            }
            // An icon belongs to one shelf only.
            {
                let mut l = self.layout.borrow_mut();
                for n in m.items_ref() {
                    l.unshelve(n);
                }
            }
            let id = m.id.clone();
            self.layout.borrow_mut().shelves.push(m);
            self.add_window(&id);
        }
        self.keeper.sync();
        self.save_now();
        self.balloon(5000, &L::f("ImportedFences", &[&count]), ToolTipIcon::Info, false);
    }
    /// Every icon back on the desktop and no shelves (after asking).
    pub fn restore_desktop(&self) {
        if !ShelvesApp::confirm(&L::t("RestoreDesktopAsk")) {
            return;
        }
        if !self.auto_snapshot() {
            return;
        }
        let windows = self.windows.borrow().clone();
        for w in &windows {
            w.detach();
            w.base.close();
            w.base.dispose();
        }
        self.windows.borrow_mut().clear();
        self.layout.borrow_mut().shelves.clear();
        self.keeper.restore_all();
        self.layout.borrow_mut().home.clear();
        self.keeper.sync();
        self.save_now();
    }

    // ---- Tray ----------------------------------------------------------------------------------------------------

    /// The tray menu (left or right click on the tray icon).
    pub(crate) fn show_tray_menu(&self) {
        let s = self.settings.borrow().clone();
        let mut m = ThemedMenuRenderer::menu(self.theme.get(), L::ar());
        let item = |text: &str, glyph: Option<&str>, click: fn(&ShelvesApp)| -> MenuItem {
            let w = self.me.clone();
            let it = MenuItem::new(text).on_click(move || {
                if let Some(a) = w.upgrade() {
                    click(&a);
                }
            });
            match glyph {
                Some(g) => it.glyph(g),
                None => it,
            }
        };
        let mut header = MenuItem::new(&format!("{} v{}", L::t("AppName"), Updater::current_text())).enabled(false);
        if let Some(bmp) = ShelvesApp::app_icon().and_then(|i| i.to_bitmap()) {
            header = header.image(Rc::new(bmp));
        }
        m.add(header);
        m.add(MenuItem::separator());
        m.add(item(&L::t("NewShelf"), Some(Art::ICON_ADD), |a| a.new_shelf_near(None)));
        m.add(item(&L::t(if self.hidden_all.get() { "ShowAll" } else { "HideAll" }), Some(Art::ICON_HIDE), |a| a.toggle_hide_all()));

        let mut snaps = vec![item(&L::t("SaveSnapshot"), Some(Art::ICON_ADD), |a| a.save_snapshot())];
        let list = self.snapshots.list();
        if !list.is_empty() {
            snaps.push(MenuItem::separator());
        }
        let auto_name = L::t("AutoSnapshot");
        for (_, snap) in list.iter().take(15) {
            let label = snapshot_label(snap, &auto_name, L::format_g);
            let w = self.me.clone();
            let snap = snap.clone();
            snaps.push(MenuItem::new(&label).on_click(move || {
                if let Some(a) = w.upgrade() {
                    a.restore_snapshot(&snap);
                }
            }));
        }
        if list.is_empty() {
            snaps.push(MenuItem::new(&L::t("NoSnapshots")).enabled(false));
        }
        m.add(MenuItem::new(&L::t("Snapshots")).glyph(Art::ICON_SNAPSHOT).submenu(snaps));
        m.add(item(&L::t("RestoreDesktop"), Some(Art::ICON_RESTORE), |a| a.restore_desktop()));
        if FencesReader::available() {
            m.add(item(&L::t("ImportFences"), Some(Art::ICON_ADD), |a| a.import_fences()));
        }
        m.add(item(&L::t("ImportFencesFile"), Some(Art::ICON_OPEN), |a| a.import_fences_backup()));
        m.add(MenuItem::separator());
        m.add(
            item(&L::t("AlignToGrid"), None, |a| {
                let on = !a.settings.borrow().align_to_grid;
                a.set_align_to_grid(on);
            })
            .checked(s.align_to_grid),
        );
        // Only means something while Shelves draws the desktop and snaps to the grid.
        m.add(
            item(&L::t("ShowGridSlots"), None, |a| {
                let on = !a.settings.borrow().show_grid_slots;
                a.set_show_grid_slots(on);
            })
            .checked(s.show_grid_slots)
            .enabled(s.align_to_grid && s.draw_desktop),
        );
        m.add(
            item(&L::t("DrawDesktop"), None, |a| {
                let on = !a.settings.borrow().draw_desktop;
                a.set_draw_desktop(on);
            })
            .checked(s.draw_desktop),
        );
        m.add(
            item(&L::t("StartWithWindows"), None, |a| {
                let on = {
                    let mut st = a.settings.borrow_mut();
                    st.start_with_windows = !st.start_with_windows;
                    st.start_with_windows
                };
                a.save_settings();
                Autostart::apply(on, true);
            })
            .checked(s.start_with_windows),
        );
        m.add(item(&L::t("Settings"), Some(Art::ICON_SETTINGS), |a| a.open_settings(false)));
        m.add(item(&L::t("CheckForUpdates"), Some(Art::ICON_UPDATE), |a| a.open_settings(true)));
        m.add(MenuItem::separator());
        m.add(item(&L::t("Exit"), Some(Art::ICON_EXIT), |a| a.exit_thread()));
        // A tray menu needs the foreground, or it will not close when clicking elsewhere.
        Native::set_foreground_window(crate::forms::app::message_hwnd());
        m.show(crate::forms::cursor_position());
    }
    /// Opens the settings window (or brings it forward), on the Updates page when `updates`.
    pub fn open_settings(&self, updates: bool) {
        let open = self.settings_form.borrow().clone();
        if let Some(f) = open
            && !f.base.is_disposed()
        {
            f.base.activate();
            if updates {
                f.show_updates();
            }
            return;
        }
        let f = SettingsForm::new(&self.rc());
        *self.settings_form.borrow_mut() = Some(f.clone());
        let w = self.me.clone();
        f.base.closed.add(move |_| {
            if let Some(a) = w.upgrade() {
                let old = a.settings_form.borrow_mut().take();
                drop(old);
            }
        });
        f.base.show();
        if updates {
            f.show_updates();
        }
    }
    /// Settings changed: language, look, roll-up behaviour.
    pub fn apply_settings(&self) {
        self.save_settings();
        let (language, start) = {
            let s = self.settings.borrow();
            (s.language.clone(), s.start_with_windows)
        };
        L::apply(&language);
        self.tray.set_text(&L::t("AppName"));
        Autostart::apply(start, true);
        let windows = self.windows.borrow().clone();
        for w in windows {
            w.repaint();
        }
    }
    /// The daily update check (silent on every failure); a balloon when an update is out.
    pub(crate) fn check_updates_quietly(&self) {
        self.settings.borrow_mut().last_update_check = DateTime::utc_now();
        self.save_settings();
        let w = self.me.clone();
        Updater::check_async(move |r| {
            // Every failure stays silent (C# caught HTTP, timeout and JSON errors; the rest faulted the task unseen).
            let Ok(Some(rel)) = r else { return };
            if let Some(a) = w.upgrade() {
                a.balloon(8000, &L::f("UpdateAvailable", &[&rel.version]), ToolTipIcon::Info, true);
            }
        });
    }
    /// The update balloon was clicked.
    pub(crate) fn open_updates(&self) {
        self.open_settings(true);
    }
    /// Called before an update installs: a snapshot to fall back on. False when the snapshot could not be written:
    /// the update must not install then (C# threw out of `InstallAsync`).
    #[must_use]
    pub fn before_update(&self) -> bool {
        if !self.auto_snapshot() {
            return false;
        }
        self.save_now();
        true
    }

    // ---- Exit ----------------------------------------------------------------------------------------------------

    /// Puts the desktop back the way Windows had it: every icon visible, auto arrange as it was. Safe to run twice and
    /// from the panic path (errors logged).
    pub fn restore_explorer(&self) {
        let layers = self.layers();
        for l in &layers {
            let _ = crate::forms::guard(|| {
                l.base.close();
                l.base.dispose();
            });
        }
        self.layers.layers.borrow_mut().clear();
        // The last references go here, outside the borrow: a layer's drop releases COM objects (a drag source's data
        // object proxy), which can run messages that read the layer list.
        drop(layers);
        let ok = crate::forms::guard(|| {
            if !self.view.attached() {
                self.view.attach();
            }
            if self.view.attached() {
                self.keeper.restore_all();
                ShelvesApp::thaw(self.view.list_view());
                self.show_explorer_list(true);
                if self.auto_arrange_was_on.get() {
                    self.view.set_folder_flags(DesktopView::FWF_AUTOARRANGE, DesktopView::FWF_AUTOARRANGE);
                }
                // Hand grid alignment back to Windows, now that no icon needs to be off screen.
                let align = self.settings.borrow().align_to_grid;
                if align {
                    self.view.set_folder_flags(DesktopView::FWF_SNAPTOGRID, DesktopView::FWF_SNAPTOGRID);
                }
            }
        })
        .is_some();
        if !ok {
            // The panic is logged by the hook (C# Log.Error). Never leave the desktop without icons: show Explorer's
            // list the plain way (main's fatal path does the same when it sees a failure; here it is caught).
            ShelvesApp::emergency_show_icons();
        }
    }
    /// C# `ExitThread()` -> `ExitThreadCore()`: saves, restores Explorer, unhooks, removes the tray icon, closes every
    /// window, then ends the message loop (`forms::app::exit`). Runs once.
    pub fn exit_thread(&self) {
        if self.exiting.replace(true) {
            return;
        }
        self.check_timer.stop();
        self.slow_timer.stop();
        self.save_now();
        self.restore_explorer();
        let fg = self.foreground_hook.replace(HWINEVENTHOOK::default());
        if !fg.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(fg);
            }
        }
        let mv = self.move_hook.replace(HWINEVENTHOOK::default());
        if !mv.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(mv);
            }
        }
        let input = self.input.borrow().clone();
        if let Some(input) = input {
            input.dispose();
        }
        let watchers = std::mem::take(&mut *self.watchers.borrow_mut());
        drop(watchers);
        let windows = self.windows.borrow().clone();
        for w in &windows {
            w.base.close();
            w.base.dispose();
        }
        self.tray.set_visible(false);
        self.tray.dispose();
        self.view.dispose();
        // C# messages.DestroyHandle(): the message window is the forms runtime's (timers and invokes live on it until
        // the loop ends); only our handlers go.
        let _ = self.messages.borrow_mut().take();
        crate::forms::app::exit();
    }
}

/// A hash of list-view positions (C# `HashCode` over every `Pt`; only compared within the process).
fn hash_positions(positions: &[Pt]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in positions {
        p.hash(&mut h);
    }
    h.finish()
}

/// C# `ShelvesApp.MessageWindow`: the broadcast messages the app answers. The hidden top-level window itself is the
/// forms runtime's (`forms::app::message_hwnd`); this registers the handlers for TaskbarCreated (Explorer restarted)
/// and the `Shelves.*` messages a second launch broadcasts.
pub struct MessageWindow;

impl MessageWindow {
    /// Registers the handlers (each upgrades `app` and calls it: `explorer_restarted`, `open_settings(false)`,
    /// `exit_thread`, `import_fences`, `new_shelf_at_menu`). The message ids are the forms runtime's to dispatch.
    pub fn new(app: Weak<ShelvesApp>) -> MessageWindow {
        use crate::forms::app::on_registered_message;
        let on = |name: &str, f: fn(&ShelvesApp)| {
            let w = app.clone();
            on_registered_message(name, move |_, _| {
                if let Some(a) = w.upgrade() {
                    f(&a);
                }
            });
        };
        // The tray icon itself is added again by forms (WinForms' NotifyIcon did that on its own).
        on("TaskbarCreated", |a| a.explorer_restarted());
        on(ShelvesApp::SHOW_MESSAGE, |a| a.open_settings(false));
        on(ShelvesApp::EXIT_MESSAGE, |a| a.exit_thread());
        on(ShelvesApp::IMPORT_MESSAGE, |a| a.import_fences());
        on(ShelvesApp::NEW_SHELF_MESSAGE, |a| a.new_shelf_at_menu());
        MessageWindow
    }
}

/// "New shelf" in the desktop's own right-click menu: a shell verb on the desktop background that runs Shelves with
/// --new-shelf (which also starts Shelves if it is not running). Nothing is loaded into Explorer. It is written
/// machine-wide, because some Windows 11 builds (26300 at least) leave per-user entries out of the menu. That needs
/// admin rights, so Shelves relaunches itself elevated for that one step.
pub struct DesktopMenu;

impl DesktopMenu {
    pub const KEY: &'static str = r"Software\Classes\DesktopBackground\Shell\Shelves.NewShelf";

    /// This exe's path.
    pub(crate) fn exe() -> String {
        crate::sys::env::process_path().to_string_lossy().into_owned()
    }
    /// The verb's command line (`"<exe>" --new-shelf`).
    pub(crate) fn command(exe: &str) -> String {
        format!("\"{exe}\" --new-shelf")
    }
    /// The verb's icon (`"<exe>",0`).
    pub(crate) fn icon(exe: &str) -> String {
        format!("\"{exe}\",0")
    }
    /// True when the entry is there and runs this copy of Shelves.
    pub fn installed() -> bool {
        let Some(k) = RegKey::open(Hive::LocalMachine, &format!(r"{}\command", DesktopMenu::KEY), false) else { return false };
        matches!(k.get_string(""), Some(cmd) if contains_ignore_case(&cmd, &DesktopMenu::exe()))
    }
    /// Adds or removes the entry, asking Windows for admin rights when needed (`sys::process::run_elevated_and_wait`
    /// with --install-menu / --remove-menu). False if refused or failed.
    pub fn set(on: bool) -> bool {
        if DesktopMenu::is_admin() {
            return DesktopMenu::write(on);
        }
        // None: the admin prompt was refused (or the child could not start). Messages keep flowing while waiting.
        let exe = crate::sys::env::process_path();
        crate::sys::process::run_elevated_and_wait(&exe, if on { "--install-menu" } else { "--remove-menu" }) == Some(0)
    }
    /// Writes or removes the entry (needs admin rights). Also drops the per-user entry older versions wrote.
    pub fn write(on: bool) -> bool {
        let fail = |what: &str| {
            Log::error(&format!("Desktop menu: could not {what} ({})", DesktopMenu::KEY));
            false
        };
        if !registry::delete_tree(Hive::CurrentUser, DesktopMenu::KEY) {
            return fail("remove the per-user entry");
        }
        if !on {
            return registry::delete_tree(Hive::LocalMachine, DesktopMenu::KEY) || fail("remove the entry");
        }
        let exe = DesktopMenu::exe();
        let Ok(k) = RegKey::create(Hive::LocalMachine, DesktopMenu::KEY) else { return fail("create the entry") };
        if !(k.set_string("MUIVerb", &L::t("NewShelf"))
            && k.set_string("Icon", &DesktopMenu::icon(&exe))
            && k.set_string("Position", "Middle"))
        {
            return fail("write the entry");
        }
        let Ok(c) = k.create_sub("command") else { return fail("create the command") };
        if !c.set_string("", &DesktopMenu::command(&exe)) {
            return fail("write the command");
        }
        true
    }
    /// True when this process runs elevated.
    pub(crate) fn is_admin() -> bool {
        crate::sys::process::is_elevated()
    }
}

/// The Run key entry that starts Shelves with Windows.
pub struct Autostart;

impl Autostart {
    pub const KEY: &'static str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    pub const APPROVED: &'static str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    /// StartupApproved's "enabled" mark (Task Manager writes 03 first for "disabled").
    pub const ENABLED_MARK: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    /// The Run value: the quoted exe path, no arguments.
    pub(crate) fn run_value(exe: &str) -> String {
        format!("\"{exe}\"")
    }

    /// Writes or removes the Run entry. `user_choice`: true when the user just turned it on in Shelves: marks it
    /// enabled even if Task Manager had it disabled. At start-up it only adds a missing mark, so a choice made in Task
    /// Manager stays. Debug builds never register (C# `#if DEBUG`).
    pub fn apply(on: bool, user_choice: bool) {
        if cfg!(debug_assertions) {
            return; // a development build never registers itself
        }
        let fail = |what: &str| Log::error(&format!("Autostart: could not {what}"));
        let Some(k) = RegKey::open(Hive::CurrentUser, Autostart::KEY, true) else { return };
        if on {
            if !k.set_string("Shelves", &Autostart::run_value(&DesktopMenu::exe())) {
                return fail("write the Run entry");
            }
        } else if k.get("Shelves").is_some() && !k.delete_value("Shelves") {
            return fail("remove the Run entry");
        }
        // Recent Windows 11 builds skip a Run entry that has no "enabled" mark in StartupApproved (the list Task
        // Manager's Startup apps page edits). Mark it, or it never starts.
        let Ok(approved) = RegKey::create(Hive::CurrentUser, Autostart::APPROVED) else { return fail("open StartupApproved") };
        if !on {
            approved.delete_value("Shelves");
        } else if (user_choice || approved.get("Shelves").is_none()) && !approved.set_binary("Shelves", &Autostart::ENABLED_MARK) {
            fail("mark the Run entry enabled");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_classes() {
        for c in ["Progman", "WorkerW", "SysListView32", "SHELLDLL_DefView"] {
            assert!(is_desktop_class(c));
        }
        assert!(!is_desktop_class("progman"));
        assert!(!is_desktop_class("Shell_TrayWnd"));
        assert!(!is_desktop_class(""));
    }

    #[test]
    fn contains_ignores_case() {
        assert!(contains_ignore_case(r"C:\Program Files\STARDOCK\fences\Fences.dll", r"\Stardock\Fences\"));
        assert!(!contains_ignore_case(r"C:\Program Files\Stardock\Start11\x.dll", r"\Stardock\Fences\"));
        assert!(contains_ignore_case(r#""C:\APPS\shelves.exe" --new-shelf"#, r"C:\Apps\Shelves.exe"));
    }

    #[test]
    fn burst_settles_after_80_ms_of_all_hidden() {
        // Not all hidden: the clock resets.
        assert_eq!(burst_settled(false, 30, 100), (-1, false));
        // First time all hidden: the clock starts now.
        assert_eq!(burst_settled(true, -1, 100), (100, false));
        assert_eq!(burst_settled(true, 100, 179), (100, false));
        assert_eq!(burst_settled(true, 100, 180), (100, true));
        // A late batch shows: back to waiting.
        assert_eq!(burst_settled(false, 100, 170), (-1, false));
    }

    #[test]
    fn new_shelves_get_a_minimum_size_and_dock_near_edges() {
        let work = CoreBox::new(0, 0, 1920, 1040);
        // A tiny box grows to 160 x 120 and stays inside the work area.
        let (b, e) = new_shelf_box(Rect::new(500, 400, 10, 10), work, 1.0);
        assert_eq!(b, CoreBox::new(500, 400, 160, 120));
        assert_eq!(e, Edge::None);
        // At 150 % the minimum and the docking distance scale (truncated like C#).
        let (b, e) = new_shelf_box(Rect::new(5, 300, 100, 100), work, 1.5);
        assert_eq!(b, CoreBox::new(5, 300, 240, 180));
        assert_eq!(e, Edge::Left);
        // Off the bottom right: clamped in.
        let (b, _) = new_shelf_box(Rect::new(1900, 1000, 320, 240), work, 1.0);
        assert_eq!(b, CoreBox::new(1600, 800, 320, 240));
    }

    #[test]
    fn shelf_near_is_centred() {
        let r = centered_shelf_rect(Rect::new(0, 0, 1920, 1040), 1.0);
        assert_eq!(r, Rect::new(800, 400, 320, 240));
        let r = centered_shelf_rect(Rect::new(1920, 0, 2560, 1400), 1.25);
        assert_eq!(r, Rect::new(1920 + 1280 - 200, 700 - 150, 400, 300));
    }

    #[test]
    fn snapshot_labels() {
        let mut s = Snapshot { name: "Before".into(), auto: false, ..Snapshot::default() };
        assert_eq!(snapshot_label(&s, "Automatic", |_| "x".into()), "Before");
        s.auto = true;
        assert_eq!(snapshot_label(&s, "Automatic", |_| "12/16/2026 3:04 PM".into()), "Automatic  12/16/2026 3:04 PM");
    }

    #[test]
    fn positions_hash_follows_positions() {
        let a = [Pt::new(1, 2), Pt::new(3, 4)];
        let b = [Pt::new(1, 2), Pt::new(3, 5)];
        assert_eq!(hash_positions(&a), hash_positions(&a));
        assert_ne!(hash_positions(&a), hash_positions(&b));
    }

    #[test]
    fn registry_values() {
        assert_eq!(DesktopMenu::command(r"C:\Apps\Shelves.exe"), r#""C:\Apps\Shelves.exe" --new-shelf"#);
        assert_eq!(DesktopMenu::icon(r"C:\Apps\Shelves.exe"), r#""C:\Apps\Shelves.exe",0"#);
        assert_eq!(Autostart::run_value(r"C:\Apps\Shelves.exe"), r#""C:\Apps\Shelves.exe""#);
        assert_eq!(Autostart::ENABLED_MARK.len(), 12);
        assert_eq!(Autostart::ENABLED_MARK[0], 2);
        assert!(Autostart::ENABLED_MARK[1..].iter().all(|b| *b == 0));
    }
}
