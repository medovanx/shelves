//! Shelves: group desktop icons into shelves that roll up. The entry point: the command line, the single-instance
//! mutex, and the restart after a crash.
//!
//! Layout: `shelves_app` (the running app), `desktop` (Explorer's desktop, the shell), `ui` (shelf windows, the
//! desktop Shelves draws, the settings window), and the foundation under them: `gfx` (drawing over GDI+), `forms`
//! (windows, menus, dialogs, the message loop), `sys` (environment, registry, processes, folder watching) and
//! `interop::native`. The logic with no Windows code is in the `shelves-core` crate.
//!
//! Never hold a `RefCell` borrow across a call that can run messages (see `forms::control`).

// A GUI app; the dev command lines that print attach to the parent console.
#![windows_subsystem = "windows"]
// A match arm on a constant that was never imported is a catch-all binding (WM_FOO => ...): make that an error.
#![deny(non_snake_case)]

mod common;
mod desktop;
mod devtools;
mod forms;
mod gfx;
mod interop;
mod localization;
mod services;
mod shelves_app;
mod shelves_app_layers;
mod sys;
mod ui;

use crate::desktop::{DesktopView, FencesReader, ItemGroup, ShellOps};
use crate::devtools::{IconMaker, Shots};
use crate::forms::{ContextMenu, Control, CreateParams, Form, MenuItem, Timer};
use crate::gfx::{Bitmap, Color, Point, Rect, Size};
use crate::interop::native::Native;
use crate::services::Log;
use crate::shelves_app::{DesktopMenu, ShelvesApp};
use crate::sys::process::{MutexWait, NamedMutex};
use crate::ui::controls::ThemedMenuRenderer;
use crate::ui::styling::theme::Theme;
use shelves_core::model::{IconSize, format_double};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use windows::Win32::Foundation::POINTL;
use windows::Win32::System::Ole::DROPEFFECT;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, WS_EX_TOOLWINDOW, WS_EX_TOPMOST};

/// The single-instance mutex (C# `Local\Shelves.SingleInstance`).
const MUTEX_NAME: &str = r"Local\Shelves.SingleInstance";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&args));
}

/// Logs every panic with its location and backtrace (C# `Log.Error` in the exception handlers). Recovery happens
/// where the panic is caught: `forms::app::guard` in every Windows callback (log and keep running, as
/// `Application.ThreadException`), or `run_app` below (restore Explorer, restart, as `AppDomain.UnhandledException`
/// and Main's catch).
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        Log::error(&format!("panic: {info}\r\n{bt}"));
    }));
}

/// C# `ApplicationConfiguration.Initialize()` (+ OLE, GDI+, window classes).
fn init_ui() -> bool {
    match forms::app::init() {
        Ok(()) => true,
        Err(e) => {
            Log::error(&format!("UI init failed: {e:?}"));
            false
        }
    }
}

/// C# `Program.Main`.
fn run(args: &[String]) -> i32 {
    install_panic_hook();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let first = args.first().map(String::as_str).unwrap_or("");

    if args.len() > 1 && first == "--shots" {
        if !init_ui() {
            return 1;
        }
        return Shots::run(Path::new(&args[1]));
    }
    if args.len() > 1 && first == "--menu-shot" {
        // A themed menu at a fixed spot, captured with a margin around it to check its edges (local check only).
        if !init_ui() {
            return 1;
        }
        return menu_shot(Path::new(&args[1]));
    }
    if args.len() > 2 && first == "--drop-test" {
        // Drops one desktop item on another through the shell, as a drag onto it does (local check only).
        sys::process::attach_parent_console();
        if !init_ui() {
            return 1;
        }
        return drop_test(args);
    }
    if args.len() > 1 && first == "--menu-icons" {
        // The desktop menu's icons after Shelves fixes them, saved as images (local check only).
        if !init_ui() {
            return 1;
        }
        let v = DesktopView::new();
        if !v.attach() {
            return 1;
        }
        ShellOps::dump_background_menu_icons(&v, Path::new(&args[1]));
        return 0;
    }
    if args.len() > 1 && first == "--compose" {
        if !init_ui() {
            return 1;
        }
        return Shots::compose(Path::new(&args[1]));
    }
    if args.len() > 1 && first == "--render-icon" {
        gfx::startup();
        return IconMaker::run(Path::new(&args[1]));
    }
    if args.len() > 1 && first == "--fences-dump" {
        // Writes what an import from Fences would add, for checking.
        if !init_ui() {
            return 1;
        }
        return fences_dump(args);
    }
    if has("--install-menu") || has("--remove-menu") {
        // The elevated step for the desktop menu entry (started by Settings with an admin prompt).
        return if DesktopMenu::write(has("--install-menu")) { 0 } else { 1 };
    }
    if has("--new-shelf") && NamedMutex::exists(MUTEX_NAME) {
        // From the desktop's right-click menu while Shelves runs: ask it for a new shelf where the menu was.
        Native::allow_set_foreground_window_any();
        broadcast(ShelvesApp::NEW_SHELF_MESSAGE);
        return 0;
    }
    if has("--import-fences") {
        // Asks a running Shelves to add Stardock Fences' fences as shelves.
        broadcast(ShelvesApp::IMPORT_MESSAGE);
        return 0;
    }
    if has("--exit") {
        // Closes a running Shelves cleanly (its icons go back on the desktop).
        broadcast(ShelvesApp::EXIT_MESSAGE);
        return 0;
    }

    let Some(mut mutex) = NamedMutex::new(MUTEX_NAME) else { return 1 };
    // After an update the old version is still exiting: wait for it to let go.
    let wait = if has("--updated") || has("--restarted") { 20_000 } else { 0 };
    let created = !matches!(mutex.wait(wait), MutexWait::TimedOut);
    if !created {
        // Already running: launching again opens the settings.
        Native::allow_set_foreground_window_any();
        broadcast(ShelvesApp::SHOW_MESSAGE);
        return 0;
    }

    if !init_ui() {
        return 1;
    }
    Native::follow_dark_mode();
    let code = run_app(args);
    drop(mutex);
    code
}

/// `PostMessage(HWND_BROADCAST, RegisterWindowMessage(name))`.
fn broadcast(name: &str) {
    let msg = Native::register_window_message(name);
    Native::post_message(HWND_BROADCAST, msg, 0, 0);
}

/// The normal run: the app and its message loop. A panic that escapes (C# `catch (Exception)` in Main and the
/// `AppDomain.UnhandledException` handler) puts Explorer's desktop back and restarts Shelves once.
fn run_app(args: &[String]) -> i32 {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let app_slot: RefCell<Option<Rc<ShelvesApp>>> = RefCell::new(None);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let app = ShelvesApp::new(has("--updated"), false, false);
        *app_slot.borrow_mut() = Some(app.clone());
        // Started from the desktop menu while it was not running: make the shelf once it is up.
        if has("--new-shelf") {
            app.new_shelf_at_menu();
        }
        if let Some(i) = args.iter().position(|a| a == "--import-fences-file")
            && i + 1 < args.len()
        {
            app.import_fences_file(Path::new(&args[i + 1]));
        }
        forms::app::run();
    }));
    match result {
        Ok(()) => 0,
        Err(_) => {
            // Dying: never leave icons parked off screen or the desktop without icons.
            let app = app_slot.borrow_mut().take();
            let restored = app.map(|a| forms::guard(|| a.restore_explorer()).is_some()).unwrap_or(false);
            if !restored {
                ShelvesApp::emergency_show_icons();
            }
            if !has("--restarted") {
                let _ = sys::process::start(&sys::env::process_path(), &["--restarted"]);
            }
            1
        }
    }
}

/// `--menu-shot <png>`: the themed menu at (300, 300) over a white window, captured after 800 ms with an 40 px margin.
fn menu_shot(path: &Path) -> i32 {
    let host = Form::new(CreateParams::popup().with_ex_style(WS_EX_TOOLWINDOW | WS_EX_TOPMOST));
    host.base().set_bounds(Rect::new(220, 220, 400, 300));
    host.base().set_back_color(Some(Color::WHITE));
    host.base().show();
    let mut m = ThemedMenuRenderer::menu(Theme::current(), false);
    for t in ["Rename", "Roll up", "Dock", "Sort by"] {
        m.add(MenuItem::new(t));
    }
    let out = path.to_path_buf();
    let _shot = Timer::once(800, move || {
        let size = ContextMenu::active_bounds().map(|r| r.size()).unwrap_or(Size::new(200, 160));
        if let Some(bmp) = Bitmap::copy_from_screen(Rect::new(260, 260, size.width + 80, size.height + 80)) {
            bmp.save_png(&out);
        }
        ContextMenu::close_active();
    });
    m.show(Point::new(300, 300));
    host.base().close();
    0
}

/// `--drop-test <item> <target> [--no-over] [--attrs]`.
fn drop_test(args: &[String]) -> i32 {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let v = DesktopView::new();
    if !v.attach() {
        return 1;
    }
    let form = Form::new(CreateParams::popup());
    form.base().create_handle();
    let h = form.base().handle();
    let group = ItemGroup::from_desktop(&v, &[args[1].clone()]);
    println!("group={}", group.is_some());
    let Some(group) = group else { return 2 };
    let data = ShellOps::data_object(h, &group);
    let dt = ShellOps::drop_target(h, &args[2]);
    println!("data={} target={}", data.is_some(), dt.is_some());
    let (Some(data), Some(dt)) = (data, dt) else { return 3 };
    let hr = |r: windows::core::Result<()>| r.err().map(|e| e.code().0 as u32).unwrap_or(0);
    let p = POINTL::default();
    let mut effect = DROPEFFECT(7);
    let r = hr(unsafe { dt.DragEnter(&data, MODIFIERKEYS_FLAGS(1), p, &mut effect) });
    println!("enter hr=0x{r:X} effect={}", effect.0);
    if !has("--no-over") {
        effect = DROPEFFECT(7);
        let r = hr(unsafe { dt.DragOver(MODIFIERKEYS_FLAGS(1), p, &mut effect) });
        println!("over hr=0x{r:X} effect={}", effect.0);
    }
    if has("--attrs") {
        println!("droptarget attr={}", ShellOps::is_drop_target(&v, &args[2]));
    }
    let r = hr(unsafe { dt.Drop(&data, MODIFIERKEYS_FLAGS(0), p, &mut effect) });
    println!("drop hr=0x{r:X} effect={}", effect.0);
    // The shell may finish the work on its own thread: keep messages flowing for a moment.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while std::time::Instant::now() < until {
        forms::app::do_events();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    println!("exists after: {}", Path::new(&args[1]).exists());
    0
}

/// `--fences-dump <out> [backup]`: one line per shelf, "Title\tEdge\tRel\tItemCount" (C# record formatting for Rel).
fn fences_dump(args: &[String]) -> i32 {
    let shelves =
        if args.len() > 2 { FencesReader::read_file(Path::new(&args[2]), IconSize::Medium) } else { FencesReader::read(IconSize::Medium) };
    let mut text = String::new();
    for m in &shelves {
        let r = m.rel;
        text.push_str(&format!(
            "{}\t{:?}\tRelBox {{ X = {}, Y = {}, W = {}, H = {} }}\t{}\r\n",
            m.title,
            m.edge,
            format_double(r.x),
            format_double(r.y),
            format_double(r.w),
            format_double(r.h),
            m.items_ref().len()
        ));
    }
    match std::fs::write(&args[1], text) {
        Ok(()) => 0,
        Err(e) => {
            Log::error(&e);
            1
        }
    }
}
