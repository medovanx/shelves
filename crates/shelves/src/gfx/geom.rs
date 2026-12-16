//! `System.Drawing` geometry: `Point`, `Size`, `Rectangle` (here `Rect`) and their float forms.
//!
//! Semantics follow .NET exactly: integer arithmetic wraps (C# is unchecked), `Rect::contains` is
//! left/top inclusive and right/bottom exclusive, `Rect::is_empty` means all four fields are zero (as
//! `Rectangle.IsEmpty`), and `intersect`/`union` give `Rect::default()` for no overlap like .NET.

use shelves_core::geometry::Box as CoreBox;
use shelves_core::model::Pt;
use windows::Win32::Foundation::{POINT, RECT, SIZE};

/// C# `System.Drawing.Point`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const EMPTY: Point = Point { x: 0, y: 0 };
    pub const fn new(x: i32, y: i32) -> Point {
        Point { x, y }
    }
    /// C# `Point.Offset(dx, dy)` as a value.
    pub const fn offset(self, dx: i32, dy: i32) -> Point {
        Point { x: self.x.wrapping_add(dx), y: self.y.wrapping_add(dy) }
    }
    pub fn to_pointf(self) -> PointF {
        PointF::new(self.x as f32, self.y as f32)
    }
    pub const fn to_win(self) -> POINT {
        POINT { x: self.x, y: self.y }
    }
    pub const fn from_win(p: POINT) -> Point {
        Point { x: p.x, y: p.y }
    }
    pub const fn to_pt(self) -> Pt {
        Pt { x: self.x, y: self.y }
    }
    pub const fn from_pt(p: Pt) -> Point {
        Point { x: p.x, y: p.y }
    }
    /// Packs into an `LPARAM` the way mouse messages carry points (`MAKELPARAM(x, y)`).
    pub const fn to_lparam(self) -> isize {
        (((self.y as u32 & 0xFFFF) << 16) | (self.x as u32 & 0xFFFF)) as i32 as isize
    }
    /// Unpacks a point from a mouse message's `LPARAM` (`GET_X_LPARAM`, `GET_Y_LPARAM`: signed 16-bit).
    pub const fn from_lparam(lp: isize) -> Point {
        Point { x: (lp & 0xFFFF) as u16 as i16 as i32, y: ((lp >> 16) & 0xFFFF) as u16 as i16 as i32 }
    }
}

impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        Point::new(self.x.wrapping_add(o.x), self.y.wrapping_add(o.y))
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        Point::new(self.x.wrapping_sub(o.x), self.y.wrapping_sub(o.y))
    }
}

impl From<POINT> for Point {
    fn from(p: POINT) -> Point {
        Point::from_win(p)
    }
}

impl From<Point> for POINT {
    fn from(p: Point) -> POINT {
        p.to_win()
    }
}

impl From<Pt> for Point {
    fn from(p: Pt) -> Point {
        Point::from_pt(p)
    }
}

impl From<Point> for Pt {
    fn from(p: Point) -> Pt {
        p.to_pt()
    }
}

/// C# `System.Drawing.Size`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Size {
    pub width: i32,
    pub height: i32,
}

impl Size {
    pub const EMPTY: Size = Size { width: 0, height: 0 };
    pub const fn new(width: i32, height: i32) -> Size {
        Size { width, height }
    }
    pub const fn is_empty(self) -> bool {
        self.width == 0 && self.height == 0
    }
    pub fn to_sizef(self) -> SizeF {
        SizeF::new(self.width as f32, self.height as f32)
    }
    pub const fn to_win(self) -> SIZE {
        SIZE { cx: self.width, cy: self.height }
    }
}

/// C# `System.Drawing.Rectangle`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const EMPTY: Rect = Rect { x: 0, y: 0, width: 0, height: 0 };

    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect { x, y, width, height }
    }
    pub const fn from_loc_size(p: Point, s: Size) -> Rect {
        Rect { x: p.x, y: p.y, width: s.width, height: s.height }
    }
    /// C# `Rectangle.FromLTRB`.
    pub const fn from_ltrb(l: i32, t: i32, r: i32, b: i32) -> Rect {
        Rect { x: l, y: t, width: r.wrapping_sub(l), height: b.wrapping_sub(t) }
    }
    pub const fn left(self) -> i32 {
        self.x
    }
    pub const fn top(self) -> i32 {
        self.y
    }
    pub const fn right(self) -> i32 {
        self.x.wrapping_add(self.width)
    }
    pub const fn bottom(self) -> i32 {
        self.y.wrapping_add(self.height)
    }
    pub const fn location(self) -> Point {
        Point { x: self.x, y: self.y }
    }
    pub const fn size(self) -> Size {
        Size { width: self.width, height: self.height }
    }
    /// C# `Rectangle.IsEmpty`: every field is zero (a zero-width rectangle elsewhere is not "empty").
    pub const fn is_empty(self) -> bool {
        self.x == 0 && self.y == 0 && self.width == 0 && self.height == 0
    }
    /// Width or height not positive (no area); not a .NET member, handy for guards.
    pub const fn has_no_area(self) -> bool {
        self.width <= 0 || self.height <= 0
    }
    /// C# `Rectangle.Contains(Point)`: left/top inclusive, right/bottom exclusive.
    pub const fn contains(self, p: Point) -> bool {
        self.x <= p.x && p.x < self.x.wrapping_add(self.width) && self.y <= p.y && p.y < self.y.wrapping_add(self.height)
    }
    pub const fn contains_xy(self, x: i32, y: i32) -> bool {
        self.contains(Point { x, y })
    }
    /// C# `Rectangle.Contains(Rectangle)`.
    pub const fn contains_rect(self, r: Rect) -> bool {
        self.x <= r.x
            && r.x.wrapping_add(r.width) <= self.x.wrapping_add(self.width)
            && self.y <= r.y
            && r.y.wrapping_add(r.height) <= self.y.wrapping_add(self.height)
    }
    /// C# `Rectangle.IntersectsWith`: strict overlap.
    pub const fn intersects_with(self, r: Rect) -> bool {
        r.x < self.x.wrapping_add(self.width)
            && self.x < r.x.wrapping_add(r.width)
            && r.y < self.y.wrapping_add(self.height)
            && self.y < r.y.wrapping_add(r.height)
    }
    /// C# `Rectangle.Intersect(a, b)`: the overlap, or `Rect::EMPTY` when they do not touch.
    pub fn intersect(a: Rect, b: Rect) -> Rect {
        let x1 = a.x.max(b.x);
        let x2 = a.right().min(b.right());
        let y1 = a.y.max(b.y);
        let y2 = a.bottom().min(b.bottom());
        if x2 >= x1 && y2 >= y1 { Rect::new(x1, y1, x2 - x1, y2 - y1) } else { Rect::EMPTY }
    }
    /// C# `Rectangle.Union(a, b)`: the smallest rectangle holding both.
    pub fn union(a: Rect, b: Rect) -> Rect {
        let x1 = a.x.min(b.x);
        let x2 = a.right().max(b.right());
        let y1 = a.y.min(b.y);
        let y2 = a.bottom().max(b.bottom());
        Rect::new(x1, y1, x2 - x1, y2 - y1)
    }
    /// C# `Rectangle.Inflate(r, x, y)` (static form, returns a copy).
    pub const fn inflate(self, dx: i32, dy: i32) -> Rect {
        Rect {
            x: self.x.wrapping_sub(dx),
            y: self.y.wrapping_sub(dy),
            width: self.width.wrapping_add(dx.wrapping_mul(2)),
            height: self.height.wrapping_add(dy.wrapping_mul(2)),
        }
    }
    /// C# `r.Offset(dx, dy)` as a value.
    pub const fn offset(self, dx: i32, dy: i32) -> Rect {
        Rect { x: self.x.wrapping_add(dx), y: self.y.wrapping_add(dy), width: self.width, height: self.height }
    }
    pub const fn offset_by(self, p: Point) -> Rect {
        self.offset(p.x, p.y)
    }
    /// Centre point (integer division truncates, as C# `X + Width / 2`).
    pub const fn center(self) -> Point {
        Point { x: self.x.wrapping_add(self.width / 2), y: self.y.wrapping_add(self.height / 2) }
    }
    pub fn to_rectf(self) -> RectF {
        RectF::new(self.x as f32, self.y as f32, self.width as f32, self.height as f32)
    }
    pub const fn to_win(self) -> RECT {
        RECT { left: self.x, top: self.y, right: self.x.wrapping_add(self.width), bottom: self.y.wrapping_add(self.height) }
    }
    pub const fn from_win(r: RECT) -> Rect {
        Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
    }
    /// From the core layout box (same fields: X, Y, W, H).
    pub const fn from_box(b: CoreBox) -> Rect {
        Rect { x: b.x, y: b.y, width: b.w, height: b.h }
    }
    /// To the core layout box (C# `ToBox(Rectangle)` in ShelfWindow and FencesReader).
    pub const fn to_box(self) -> CoreBox {
        CoreBox { x: self.x, y: self.y, w: self.width, h: self.height }
    }
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Rect {
        Rect::from_win(r)
    }
}

impl From<Rect> for RECT {
    fn from(r: Rect) -> RECT {
        r.to_win()
    }
}

impl From<CoreBox> for Rect {
    fn from(b: CoreBox) -> Rect {
        Rect::from_box(b)
    }
}

impl From<Rect> for CoreBox {
    fn from(r: Rect) -> CoreBox {
        r.to_box()
    }
}

/// C# `System.Drawing.PointF`.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

impl PointF {
    pub const EMPTY: PointF = PointF { x: 0.0, y: 0.0 };
    pub const fn new(x: f32, y: f32) -> PointF {
        PointF { x, y }
    }
}

/// C# `System.Drawing.SizeF`.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct SizeF {
    pub width: f32,
    pub height: f32,
}

impl SizeF {
    pub const fn new(width: f32, height: f32) -> SizeF {
        SizeF { width, height }
    }
    /// C# `Size.Ceiling(SizeF)`.
    pub fn ceiling(self) -> Size {
        Size::new(self.width.ceil() as i32, self.height.ceil() as i32)
    }
    /// C# `Size.Truncate(SizeF)` (also what an `(int)` cast of each field gives).
    pub fn truncate(self) -> Size {
        Size::new(self.width as i32, self.height as i32)
    }
}

/// C# `System.Drawing.RectangleF`.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> RectF {
        RectF { x, y, width, height }
    }
    pub fn from_ltrb(l: f32, t: f32, r: f32, b: f32) -> RectF {
        RectF::new(l, t, r - l, b - t)
    }
    pub fn left(self) -> f32 {
        self.x
    }
    pub fn top(self) -> f32 {
        self.y
    }
    pub fn right(self) -> f32 {
        self.x + self.width
    }
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }
    pub fn location(self) -> PointF {
        PointF::new(self.x, self.y)
    }
    pub fn size(self) -> SizeF {
        SizeF::new(self.width, self.height)
    }
    /// C# `RectangleF.IsEmpty`: width or height not positive.
    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }
    pub fn contains(self, p: PointF) -> bool {
        self.x <= p.x && p.x < self.x + self.width && self.y <= p.y && p.y < self.y + self.height
    }
    pub fn inflate(self, dx: f32, dy: f32) -> RectF {
        RectF::new(self.x - dx, self.y - dy, self.width + 2.0 * dx, self.height + 2.0 * dy)
    }
    pub fn offset(self, dx: f32, dy: f32) -> RectF {
        RectF::new(self.x + dx, self.y + dy, self.width, self.height)
    }
    pub fn intersect(a: RectF, b: RectF) -> RectF {
        let x1 = a.x.max(b.x);
        let x2 = a.right().min(b.right());
        let y1 = a.y.max(b.y);
        let y2 = a.bottom().min(b.bottom());
        if x2 >= x1 && y2 >= y1 { RectF::new(x1, y1, x2 - x1, y2 - y1) } else { RectF::default() }
    }
    pub fn union(a: RectF, b: RectF) -> RectF {
        RectF::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.right().max(b.right()), a.bottom().max(b.bottom()))
    }
    /// C# `Rectangle.Round(RectangleF)`: each field through `Math.Round`, which rounds halves to even.
    pub fn round(self) -> Rect {
        let r = |v: f32| (v as f64).round_ties_even() as i32;
        Rect::new(r(self.x), r(self.y), r(self.width), r(self.height))
    }
    /// C# `Rectangle.Truncate(RectangleF)`.
    pub fn truncate(self) -> Rect {
        Rect::new(self.x as i32, self.y as i32, self.width as i32, self.height as i32)
    }
    /// C# `Rectangle.Ceiling(RectangleF)`.
    pub fn ceiling(self) -> Rect {
        Rect::new(self.x.ceil() as i32, self.y.ceil() as i32, self.width.ceil() as i32, self.height.ceil() as i32)
    }
}

impl From<Rect> for RectF {
    fn from(r: Rect) -> RectF {
        r.to_rectf()
    }
}

/// C# `Padding` (WinForms): left, top, right, bottom.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Padding {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Padding {
    pub const EMPTY: Padding = Padding { left: 0, top: 0, right: 0, bottom: 0 };
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Padding {
        Padding { left, top, right, bottom }
    }
    pub const fn all(v: i32) -> Padding {
        Padding { left: v, top: v, right: v, bottom: v }
    }
    pub const fn horizontal(self) -> i32 {
        self.left + self.right
    }
    pub const fn vertical(self) -> i32 {
        self.top + self.bottom
    }
    /// Every side multiplied by a DPI scale and truncated, as WinForms' AutoScale does.
    pub fn scale(self, s: f32) -> Padding {
        Padding::new(
            (self.left as f32 * s) as i32,
            (self.top as f32 * s) as i32,
            (self.right as f32 * s) as i32,
            (self.bottom as f32 * s) as i32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_edges_and_contains() {
        let r = Rect::new(10, 20, 30, 40);
        assert_eq!((r.left(), r.top(), r.right(), r.bottom()), (10, 20, 40, 60));
        assert!(r.contains(Point::new(10, 20)));
        assert!(r.contains(Point::new(39, 59)));
        assert!(!r.contains(Point::new(40, 59)));
        assert!(!r.contains(Point::new(39, 60)));
        assert_eq!(Rect::from_ltrb(10, 20, 40, 60), r);
        assert_eq!(r.center(), Point::new(25, 40));
    }

    #[test]
    fn rect_empty_is_all_zero_like_dotnet() {
        assert!(Rect::default().is_empty());
        assert!(!Rect::new(5, 5, 0, 0).is_empty());
        assert!(Rect::new(5, 5, 0, 3).has_no_area());
    }

    #[test]
    fn rect_intersect_union_inflate() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(Rect::intersect(a, b), Rect::new(5, 5, 5, 5));
        assert_eq!(Rect::union(a, b), Rect::new(0, 0, 15, 15));
        assert!(a.intersects_with(b));
        // Touching edges do not intersect (strict), and Intersect gives a zero-size rectangle at the edge.
        let c = Rect::new(10, 0, 5, 5);
        assert!(!a.intersects_with(c));
        assert_eq!(Rect::intersect(a, c), Rect::new(10, 0, 0, 5));
        assert_eq!(Rect::intersect(a, Rect::new(20, 20, 1, 1)), Rect::EMPTY);
        assert_eq!(a.inflate(2, 3), Rect::new(-2, -3, 14, 16));
        assert_eq!(a.inflate(-3, -3), Rect::new(3, 3, 4, 4));
        assert!(a.contains_rect(Rect::new(1, 1, 9, 9)));
        assert!(!a.contains_rect(Rect::new(1, 1, 10, 9)));
    }

    #[test]
    fn win32_and_core_round_trips() {
        let r = Rect::new(-5, 7, 100, 50);
        assert_eq!(Rect::from_win(r.to_win()), r);
        let b = r.to_box();
        assert_eq!((b.x, b.y, b.w, b.h), (-5, 7, 100, 50));
        assert_eq!(Rect::from_box(b), r);
        let p = Point::new(-3, 4);
        assert_eq!(Point::from_win(p.to_win()), p);
        assert_eq!(Point::from(p.to_pt()), p);
    }

    #[test]
    fn lparam_points_are_signed_16_bit() {
        let p = Point::new(-10, 300);
        assert_eq!(Point::from_lparam(p.to_lparam()), p);
        assert_eq!(Point::from_lparam(0xFFFF_FFFF), Point::new(-1, -1));
        assert_eq!(Point::from_lparam(0x0002_0001), Point::new(1, 2));
    }

    #[test]
    fn rectf_rounding_matches_dotnet() {
        let r = RectF::new(1.5, 2.5, 3.49, -0.5);
        // Math.Round in Rectangle.Round rounds halves to even: 1.5 -> 2, 2.5 -> 2, -0.5 -> 0.
        assert_eq!(r.round(), Rect::new(2, 2, 3, 0));
        assert_eq!(r.truncate(), Rect::new(1, 2, 3, 0));
        assert_eq!(RectF::new(0.1, 0.9, 1.1, 1.0).ceiling(), Rect::new(1, 1, 2, 1));
    }

    #[test]
    fn padding_helpers() {
        let p = Padding::new(16, 44, 16, 12);
        assert_eq!(p.horizontal(), 32);
        assert_eq!(p.vertical(), 56);
        assert_eq!(p.scale(1.5), Padding::new(24, 66, 24, 18));
    }
}
