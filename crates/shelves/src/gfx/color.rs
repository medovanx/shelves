//! `System.Drawing.Color` as a plain ARGB value.
//!
//! C# `Color.Empty` (no colour) has no equivalent here: use `Option<Color>` where C# tested `IsEmpty`.
//! C# `Color.FromArgb` throws for components outside 0..255; these constructors clamp instead, so a bad
//! computation shows a wrong colour rather than ending the current message.

/// An ARGB colour (straight, not premultiplied, alpha), as `System.Drawing.Color`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Color {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

const fn clamp8(v: i32) -> u8 {
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

impl Color {
    pub const TRANSPARENT: Color = Color { a: 0, r: 255, g: 255, b: 255 };
    pub const BLACK: Color = Color { a: 255, r: 0, g: 0, b: 0 };
    pub const WHITE: Color = Color { a: 255, r: 255, g: 255, b: 255 };

    /// C# `Color.FromArgb(r, g, b)` (opaque).
    pub const fn from_rgb(r: i32, g: i32, b: i32) -> Color {
        Color { a: 255, r: clamp8(r), g: clamp8(g), b: clamp8(b) }
    }
    /// C# `Color.FromArgb(a, r, g, b)`.
    pub const fn from_argb(a: i32, r: i32, g: i32, b: i32) -> Color {
        Color { a: clamp8(a), r: clamp8(r), g: clamp8(g), b: clamp8(b) }
    }
    /// C# `Color.FromArgb(alpha, baseColor)`: the base colour's RGB with a new alpha.
    pub const fn with_alpha(alpha: i32, base: Color) -> Color {
        Color { a: clamp8(alpha), r: base.r, g: base.g, b: base.b }
    }
    /// C# `Color.FromArgb(int argb)`: 0xAARRGGBB.
    #[cfg(test)]
    pub const fn from_u32(argb: u32) -> Color {
        Color { a: (argb >> 24) as u8, r: (argb >> 16) as u8, g: (argb >> 8) as u8, b: argb as u8 }
    }
    /// C# `Color.ToArgb()` as unsigned 0xAARRGGBB (the form GDI+ takes).
    pub const fn to_argb(self) -> u32 {
        ((self.a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }
    /// A GDI `COLORREF` (0x00BBGGRR), alpha dropped.
    pub const fn to_colorref(self) -> u32 {
        ((self.b as u32) << 16) | ((self.g as u32) << 8) | self.r as u32
    }
    /// From a GDI `COLORREF` (opaque).
    pub const fn from_colorref(c: u32) -> Color {
        Color { a: 255, r: c as u8, g: (c >> 8) as u8, b: (c >> 16) as u8 }
    }
    pub const fn is_opaque(self) -> bool {
        self.a == 255
    }
    /// The pixel GDI+ stores for this colour in a 32bpp premultiplied bitmap (0xAARRGGBB, colour scaled by alpha).
    #[cfg(test)]
    pub const fn to_premultiplied(self) -> u32 {
        const fn pm(c: u8, a: u32) -> u32 {
            (c as u32 * a + 127) / 255
        }
        let a = self.a as u32;
        (a << 24) | (pm(self.r, a) << 16) | (pm(self.g, a) << 8) | pm(self.b, a)
    }
    /// C# `Color.GetBrightness()` (HSL lightness, 0..1).
    pub fn brightness(self) -> f32 {
        let r = self.r as f32 / 255.0;
        let g = self.g as f32 / 255.0;
        let b = self.b as f32 / 255.0;
        (r.max(g).max(b) + r.min(g).min(b)) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_round_trip_and_parts() {
        let c = Color::from_argb(40, 140, 160, 255);
        assert_eq!(c.to_argb(), 0x288CA0FF);
        assert_eq!(Color::from_u32(0x288CA0FF), c);
        assert_eq!(Color::with_alpha(120, Color::from_rgb(1, 2, 3)), Color { a: 120, r: 1, g: 2, b: 3 });
    }

    #[test]
    fn constructors_clamp_instead_of_throwing() {
        assert_eq!(Color::from_argb(300, -5, 128, 256), Color { a: 255, r: 0, g: 128, b: 255 });
    }

    #[test]
    fn colorref_is_bgr() {
        let c = Color::from_rgb(0x11, 0x22, 0x33);
        assert_eq!(c.to_colorref(), 0x00332211);
        assert_eq!(Color::from_colorref(0x00332211), c);
    }

    #[test]
    fn premultiplied_pixels() {
        assert_eq!(Color::from_argb(255, 10, 20, 30).to_premultiplied(), 0xFF0A141E);
        assert_eq!(Color::from_argb(0, 255, 255, 255).to_premultiplied(), 0);
        assert_eq!(Color::from_argb(128, 255, 0, 0).to_premultiplied() >> 16 & 0xFF, 128);
    }

    #[test]
    fn brightness_is_hsl_lightness() {
        assert_eq!(Color::WHITE.brightness(), 1.0);
        assert_eq!(Color::BLACK.brightness(), 0.0);
        assert!((Color::from_rgb(255, 0, 0).brightness() - 0.5).abs() < 1e-6);
    }
}
