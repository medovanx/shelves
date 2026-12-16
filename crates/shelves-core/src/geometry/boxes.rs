use std::fmt;

use serde::de::{self, MapAccess, Visitor};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::compat::eq_ignore_case;

/// A rectangle in physical screen pixels (or any integer space), free of any UI library.
///
/// The name mirrors the C# type; it shadows `std::boxed::Box` where imported, so a caller that needs both
/// can write `use shelves_core::geometry::Box as Rect;`.
/// Arithmetic wraps on overflow, like C#'s default unchecked `int` maths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Box {
    /// Left.
    pub x: i32,
    /// Top.
    pub y: i32,
    /// Width.
    pub w: i32,
    /// Height.
    pub h: i32,
}

impl Box {
    /// `new Box(x, y, w, h)`.
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// `X + W`.
    pub const fn right(self) -> i32 {
        self.x.wrapping_add(self.w)
    }

    /// `Y + H`.
    pub const fn bottom(self) -> i32 {
        self.y.wrapping_add(self.h)
    }

    /// `X + W / 2` (integer division, toward zero).
    pub const fn center_x(self) -> i32 {
        self.x.wrapping_add(self.w / 2)
    }

    /// `Y + H / 2`.
    pub const fn center_y(self) -> i32 {
        self.y.wrapping_add(self.h / 2)
    }

    /// True when it has no area (`W <= 0 || H <= 0`).
    pub const fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// The box from its left, top, right and bottom edges.
    pub const fn from_ltrb(l: i32, t: i32, r: i32, b: i32) -> Self {
        Self::new(l, t, r.wrapping_sub(l), b.wrapping_sub(t))
    }

    /// True when the point is inside (left and top edges inclusive, right and bottom exclusive).
    pub const fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// True when the two boxes share some area.
    pub const fn intersects(self, o: Box) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    /// The same box moved by `(dx, dy)`.
    pub const fn offset(self, dx: i32, dy: i32) -> Self {
        Self::new(self.x.wrapping_add(dx), self.y.wrapping_add(dy), self.w, self.h)
    }

    /// Moves (never resizes, unless it is larger) the box so it lies inside `area`.
    ///
    /// Panics only where C#'s `Math.Clamp` threw (never for real screen sizes).
    pub fn clamp_into(self, area: Box) -> Self {
        let w = self.w.min(area.w);
        let h = self.h.min(area.h);
        let x = self.x.clamp(area.x, area.right().wrapping_sub(w));
        let y = self.y.clamp(area.y, area.bottom().wrapping_sub(h));
        Self::new(x, y, w, h)
    }

    /// The area the two boxes share, in square pixels (0 when they do not overlap).
    pub fn overlap(self, o: Box) -> i64 {
        let w = self.right().min(o.right()).wrapping_sub(self.x.max(o.x));
        let h = self.bottom().min(o.bottom()).wrapping_sub(self.y.max(o.y));
        if w > 0 && h > 0 { i64::from(w) * i64::from(h) } else { 0 }
    }
}

/// A rectangle as fractions (0..1) of a monitor's work area, so it survives resolution and DPI changes.
///
/// In JSON it is `{"X": .., "Y": .., "W": .., "H": ..}`. Equality is .NET's `double.Equals`
/// (NaN equals NaN).
#[derive(Clone, Copy, Debug, Default)]
pub struct RelBox {
    /// Left, as a fraction of the work area's width from its left edge.
    pub x: f64,
    /// Top, as a fraction of the work area's height from its top edge.
    pub y: f64,
    /// Width, as a fraction of the work area's width.
    pub w: f64,
    /// Height, as a fraction of the work area's height.
    pub h: f64,
}

impl RelBox {
    /// `new RelBox(x, y, w, h)`.
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
}

fn double_equals(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

impl PartialEq for RelBox {
    fn eq(&self, o: &Self) -> bool {
        double_equals(self.x, o.x) && double_equals(self.y, o.y) && double_equals(self.w, o.w) && double_equals(self.h, o.h)
    }
}

impl Serialize for RelBox {
    /// Fails for NaN or infinity, which System.Text.Json refused to write too (the file is left as it was).
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if ![self.x, self.y, self.w, self.h].iter().all(|v| v.is_finite()) {
            return Err(serde::ser::Error::custom(
                ".NET number values such as positive and negative infinity cannot be written as valid JSON.",
            ));
        }
        let mut s = serializer.serialize_struct("RelBox", 4)?;
        s.serialize_field("X", &self.x)?;
        s.serialize_field("Y", &self.y)?;
        s.serialize_field("W", &self.w)?;
        s.serialize_field("H", &self.h)?;
        s.end()
    }
}

impl<'de> Deserialize<'de> for RelBox {
    /// Property names in any case; missing ones are 0; unknown ones are skipped; `null` fails.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = RelBox;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a RelBox object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<RelBox, A::Error> {
                let mut r = RelBox::default();
                while let Some(key) = map.next_key::<String>()? {
                    let slot = match ["X", "Y", "W", "H"].iter().position(|n| eq_ignore_case(&key, n)) {
                        Some(0) => &mut r.x,
                        Some(1) => &mut r.y,
                        Some(2) => &mut r.w,
                        Some(3) => &mut r.h,
                        _ => {
                            map.next_value::<de::IgnoredAny>()?;
                            continue;
                        }
                    };
                    *slot = map.next_value()?;
                }
                Ok(r)
            }
        }
        deserializer.deserialize_map(V)
    }
}
