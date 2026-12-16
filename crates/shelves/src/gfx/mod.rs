//! `System.Drawing` replacement: GDI+ through the flat API (`windows::Win32::Graphics::GdiPlus`), so shapes, text
//! and images render exactly as the C# app drew them, plus GDI text (`TextRenderer`) and DIB helpers.
//!
//! Rules:
//! - Call [`startup`] once before any drawing (done by `forms::app::init`; tests and dev tools may call it again).
//! - Every handle type frees itself on `Drop` (C# `using`). None of them is `Send`: GDI+ objects stay on the thread
//!   that made them (the UI thread).
//! - Drawing calls ignore GDI+ failures (the C# ones threw; nothing in the app caught them). Constructors that can fail
//!   for bad input have a `try_` form returning `Option`.
//! - Point-size fonts resolve to pixels at the DPI you give (see [`Font::from_points`]); GDI+ itself only ever sees
//!   pixel fonts.

pub mod bitmap;
pub mod color;
pub mod dib;
pub mod drawing;
pub mod font;
pub mod geom;
pub mod graphics;
pub mod icon;
pub mod text_renderer;

pub use bitmap::{Bitmap, ImageLockMode, PixelFormat};
pub use color::Color;
pub use dib::{DibSection, push_layered};
pub use drawing::{
    Brush, DashStyle, GraphicsPath, ImageAttributes, LinearGradientBrush, LinearGradientMode, Matrix, Pen, SolidBrush, StringAlignment,
    StringFormat, StringFormatFlags, StringTrimming,
};
pub use font::{Font, FontFamily, FontStyle};
pub use geom::{Padding, Point, PointF, Rect, RectF, Size, SizeF};
pub use graphics::{CompositingMode, Graphics, InterpolationMode, PixelOffsetMode, SmoothingMode, TextRenderingHint};
pub use icon::Icon;
pub use text_renderer::{TextFormatFlags, TextRenderer};

use std::sync::Once;
use windows::Win32::Graphics::GdiPlus::{GdiplusStartup, GdiplusStartupInput, Ok as GpOk, Status};

static STARTUP: Once = Once::new();

/// `GdiplusStartup`, once per process (never shut down: the process ends with the UI thread). Safe to call again.
pub fn startup() {
    STARTUP.call_once(|| unsafe {
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let mut token = 0usize;
        let status = GdiplusStartup(&mut token, &input, std::ptr::null_mut());
        debug_assert_eq!(status, GpOk, "GdiplusStartup failed");
    });
}

/// Runs `f` with a Graphics over a 1 x 1 bitmap, made once per thread: for `measure_string` and `Font::get_height`
/// outside painting (C# kept `static readonly Graphics measure = Graphics.FromImage(new Bitmap(1, 1))`).
pub fn with_measure_graphics<R>(f: impl FnOnce(&mut Graphics) -> R) -> R {
    thread_local! {
        // Graphics first: tuple fields drop in order, and the Graphics must go before the bitmap it draws on.
        static MEASURE: std::cell::RefCell<Option<(Graphics, Bitmap)>> = const { std::cell::RefCell::new(None) };
    }
    startup();
    // Take it out while `f` runs, so a nested call (unlikely) makes its own instead of double borrowing.
    let mut slot = MEASURE.with(|m| m.borrow_mut().take()).unwrap_or_else(|| {
        let b = Bitmap::new(1, 1);
        let g = Graphics::from_image(&b);
        (g, b)
    });
    let r = f(&mut slot.0);
    MEASURE.with(|m| *m.borrow_mut() = Some(slot));
    r
}

/// True when a GDI+ call succeeded.
#[inline]
pub(crate) fn ok(s: Status) -> bool {
    s == GpOk
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_measure_and_draw() {
        startup();
        let f = Font::new("Segoe UI", 12.0, FontStyle::REGULAR);
        let sz = with_measure_graphics(|g| g.measure_string("Recycle Bin", &f, 0.0, None));
        assert!(sz.width > 40.0 && sz.height > 10.0, "{sz:?}");
        assert!(f.get_height() > 12.0);
        let wrapped = with_measure_graphics(|g| g.measure_string("one two three four five six", &f, 60.0, None));
        assert!(wrapped.height > sz.height * 1.5, "{wrapped:?}");
        let bmp = Bitmap::new(80, 30);
        {
            let mut g = Graphics::from_image(&bmp);
            g.set_text_rendering_hint(TextRenderingHint::AntiAliasGridFit);
            g.draw_string("Hi", &f, &SolidBrush::new(Color::BLACK), RectF::new(0.0, 0.0, 80.0, 30.0), None);
        }
        let inked = (0..80).any(|x| (0..30).any(|y| bmp.get_pixel(x, y).a > 0));
        assert!(inked);
    }

    #[test]
    fn gdi_text_measures_like_textrenderer() {
        startup();
        let f = Font::from_points("Segoe UI", 9.0, FontStyle::REGULAR, 96);
        assert_eq!(f.size_px(), 12.0);
        let plain = TextRenderer::measure_text("Shelves", &f);
        let tight = TextRenderer::measure_text_with("Shelves", &f, Size::EMPTY, TextFormatFlags::NO_PADDING);
        assert!(plain.width > tight.width, "padding adds width: {plain:?} {tight:?}");
        assert_eq!(plain.height, tight.height);
        assert_eq!(TextRenderer::measure_text("", &f), Size::EMPTY);
    }

    #[test]
    fn glyph_paths_have_ink() {
        startup();
        let p = GraphicsPath::new();
        let fam = FontFamily::new("Segoe UI");
        p.add_string("H", &fam, 0, 100.0, PointF::EMPTY, &StringFormat::generic_typographic());
        let b = p.get_bounds();
        assert!(b.width > 10.0 && b.height > 50.0, "{b:?}");
    }

    #[test]
    fn dib_section_and_png_round_trip() {
        startup();
        let dib = DibSection::new(16, 8).unwrap();
        {
            let bmp = dib.bitmap();
            let mut g = Graphics::from_image(&bmp);
            g.clear(Color::from_argb(128, 255, 0, 0));
        }
        // Premultiplied in the DIB: half alpha, half red.
        let px = dib.pixels()[0];
        assert_eq!(px >> 24, 128);
        assert!(((px >> 16) & 0xFF).abs_diff(128) <= 1);
        let bmp = Bitmap::new(4, 4);
        bmp.set_pixel(1, 2, Color::from_rgb(10, 20, 30));
        let path = std::env::temp_dir().join(format!("shelves-gfx-test-{}.png", std::process::id()));
        assert!(bmp.save_png(&path));
        let back = Bitmap::from_file(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.size(), Size::new(4, 4));
        assert_eq!(back.get_pixel(1, 2), Color::from_rgb(10, 20, 30));
        assert_eq!(back.get_pixel(0, 0).a, 0);
    }

    #[test]
    fn faded_drawing_halves_alpha() {
        startup();
        let src = Bitmap::new(2, 2);
        {
            let mut g = Graphics::from_image(&src);
            g.clear(Color::from_rgb(0, 0, 255));
        }
        let dst = Bitmap::new(2, 2);
        {
            let mut g = Graphics::from_image(&dst);
            g.draw_image_with(&src, RectF::new(0.0, 0.0, 2.0, 2.0), &ImageAttributes::faded(0.5));
        }
        let a = dst.get_pixel(1, 1).a;
        assert!((120..=135).contains(&a), "alpha {a}");
    }

    #[test]
    fn measure_graphics_survives_a_panic_and_thread_exit() {
        // On its own thread, so the slot dropped by the unwind and the thread-local dropped at thread exit both run
        // (Graphics before its bitmap).
        std::thread::spawn(|| {
            startup();
            let f = Font::new("Segoe UI", 12.0, FontStyle::REGULAR);
            let r = std::panic::catch_unwind(|| with_measure_graphics(|_| panic!("measure callback failed")));
            assert!(r.is_err());
            let sz = with_measure_graphics(|g| g.measure_string("Recycle Bin", &f, 0.0, None));
            assert!(sz.width > 40.0, "{sz:?}");
        })
        .join()
        .unwrap();
    }
}
