use crate::compat::text::try_parse_hex_int;

/// One of the colours offered in menus and settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Preset {
    /// Its name (a localisation key such as `"Slate"`).
    pub key: &'static str,
    /// `"#RRGGBB"`, upper case.
    pub hex: &'static str,
}

/// Shelf colours as `"#RRGGBB"` strings (a C# static class).
pub struct Colors;

impl Colors {
    /// The colours offered in menus and settings, by name (empty is the theme's own).
    pub const PRESETS: [Preset; 9] = [
        Preset { key: "Slate", hex: "#2E3648" },
        Preset { key: "Indigo", hex: "#3A3F8C" },
        Preset { key: "Teal", hex: "#145A5A" },
        Preset { key: "Forest", hex: "#22502F" },
        Preset { key: "Wine", hex: "#5E1F32" },
        Preset { key: "Amber", hex: "#7A5214" },
        Preset { key: "Rose", hex: "#8E4466" },
        Preset { key: "Snow", hex: "#ECEEF2" },
        Preset { key: "Black", hex: "#0B0B0D" },
    ];

    /// `"#RRGGBB"` in upper case, or `""` when it is not a colour.
    ///
    /// Exactly the C# rule: trim, drop leading `#`s, then 6 chars that `int.TryParse(.., HexNumber)` accepts
    /// (so white space or trailing NULs inside those 6 chars pass and are kept, as in C#).
    pub fn normalize(hex: Option<&str>) -> String {
        let Some(hex) = hex else { return String::new() };
        if hex.chars().all(char::is_whitespace) {
            return String::new();
        }
        let h = hex.trim().trim_start_matches('#');
        if h.chars().count() == 6 && try_parse_hex_int(h).is_some() { format!("#{}", h.to_ascii_uppercase()) } else { String::new() }
    }

    /// The red, green and blue of a colour [`Colors::normalize`] accepts, or `None`.
    pub fn parse(hex: Option<&str>) -> Option<(i32, i32, i32)> {
        let n = Self::normalize(hex);
        if n.is_empty() {
            return None;
        }
        let v = try_parse_hex_int(&n[1..])?;
        Some(((v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF))
    }

    /// `"#RRGGBB"` (each part as at least two upper-case hex digits, like C#'s `X2`).
    pub fn to_hex(r: i32, g: i32, b: i32) -> String {
        format!("#{:02X}{:02X}{:02X}", r as u32, g as u32, b as u32)
    }

    /// True when dark text reads better than light text on this colour.
    pub fn is_light(r: i32, g: i32, b: i32) -> bool {
        0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b) > 150.0
    }
}
