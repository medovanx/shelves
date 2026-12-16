//! `System.Drawing.Graphics` over a GDI+ `GpGraphics`.

use super::bitmap::Bitmap;
use super::drawing::{Brush, GraphicsPath, ImageAttributes, Pen, StringFormat};
use super::font::Font;
use super::{Color, PointF, Rect, RectF, SizeF, ok};
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::Graphics::GdiPlus::*;
use windows::core::PCWSTR;

/// C# `SmoothingMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SmoothingMode {
    Default = 0,
    HighSpeed = 1,
    HighQuality = 2,
    None = 3,
    AntiAlias = 4,
}

/// C# `TextRenderingHint`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextRenderingHint {
    AntiAliasGridFit = 3,
}

/// C# `InterpolationMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InterpolationMode {
    NearestNeighbor = 5,
    HighQualityBilinear = 6,
    HighQualityBicubic = 7,
}

/// C# `CompositingMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompositingMode {
    SourceOver = 0,
    SourceCopy = 1,
}

/// C# `PixelOffsetMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PixelOffsetMode {
    Default = 0,
    HighQuality = 2,
    Half = 4,
}

fn grect(r: RectF) -> windows::Win32::Graphics::GdiPlus::RectF {
    windows::Win32::Graphics::GdiPlus::RectF { X: r.x, Y: r.y, Width: r.width, Height: r.height }
}

/// C# `GraphicsState` (from [`Graphics::save`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphicsState(u32);

/// C# `Graphics`. Made from a device context (`Graphics.FromHdc`) or an image (`Graphics.FromImage`); freed on drop.
pub struct Graphics {
    g: *mut GpGraphics,
}

impl Graphics {
    /// C# `Graphics.FromHdc`.
    pub fn from_hdc(hdc: HDC) -> Graphics {
        super::startup();
        let mut g = std::ptr::null_mut();
        unsafe { GdipCreateFromHDC(hdc, &mut g) };
        Graphics { g }
    }
    /// C# `Graphics.FromImage`.
    pub fn from_image(bmp: &Bitmap) -> Graphics {
        let mut g = std::ptr::null_mut();
        unsafe { GdipGetImageGraphicsContext(bmp.raw() as *mut GpImage, &mut g) };
        Graphics { g }
    }

    pub fn set_smoothing_mode(&mut self, m: SmoothingMode) {
        unsafe { GdipSetSmoothingMode(self.g, windows::Win32::Graphics::GdiPlus::SmoothingMode(m as i32)) };
    }
    pub fn smoothing_mode(&self) -> SmoothingMode {
        let mut m = windows::Win32::Graphics::GdiPlus::SmoothingMode(0);
        unsafe { GdipGetSmoothingMode(self.g, &mut m) };
        match m.0 {
            1 => SmoothingMode::HighSpeed,
            2 => SmoothingMode::HighQuality,
            3 => SmoothingMode::None,
            4 | 5 => SmoothingMode::AntiAlias,
            _ => SmoothingMode::Default,
        }
    }
    pub fn set_text_rendering_hint(&mut self, h: TextRenderingHint) {
        unsafe { GdipSetTextRenderingHint(self.g, windows::Win32::Graphics::GdiPlus::TextRenderingHint(h as i32)) };
    }
    pub fn set_interpolation_mode(&mut self, m: InterpolationMode) {
        unsafe { GdipSetInterpolationMode(self.g, windows::Win32::Graphics::GdiPlus::InterpolationMode(m as i32)) };
    }
    pub fn set_compositing_mode(&mut self, m: CompositingMode) {
        unsafe { GdipSetCompositingMode(self.g, windows::Win32::Graphics::GdiPlus::CompositingMode(m as i32)) };
    }
    pub fn set_pixel_offset_mode(&mut self, m: PixelOffsetMode) {
        unsafe { GdipSetPixelOffsetMode(self.g, windows::Win32::Graphics::GdiPlus::PixelOffsetMode(m as i32)) };
    }

    /// C# `Clear(color)`.
    pub fn clear(&mut self, c: Color) {
        unsafe { GdipGraphicsClear(self.g, c.to_argb()) };
    }
    pub fn set_clip_rect(&mut self, r: Rect) {
        unsafe { GdipSetClipRectI(self.g, r.x, r.y, r.width, r.height, CombineModeReplace) };
    }
    /// C# `SetClip(path)` (replace).
    pub fn set_clip_path(&mut self, p: &GraphicsPath) {
        unsafe { GdipSetClipPath(self.g, p.raw(), CombineModeReplace) };
    }
    /// C# `IntersectClip(rect)`.
    pub fn intersect_clip(&mut self, r: RectF) {
        unsafe { GdipSetClipRect(self.g, r.x, r.y, r.width, r.height, CombineModeIntersect) };
    }
    pub fn reset_clip(&mut self) {
        unsafe { GdipResetClip(self.g) };
    }
    /// C# `TranslateTransform(dx, dy)` (prepend).
    pub fn translate_transform(&mut self, dx: f32, dy: f32) {
        unsafe { GdipTranslateWorldTransform(self.g, dx, dy, MatrixOrderPrepend) };
    }
    /// C# `RotateTransform(degrees)` (prepend).
    pub fn rotate_transform(&mut self, degrees: f32) {
        unsafe { GdipRotateWorldTransform(self.g, degrees, MatrixOrderPrepend) };
    }
    /// C# `Graphics.Save()`: remembers clip, transform and modes; give the state to [`Graphics::restore`].
    pub fn save(&mut self) -> GraphicsState {
        let mut s = 0u32;
        unsafe { GdipSaveGraphics(self.g, &mut s) };
        GraphicsState(s)
    }
    /// C# `Graphics.Restore(state)` (also how C# code that saved and re-set `g.Clip` is written).
    pub fn restore(&mut self, state: GraphicsState) {
        unsafe { GdipRestoreGraphics(self.g, state.0) };
    }

    pub fn fill_rectangle(&mut self, b: &dyn Brush, r: RectF) {
        unsafe { GdipFillRectangle(self.g, b.gp_brush(), r.x, r.y, r.width, r.height) };
    }
    /// C# `FillRectangle(brush, Rectangle)` (integer form).
    pub fn fill_rect(&mut self, b: &dyn Brush, r: Rect) {
        unsafe { GdipFillRectangleI(self.g, b.gp_brush(), r.x, r.y, r.width, r.height) };
    }
    pub fn draw_rectangle(&mut self, p: &Pen, r: RectF) {
        unsafe { GdipDrawRectangle(self.g, p.raw(), r.x, r.y, r.width, r.height) };
    }
    pub fn fill_ellipse(&mut self, b: &dyn Brush, r: RectF) {
        unsafe { GdipFillEllipse(self.g, b.gp_brush(), r.x, r.y, r.width, r.height) };
    }
    pub fn draw_ellipse(&mut self, p: &Pen, r: RectF) {
        unsafe { GdipDrawEllipse(self.g, p.raw(), r.x, r.y, r.width, r.height) };
    }
    /// C# `FillPie(brush, rect, start, sweep)` (degrees clockwise from +x, y down).
    pub fn fill_pie(&mut self, b: &dyn Brush, r: RectF, start: f32, sweep: f32) {
        unsafe { GdipFillPie(self.g, b.gp_brush(), r.x, r.y, r.width, r.height, start, sweep) };
    }
    pub fn draw_line(&mut self, p: &Pen, x1: f32, y1: f32, x2: f32, y2: f32) {
        unsafe { GdipDrawLine(self.g, p.raw(), x1, y1, x2, y2) };
    }
    pub fn fill_path(&mut self, b: &dyn Brush, path: &GraphicsPath) {
        unsafe { GdipFillPath(self.g, b.gp_brush(), path.raw()) };
    }
    pub fn draw_path(&mut self, p: &Pen, path: &GraphicsPath) {
        unsafe { GdipDrawPath(self.g, p.raw(), path.raw()) };
    }
    pub fn fill_polygon(&mut self, b: &dyn Brush, pts: &[PointF]) {
        let v: Vec<windows::Win32::Graphics::GdiPlus::PointF> =
            pts.iter().map(|p| windows::Win32::Graphics::GdiPlus::PointF { X: p.x, Y: p.y }).collect();
        unsafe { GdipFillPolygon(self.g, b.gp_brush(), v.as_ptr(), v.len() as i32, FillModeAlternate) };
    }

    /// C# `DrawImage(image, RectangleF dest)`: the whole image scaled into `dest`.
    pub fn draw_image(&mut self, img: &Bitmap, dest: RectF) {
        unsafe { GdipDrawImageRect(self.g, img.raw() as *mut GpImage, dest.x, dest.y, dest.width, dest.height) };
    }
    /// C# `DrawImage(image, x, y)` for the app's 96-DPI bitmaps: the image at its pixel size.
    pub fn draw_image_at(&mut self, img: &Bitmap, x: f32, y: f32) {
        self.draw_image(img, RectF::new(x, y, img.width() as f32, img.height() as f32));
    }
    /// C# `DrawImage(image, destRect, srcX, srcY, srcW, srcH, GraphicsUnit.Pixel, attributes)`.
    pub fn draw_image_src(&mut self, img: &Bitmap, dest: RectF, src: RectF, attrs: Option<&ImageAttributes>) {
        unsafe {
            GdipDrawImageRectRect(
                self.g,
                img.raw() as *mut GpImage,
                dest.x,
                dest.y,
                dest.width,
                dest.height,
                src.x,
                src.y,
                src.width,
                src.height,
                UnitPixel,
                attrs.map_or(std::ptr::null(), |a| a.raw() as *const _),
                0,
                std::ptr::null_mut(),
            )
        };
    }

    /// The whole image into `dest` through image attributes (C# `DrawImage(img, destRect, 0, 0, w, h, Pixel, attrs)`).
    #[cfg(test)]
    pub fn draw_image_with(&mut self, img: &Bitmap, dest: RectF, attrs: &ImageAttributes) {
        let src = RectF::new(0.0, 0.0, img.width() as f32, img.height() as f32);
        self.draw_image_src(img, dest, src, Some(attrs));
    }

    /// C# `DrawString(text, font, brush, layoutRectangle, format)`.
    pub fn draw_string(&mut self, text: &str, font: &Font, b: &dyn Brush, layout: RectF, format: Option<&StringFormat>) {
        let w: Vec<u16> = text.encode_utf16().collect();
        let r = grect(layout);
        unsafe {
            GdipDrawString(
                self.g,
                PCWSTR(w.as_ptr()),
                w.len() as i32,
                font.gp(),
                &r,
                format.map_or(std::ptr::null(), |f| f.raw()),
                b.gp_brush(),
            )
        };
    }
    /// C# `MeasureString(text, font, width, format)`: `width` 0 means unbounded (C# `MeasureString(text, font)`).
    pub fn measure_string(&self, text: &str, font: &Font, width: f32, format: Option<&StringFormat>) -> SizeF {
        self.measure_string_ex(text, font, RectF::new(0.0, 0.0, width, 0.0), format).0
    }
    /// The full GDI+ measurement: bounding size, code points fitted and lines filled, within a layout rectangle.
    pub fn measure_string_ex(&self, text: &str, font: &Font, layout: RectF, format: Option<&StringFormat>) -> (SizeF, i32, i32) {
        let w: Vec<u16> = text.encode_utf16().collect();
        let r = grect(layout);
        let mut bb = windows::Win32::Graphics::GdiPlus::RectF::default();
        let (mut fitted, mut lines) = (0, 0);
        let s = unsafe {
            GdipMeasureString(
                self.g,
                PCWSTR(w.as_ptr()),
                w.len() as i32,
                font.gp(),
                &r,
                format.map_or(std::ptr::null(), |f| f.raw()),
                &mut bb,
                &mut fitted,
                &mut lines,
            )
        };
        if ok(s) { (SizeF::new(bb.Width, bb.Height), fitted, lines) } else { (SizeF::default(), 0, 0) }
    }

    /// C# `Graphics.GetHdc()`: GDI+ flushes and hands out its device context. Pair with [`Graphics::release_hdc`].
    pub fn get_hdc(&mut self) -> HDC {
        let mut hdc = HDC::default();
        unsafe { GdipGetDC(self.g, &mut hdc) };
        hdc
    }
    pub fn release_hdc(&mut self, hdc: HDC) {
        unsafe { GdipReleaseDC(self.g, hdc) };
    }
    /// Runs GDI drawing on this Graphics' device context (C# `TextRenderer` did this with `GetHdc`/`ReleaseHdc`).
    pub fn with_hdc<R>(&mut self, f: impl FnOnce(HDC) -> R) -> R {
        let hdc = self.get_hdc();
        let r = f(hdc);
        self.release_hdc(hdc);
        r
    }
    pub fn flush(&mut self) {
        unsafe { GdipFlush(self.g, FlushIntentionFlush) };
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        if !self.g.is_null() {
            unsafe { GdipDeleteGraphics(self.g) };
        }
    }
}
