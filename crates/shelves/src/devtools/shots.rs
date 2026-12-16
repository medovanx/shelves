//! `--shots` and `--compose`: the README images, drawn off screen on a made-up wallpaper.

use crate::desktop::Wallpaper;
use crate::forms::{Control, Screen};
use crate::gfx::{
    Bitmap, Brush, Color, Graphics, GraphicsPath, LinearGradientBrush, PixelFormat, PointF, Rect, RectF, SmoothingMode, SolidBrush,
};
use crate::interop::native::Native;
use crate::localization::L;
use crate::services::Log;
use crate::shelves_app::ShelvesApp;
use crate::ui::settings_form::SettingsForm;
use crate::ui::shelf::shelf_window::ShelfWindow;
use crate::ui::styling::theme::Theme;
use shelves_core::geometry::{Box as CoreBox, Edge, ShelfGeometry};
use shelves_core::model::{IconSize, ShelfModel, ShelfTab, new_id};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::GdiPlus::{
    GdipCreatePathGradientFromPath, GdipDeleteBrush, GdipSetPathGradientCenterColor, GdipSetPathGradientSurroundColorsWithCount, GpBrush,
    GpPathGradient,
};
use windows::Win32::UI::WindowsAndMessaging::BringWindowToTop;

/// --shots <dir>: README images drawn off screen on a made-up wallpaper, with shelves showing sample files from a
/// temporary folder. Nothing of the user's own desktop, icons or wallpaper is ever in them. Also --compose.
pub struct Shots;

/// C# `PathGradientBrush` (only what the wallpaper's soft shapes need; gfx has no such brush).
struct PathGradientBrush(*mut GpPathGradient);

impl PathGradientBrush {
    /// C# `new PathGradientBrush(path) { CenterColor = center, SurroundColors = [surround] }`.
    fn new(path: &GraphicsPath, center: Color, surround: Color) -> PathGradientBrush {
        let mut b = std::ptr::null_mut();
        unsafe {
            GdipCreatePathGradientFromPath(path.raw(), &mut b);
            if !b.is_null() {
                GdipSetPathGradientCenterColor(b, center.to_argb());
                let colors = [surround.to_argb()];
                let mut count = 1i32;
                GdipSetPathGradientSurroundColorsWithCount(b, colors.as_ptr(), &mut count);
            }
        }
        PathGradientBrush(b)
    }
}

impl Brush for PathGradientBrush {
    fn gp_brush(&self) -> *mut GpBrush {
        self.0 as *mut GpBrush
    }
}

impl Drop for PathGradientBrush {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDeleteBrush(self.0 as *mut GpBrush) };
        }
    }
}

/// C# `System.Random(seed)` as the sample pictures use it: any repeatable sequence will do (the C# seeded it with
/// `string.GetHashCode()`, which .NET randomises per process, so the pictures were never the same twice anyway).
struct SampleRandom(u64);

impl SampleRandom {
    fn new(seed: i32) -> SampleRandom {
        SampleRandom((seed as u32 as u64) ^ 0x9E37_79B9_7F4A_7C15)
    }
    /// C# `Next(max)`: 0 <= n < max.
    fn next(&mut self, max: i32) -> i32 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33;
        if max <= 0 { 0 } else { (v % max as u64) as i32 }
    }
    /// C# `Next(min, max)`: min <= n < max.
    fn next_range(&mut self, min: i32, max: i32) -> i32 {
        min + self.next(max - min)
    }
}

/// A repeatable hash of a file name (the seed of its sample picture).
fn name_seed(s: &str) -> i32 {
    // FNV-1a.
    let mut h: u32 = 0x811C_9DC5;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h as i32
}

/// The sample files, folder by folder ("name/" is a folder).
const SAMPLE_SETS: [(&str, &[&str]); 5] = [
    ("Work", &["Quarterly report.docx", "Budget.xlsx", "Roadmap.pdf", "Meeting notes.txt", "Pitch.pptx", "Contracts/"]),
    ("Media", &["Sunset.png", "Hills.png", "Holiday.mp4", "Podcast.mp3"]),
    ("Projects", &["Website/", "Mobile app/", "Design.png", "Ideas.txt"]),
    ("Tools", &["Scripts/", "setup.ps1", "config.json"]),
    ("Archive", &["2025/", "2024/", "Old photos.zip"]),
];

/// Logs a file error (the C# let it end the run).
fn check<T>(r: std::io::Result<T>) {
    if let Err(e) = r {
        Log::error(&e);
    }
}

/// C# `new Bitmap(image, w, h)`: a 32bpp ARGB copy of an image scaled to `w` x `h`.
fn scaled(src: &Bitmap, w: i32, h: i32) -> Bitmap {
    let b = Bitmap::new(w, h);
    {
        let mut g = Graphics::from_image(&b);
        g.clear(Color::TRANSPARENT);
        g.draw_image(src, RectF::new(0.0, 0.0, w as f32, h as f32));
    }
    b
}

/// Puts the language and the forced theme back and removes the sample files, however the run ends (C# `finally`).
struct ShotsCleanup(PathBuf);

impl Drop for ShotsCleanup {
    fn drop(&mut self) {
        Native::set_force_dark(None);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Shots {
    /// --shots <dir>: hero images (light, dark) and the settings pages (en, ar). Returns the exit code.
    pub fn run(dir: &Path) -> i32 {
        check(std::fs::create_dir_all(dir));
        // SAFETY: the UI thread is the only thread running at this point (no watcher or worker was started).
        unsafe { std::env::set_var("SHELVES_GLASS", "1") };
        let samples = Shots::make_samples();
        // An empty data folder, so no real layout or snapshot of the user's ever shows up.
        unsafe { std::env::set_var("SHELVES_DATA", samples.join("data")) };
        let _cleanup = ShotsCleanup(samples.clone());
        for dark in [true, false] {
            for lang in ["en", "ar"] {
                L::set_ar(lang == "ar");
                Native::set_force_dark(Some(dark));
                let name = format!("hero-{}-{lang}.png", if dark { "dark" } else { "light" });
                Shots::hero(&dir.join(name), &samples, dark);
            }
        }
        for lang in ["en", "ar"] {
            L::set_ar(lang == "ar");
            Native::set_force_dark(Some(true));
            Shots::settings_pages(dir, lang);
        }
        0
    }
    /// --compose <file>: the real layout drawn over the real wallpaper of the main monitor, for checking how shelves
    /// meet the desktop. Writes a local file only; never used for the README.
    pub fn compose(path: &Path) -> i32 {
        let mon = Screen::primary_screen().bounds;
        let app = ShelvesApp::new(false, false, true);
        app.theme.set(Theme::current());
        let wall = app.wallpaper.sharp(mon);
        let canvas = Bitmap::with_format(mon.width, mon.height, PixelFormat::Format32bppArgb);
        {
            let mut g = Graphics::from_image(&canvas);
            if let Some(wall) = &wall {
                g.draw_image(wall, RectF::new(0.0, 0.0, mon.width as f32, mon.height as f32));
            }
            let ids: Vec<String> = app.layout.borrow().shelves.iter().map(|m| m.id.clone()).collect();
            for id in ids {
                let w = ShelfWindow::new(&app, &id);
                // Open, so the icons show.
                let b = w.open_box();
                if mon.intersects_with(Rect::new(b.x, b.y, b.w, b.h)) {
                    let bmp = w.snapshot(b, 1.0);
                    g.draw_image_at(&bmp, (b.x - mon.x) as f32, (b.y - mon.y) as f32);
                }
                w.base.dispose();
            }
        }
        canvas.save_png(path);
        0
    }
    /// A desktop with five shelves: two floating, one on each side edge, one on the bottom edge.
    pub(crate) fn hero(path: &Path, samples: &Path, dark: bool) {
        let mon = Screen::primary_screen().bounds;
        let (w_px, h_px) = (mon.width, mon.height);
        let wall = Shots::make_wallpaper(w_px, h_px, dark);
        let small = scaled(&wall, w_px / 8, h_px / 8);
        Wallpaper::blur(&small);

        let app = ShelvesApp::new(false, true, false);
        app.theme.set(Theme::current());
        app.wallpaper.set_override(Some(Rc::new(small)));
        app.settings.borrow_mut().opacity = 50;
        let p = |sub: &str| samples.join(sub).to_string_lossy().into_owned();
        let ar = L::ar();
        let tr = |en: &'static str, arabic: &'static str| if ar { arabic } else { en };
        let s = 1.0f32;
        let portal = |title: &str, folder: &str| {
            let mut m = ShelfModel { title: title.to_string(), ..ShelfModel::default() };
            m.set_portal(Some(p(folder)));
            m
        };
        let work = Shots::tabbed(
            tr("Work", "العمل"),
            &[
                (tr("Documents", "المستندات"), &p("Work")),
                (tr("Projects", "المشاريع"), &p("Projects")),
                (tr("Tools", "الأدوات"), &p("Tools")),
            ],
        );
        let media =
            ShelfModel { tint: Some("#5E1F32".into()), opacity: Some(70), pinned: true, ..portal(tr("Media", "الوسائط"), "Media") };
        let projects = ShelfModel {
            edge: Edge::Left,
            tint: Some("#145A5A".into()),
            opacity: Some(55),
            ..portal(tr("Projects", "المشاريع"), "Projects")
        };
        let tools = ShelfModel { edge: Edge::Right, rolled: true, ..portal(tr("Tools", "الأدوات"), "Tools") };
        let archive =
            ShelfModel {
                edge: Edge::Bottom, rolled: true, icon_size: IconSize::Small, ..portal(tr("Archive", "الأرشيف"), "Archive")
            };
        let specs: Vec<(ShelfModel, CoreBox, f64, bool)> = vec![
            (work, CoreBox::new(mon.x + 360, mon.y + 90, 420, 340), 1.0, true),
            (media, CoreBox::new(mon.x + 830, mon.y + 90, 380, 240), 1.0, false),
            (projects, CoreBox::new(mon.x, mon.y + 300, 300, 360), 1.0, false),
            (tools, CoreBox::new(mon.right() - 300, mon.y + 260, 300, 330), 0.0, false),
            (archive, CoreBox::new(mon.x + 520, mon.bottom() - 48 - 260, 440, 260), 0.0, false),
        ];
        let canvas = Bitmap::with_format(w_px, h_px - 48, PixelFormat::Format32bppArgb);
        {
            let mut g = Graphics::from_image(&canvas);
            g.draw_image_at(&wall, 0.0, 0.0);
            for (m, b, roll, hot) in specs {
                let edge = m.edge;
                let id = m.id.clone();
                // A window finds its model in the layout by id (the C# handed it the model object).
                app.layout.borrow_mut().shelves.push(m);
                let w = ShelfWindow::new(&app, &id);
                w.set_hover(hot);
                let bmp = w.snapshot(b, roll);
                let at = ShelfGeometry::lerp(ShelfGeometry::rolled(b, edge, (30.0 * s) as i32, (30.0 * s) as i32), b, roll);
                g.draw_image_at(&bmp, (at.x - mon.x) as f32, (at.y - mon.y) as f32);
                w.base.dispose();
                // The C# never put the samples in the app's layout: take it out again, so each shelf is drawn alone.
                let mut l = app.layout.borrow_mut();
                if let Some(i) = l.index_of_id(&id) {
                    l.shelves.remove(i);
                }
            }
        }
        // The interesting part of the screen, at full size.
        let crop = Rect::new(0, 50, w_px, h_px - 48 - 50);
        if let Some(out) = canvas.clone_area(crop, PixelFormat::Format32bppArgb) {
            out.save_png(path);
        }
        app.wallpaper.set_override(None);
    }
    /// A shelf with one folder per tab.
    pub(crate) fn tabbed(title: &str, tabs: &[(&str, &str)]) -> ShelfModel {
        ShelfModel {
            title: title.to_string(),
            tabs: tabs
                .iter()
                .map(|(name, folder)| ShelfTab { title: name.to_string(), portal: Some(folder.to_string()), ..ShelfTab::default() })
                .collect(),
            ..ShelfModel::default()
        }
    }
    /// A made-up wallpaper (gradient with soft shapes), light or dark.
    pub(crate) fn make_wallpaper(w: i32, h: i32, dark: bool) -> Bitmap {
        let bmp = Bitmap::with_format(w, h, PixelFormat::Format32bppArgb);
        {
            let mut g = Graphics::from_image(&bmp);
            g.set_smoothing_mode(SmoothingMode::AntiAlias);
            let a = if dark { Color::from_rgb(28, 30, 70) } else { Color::from_rgb(150, 170, 245) };
            let b = if dark { Color::from_rgb(70, 30, 90) } else { Color::from_rgb(245, 190, 215) };
            let full = RectF::new(0.0, 0.0, w as f32, h as f32);
            let grad = LinearGradientBrush::with_angle(full, a, b, 35.0);
            g.fill_rectangle(&grad, full);
            // Soft shapes, so the frosted glass has something to blur.
            let blobs: [(f32, f32, f32, Color); 4] = [
                (0.18, 0.25, 0.22, if dark { Color::from_argb(120, 60, 120, 255) } else { Color::from_argb(140, 90, 150, 255) }),
                (0.55, 0.20, 0.18, if dark { Color::from_argb(110, 230, 90, 160) } else { Color::from_argb(130, 255, 140, 180) }),
                (0.85, 0.55, 0.25, if dark { Color::from_argb(110, 40, 180, 200) } else { Color::from_argb(130, 90, 210, 230) }),
                (0.35, 0.85, 0.20, if dark { Color::from_argb(100, 250, 170, 60) } else { Color::from_argb(130, 255, 205, 110) }),
            ];
            for (x, y, r, c) in blobs {
                let rad = r * w as f32;
                let path = GraphicsPath::new();
                path.add_ellipse(RectF::new(x * w as f32 - rad, y * h as f32 - rad, rad * 2.0, rad * 2.0));
                let pg = PathGradientBrush::new(&path, c, Color::with_alpha(0, c));
                g.fill_path(&pg, &path);
            }
        }
        bmp
    }
    /// Sample files with ordinary names, so the shelves show real shell icons. Returns the temporary folder.
    pub(crate) fn make_samples() -> PathBuf {
        let root = std::env::temp_dir().join(format!("ShelvesShots-{}", &new_id()[..8]));
        for (folder, files) in SAMPLE_SETS {
            let d = root.join(folder);
            check(std::fs::create_dir_all(&d));
            for f in files {
                if let Some(sub) = f.strip_suffix('/') {
                    check(std::fs::create_dir_all(d.join(sub)));
                    continue;
                }
                let p = d.join(f);
                if f.ends_with(".png") {
                    Shots::sample_picture(&p, name_seed(f));
                } else {
                    check(std::fs::write(&p, ""));
                }
            }
        }
        root
    }
    /// A small landscape-like picture, so image files get a thumbnail.
    pub(crate) fn sample_picture(path: &Path, seed: i32) {
        let mut rnd = SampleRandom::new(seed);
        let bmp = Bitmap::new(256, 192);
        {
            let mut g = Graphics::from_image(&bmp);
            g.set_smoothing_mode(SmoothingMode::AntiAlias);
            let r = rnd.next_range(60, 140);
            let gg = rnd.next_range(100, 180);
            let sky1 = Color::from_rgb(r, gg, 230);
            let all = RectF::new(0.0, 0.0, 256.0, 192.0);
            let sky = LinearGradientBrush::with_angle(all, sky1, Color::from_rgb(250, 190, 140), 90.0);
            g.fill_rectangle(&sky, all);
            let sun = SolidBrush::new(Color::from_rgb(255, 230, 150));
            g.fill_ellipse(&sun, RectF::new(150.0, 50.0, 50.0, 50.0));
            let hill = SolidBrush::new(Color::from_rgb(60, 110 + rnd.next(40), 90));
            let pts =
                [(0.0, 192.0), (0.0, 120.0), (90.0, 80.0), (170.0, 130.0), (256.0, 100.0), (256.0, 192.0)].map(|(x, y)| PointF::new(x, y));
            g.fill_polygon(&hill, &pts);
        }
        bmp.save_png(path);
    }
    /// The settings window's pages, in a language ("en" or "ar"), one PNG each.
    pub(crate) fn settings_pages(dir: &Path, lang: &str) {
        let app = ShelvesApp::new(false, true, false);
        app.theme.set(Theme::current());
        let f = SettingsForm::new(&app);
        f.base.show();
        for i in 0..f.page_count() {
            f.show_page_for_shot(i as i32);
            Shots::save(&*f, &dir.join(format!("settings-{i}-{lang}.png")));
        }
        f.base.close();
    }
    /// Captures the window as it really looks on screen, but only when nothing covers any part of it.
    pub(crate) fn save(form: &dyn Control, path: &Path) {
        let b = form.base();
        b.set_top_most(true);
        let h = b.handle();
        unsafe {
            let _ = BringWindowToTop(h);
        }
        b.refresh();
        for _ in 0..10 {
            crate::forms::app::do_events();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let mut r = b.bounds();
        let mut wr = RECT::default();
        let got = unsafe {
            DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut wr as *mut RECT as *mut _, std::mem::size_of::<RECT>() as u32)
        };
        if got.is_ok() {
            r = Rect::from_ltrb(wr.left, wr.top, wr.right, wr.bottom);
        }
        let probes = [
            (r.x + 8, r.y + 8),
            (r.right() - 8, r.y + 8),
            (r.x + r.width / 2, r.y + r.height / 2),
            (r.x + 8, r.bottom() - 8),
            (r.right() - 8, r.bottom() - 8),
        ];
        for (x, y) in probes {
            if Native::root_of(Native::window_from_point(crate::gfx::Point::new(x, y))) != h {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                eprintln!("Skipped {name}: the window was covered.");
                return;
            }
        }
        if let Some(bmp) = Bitmap::copy_from_screen(r) {
            bmp.save_png(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabbed_shelf_has_one_portal_per_tab() {
        let m = Shots::tabbed("Work", &[("Documents", r"C:\s\Work"), ("Tools", r"C:\s\Tools")]);
        assert_eq!(m.title, "Work");
        assert_eq!(m.tabs.len(), 2);
        assert_eq!(m.tabs[0].title, "Documents");
        assert_eq!(m.tabs[0].portal.as_deref(), Some(r"C:\s\Work"));
        assert_eq!(m.tabs[1].portal.as_deref(), Some(r"C:\s\Tools"));
        assert!(m.tabs.iter().all(|t| t.items.is_empty()));
        assert_eq!(m.icon_size, IconSize::Medium);
        assert_eq!(m.active, 0);
    }

    #[test]
    fn sample_random_is_repeatable_and_in_range() {
        let mut a = SampleRandom::new(name_seed("Sunset.png"));
        let mut b = SampleRandom::new(name_seed("Sunset.png"));
        for _ in 0..100 {
            let v = a.next_range(60, 140);
            assert_eq!(v, b.next_range(60, 140));
            assert!((60..140).contains(&v));
            let n = a.next(40);
            assert_eq!(n, b.next(40));
            assert!((0..40).contains(&n));
        }
        assert_ne!(name_seed("Sunset.png"), name_seed("Hills.png"));
    }

    #[test]
    fn sample_sets_match_the_shelves() {
        let folders: Vec<&str> = SAMPLE_SETS.iter().map(|(f, _)| *f).collect();
        assert_eq!(folders, ["Work", "Media", "Projects", "Tools", "Archive"]);
        assert_eq!(SAMPLE_SETS.iter().map(|(_, f)| f.len()).sum::<usize>(), 20);
        // Three pictures get thumbnails.
        assert_eq!(SAMPLE_SETS.iter().flat_map(|(_, f)| f.iter()).filter(|f| f.ends_with(".png")).count(), 3);
    }
}
