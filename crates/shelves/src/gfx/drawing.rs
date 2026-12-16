//! Brushes, pens, paths, matrices, image attributes and string formats (`System.Drawing` / `Drawing2D` / `Imaging`).

use super::font::FontFamily;
use super::{Color, PointF, RectF, ok};
use windows::Win32::Graphics::GdiPlus::*;
use windows::core::PCWSTR;

// The windows crate has the getter but not the setter.
windows::core::link!("gdiplus.dll" "system" fn GdipSetStringFormatTrimming(format: *mut GpStringFormat, trimming: windows::Win32::Graphics::GdiPlus::StringTrimming) -> Status);

/// Anything GDI+ can fill with.
pub trait Brush {
    fn gp_brush(&self) -> *mut GpBrush;
}

/// C# `SolidBrush`.
pub struct SolidBrush(*mut GpSolidFill);

impl SolidBrush {
    pub fn new(c: Color) -> SolidBrush {
        let mut b = std::ptr::null_mut();
        unsafe { GdipCreateSolidFill(c.to_argb(), &mut b) };
        SolidBrush(b)
    }
}

impl Brush for SolidBrush {
    fn gp_brush(&self) -> *mut GpBrush {
        self.0 as *mut GpBrush
    }
}

impl Drop for SolidBrush {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDeleteBrush(self.0 as *mut GpBrush) };
        }
    }
}

/// C# `LinearGradientMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinearGradientMode {
    Vertical = 1,
    ForwardDiagonal = 2,
}

/// C# `LinearGradientBrush`.
pub struct LinearGradientBrush(*mut GpLineGradient);

impl LinearGradientBrush {
    /// C# `new LinearGradientBrush(RectangleF, Color, Color, LinearGradientMode)` (wrap mode Tile, like .NET).
    pub fn new(r: RectF, c1: Color, c2: Color, mode: LinearGradientMode) -> LinearGradientBrush {
        let rect = windows::Win32::Graphics::GdiPlus::RectF { X: r.x, Y: r.y, Width: r.width, Height: r.height };
        let mut b = std::ptr::null_mut();
        unsafe {
            GdipCreateLineBrushFromRect(
                &rect,
                c1.to_argb(),
                c2.to_argb(),
                windows::Win32::Graphics::GdiPlus::LinearGradientMode(mode as i32),
                WrapModeTile,
                &mut b,
            )
        };
        LinearGradientBrush(b)
    }
    /// C# `new LinearGradientBrush(RectangleF, Color, Color, float angle)` (angle not scalable, wrap Tile).
    pub fn with_angle(r: RectF, c1: Color, c2: Color, angle: f32) -> LinearGradientBrush {
        let rect = windows::Win32::Graphics::GdiPlus::RectF { X: r.x, Y: r.y, Width: r.width, Height: r.height };
        let mut b = std::ptr::null_mut();
        unsafe { GdipCreateLineBrushFromRectWithAngle(&rect, c1.to_argb(), c2.to_argb(), angle, false, WrapModeTile, &mut b) };
        LinearGradientBrush(b)
    }
}

impl Brush for LinearGradientBrush {
    fn gp_brush(&self) -> *mut GpBrush {
        self.0 as *mut GpBrush
    }
}

impl Drop for LinearGradientBrush {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDeleteBrush(self.0 as *mut GpBrush) };
        }
    }
}

/// C# `DashStyle`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DashStyle {
    Dash = 1,
    Dot = 2,
}

/// C# `Pen` (width in pixels, GDI+ `UnitWorld` as in .NET).
pub struct Pen(*mut GpPen);

impl Pen {
    pub fn new(c: Color, width: f32) -> Pen {
        let mut p = std::ptr::null_mut();
        unsafe { GdipCreatePen1(c.to_argb(), width, UnitWorld, &mut p) };
        Pen(p)
    }
    pub fn set_dash_style(&self, d: DashStyle) -> &Pen {
        unsafe { GdipSetPenDashStyle(self.0, windows::Win32::Graphics::GdiPlus::DashStyle(d as i32)) };
        self
    }
    pub(crate) fn raw(&self) -> *mut GpPen {
        self.0
    }
}

impl Drop for Pen {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDeletePen(self.0) };
        }
    }
}

/// C# `Matrix` (System.Drawing.Drawing2D). Operations prepend, as the .NET overloads without an order do.
pub struct Matrix(*mut windows::Win32::Graphics::GdiPlus::Matrix);

impl Matrix {
    pub fn new() -> Matrix {
        let mut m = std::ptr::null_mut();
        unsafe { GdipCreateMatrix(&mut m) };
        Matrix(m)
    }
    pub fn translate(&self, dx: f32, dy: f32) {
        unsafe { GdipTranslateMatrix(self.0, dx, dy, MatrixOrderPrepend) };
    }
}

impl Default for Matrix {
    fn default() -> Matrix {
        Matrix::new()
    }
}

impl Drop for Matrix {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDeleteMatrix(self.0) };
        }
    }
}

/// C# `GraphicsPath` (fill mode Alternate).
pub struct GraphicsPath(*mut GpPath);

impl GraphicsPath {
    pub fn new() -> GraphicsPath {
        let mut p = std::ptr::null_mut();
        unsafe { GdipCreatePath(FillModeAlternate, &mut p) };
        GraphicsPath(p)
    }
    /// C# `AddArc(x, y, w, h, start, sweep)`. GDI+ refuses a zero-size arc (C# threw); this call is then a no-op.
    pub fn add_arc(&self, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) {
        unsafe { GdipAddPathArc(self.0, x, y, w, h, start, sweep) };
    }
    pub fn add_line(&self, x1: f32, y1: f32, x2: f32, y2: f32) {
        unsafe { GdipAddPathLine(self.0, x1, y1, x2, y2) };
    }
    pub fn add_rectangle(&self, r: RectF) {
        unsafe { GdipAddPathRectangle(self.0, r.x, r.y, r.width, r.height) };
    }
    pub fn add_ellipse(&self, r: RectF) {
        unsafe { GdipAddPathEllipse(self.0, r.x, r.y, r.width, r.height) };
    }
    /// C# `AddString(text, family, (int)style, emSize, origin, format)`: glyph outlines, `em_size` in pixels.
    pub fn add_string(&self, text: &str, family: &FontFamily, style: i32, em_size: f32, origin: PointF, format: &StringFormat) {
        let w: Vec<u16> = text.encode_utf16().collect();
        let layout = windows::Win32::Graphics::GdiPlus::RectF { X: origin.x, Y: origin.y, Width: 0.0, Height: 0.0 };
        unsafe { GdipAddPathString(self.0, PCWSTR(w.as_ptr()), w.len() as i32, family.raw(), style, em_size, &layout, format.raw()) };
    }
    pub fn close_figure(&self) {
        unsafe { GdipClosePathFigure(self.0) };
    }
    /// C# `GetBounds()`: the world bounds of the path (for glyphs, their ink).
    pub fn get_bounds(&self) -> RectF {
        let mut r = windows::Win32::Graphics::GdiPlus::RectF::default();
        let s = unsafe { GdipGetPathWorldBounds(self.0, &mut r, std::ptr::null(), std::ptr::null()) };
        if ok(s) { RectF::new(r.X, r.Y, r.Width, r.Height) } else { RectF::default() }
    }
    /// C# `Transform(matrix)`.
    pub fn transform(&self, m: &Matrix) {
        unsafe { GdipTransformPath(self.0, m.0) };
    }
    pub(crate) fn raw(&self) -> *mut GpPath {
        self.0
    }
}

impl Default for GraphicsPath {
    fn default() -> GraphicsPath {
        GraphicsPath::new()
    }
}

impl Drop for GraphicsPath {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDeletePath(self.0) };
        }
    }
}

/// C# `ColorMatrix` (5x5, row-major, as .NET's `Matrix00`..`Matrix44`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorMatrix(pub [[f32; 5]; 5]);

impl ColorMatrix {
    pub fn identity() -> ColorMatrix {
        let mut m = [[0f32; 5]; 5];
        for (i, row) in m.iter_mut().enumerate() {
            row[i] = 1.0;
        }
        ColorMatrix(m)
    }
    /// The matrix the app uses to fade images: identity with `Matrix33 = k` (alpha times k).
    pub fn alpha(k: f32) -> ColorMatrix {
        let mut m = ColorMatrix::identity();
        m.0[3][3] = k;
        m
    }
}

/// C# `ImageAttributes`.
pub struct ImageAttributes(*mut GpImageAttributes);

impl ImageAttributes {
    pub fn new() -> ImageAttributes {
        let mut a = std::ptr::null_mut();
        unsafe { GdipCreateImageAttributes(&mut a) };
        ImageAttributes(a)
    }
    /// C# `SetColorMatrix(matrix)` (default adjust type, default flags).
    pub fn set_color_matrix(&self, m: &ColorMatrix) {
        let mut cm = windows::Win32::Graphics::GdiPlus::ColorMatrix { m: [0f32; 25] };
        for r in 0..5 {
            for c in 0..5 {
                cm.m[r * 5 + c] = m.0[r][c];
            }
        }
        unsafe { GdipSetImageAttributesColorMatrix(self.0, ColorAdjustTypeDefault, true, &cm, std::ptr::null(), ColorMatrixFlagsDefault) };
    }
    /// An attribute set that multiplies alpha by `k` (C# `new ImageAttributes()` + `SetColorMatrix(new() { Matrix33 = k })`).
    pub fn faded(k: f32) -> ImageAttributes {
        let a = ImageAttributes::new();
        a.set_color_matrix(&ColorMatrix::alpha(k));
        a
    }
    pub(crate) fn raw(&self) -> *mut GpImageAttributes {
        self.0
    }
}

impl Default for ImageAttributes {
    fn default() -> ImageAttributes {
        ImageAttributes::new()
    }
}

impl Drop for ImageAttributes {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDisposeImageAttributes(self.0) };
        }
    }
}

/// C# `StringAlignment`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StringAlignment {
    Near = 0,
    Center = 1,
    Far = 2,
}

/// C# `StringTrimming`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StringTrimming {
    EllipsisCharacter = 3,
    EllipsisWord = 4,
}

/// C# `StringFormatFlags` (bit set).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct StringFormatFlags(pub i32);

impl StringFormatFlags {
    pub const DIRECTION_RIGHT_TO_LEFT: StringFormatFlags = StringFormatFlags(0x1);
    pub const NO_WRAP: StringFormatFlags = StringFormatFlags(0x1000);
}

impl std::ops::BitOr for StringFormatFlags {
    type Output = StringFormatFlags;
    fn bitor(self, o: StringFormatFlags) -> StringFormatFlags {
        StringFormatFlags(self.0 | o.0)
    }
}

impl std::ops::BitOrAssign for StringFormatFlags {
    fn bitor_assign(&mut self, o: StringFormatFlags) {
        self.0 |= o.0;
    }
}

/// C# `StringFormat`.
pub struct StringFormat(*mut GpStringFormat);

impl StringFormat {
    /// C# `new StringFormat()`.
    pub fn new() -> StringFormat {
        let mut f = std::ptr::null_mut();
        unsafe { GdipCreateStringFormat(0, 0, &mut f) };
        StringFormat(f)
    }
    /// A fresh copy of C# `StringFormat.GenericTypographic` (no padding around glyphs, no font fallback line tweaks).
    pub fn generic_typographic() -> StringFormat {
        let mut shared = std::ptr::null_mut();
        let mut f = std::ptr::null_mut();
        unsafe {
            GdipStringFormatGetGenericTypographic(&mut shared);
            GdipCloneStringFormat(shared, &mut f);
        }
        StringFormat(f)
    }
    pub fn set_alignment(&self, a: StringAlignment) -> &StringFormat {
        unsafe { GdipSetStringFormatAlign(self.0, windows::Win32::Graphics::GdiPlus::StringAlignment(a as i32)) };
        self
    }
    pub fn set_line_alignment(&self, a: StringAlignment) -> &StringFormat {
        unsafe { GdipSetStringFormatLineAlign(self.0, windows::Win32::Graphics::GdiPlus::StringAlignment(a as i32)) };
        self
    }
    pub fn set_trimming(&self, t: StringTrimming) -> &StringFormat {
        unsafe { GdipSetStringFormatTrimming(self.0, windows::Win32::Graphics::GdiPlus::StringTrimming(t as i32)) };
        self
    }
    /// C# `FormatFlags = flags` (replaces all flags).
    pub fn set_format_flags(&self, f: StringFormatFlags) -> &StringFormat {
        unsafe { GdipSetStringFormatFlags(self.0, f.0) };
        self
    }
    pub fn format_flags(&self) -> StringFormatFlags {
        let mut f = 0;
        unsafe { GdipGetStringFormatFlags(self.0, &mut f) };
        StringFormatFlags(f)
    }
    pub(crate) fn raw(&self) -> *mut GpStringFormat {
        self.0
    }
}

impl Default for StringFormat {
    fn default() -> StringFormat {
        StringFormat::new()
    }
}

impl Drop for StringFormat {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GdipDeleteStringFormat(self.0) };
        }
    }
}
