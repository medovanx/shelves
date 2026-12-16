//! The JSON files, byte for byte as the C# version's System.Text.Json wrote and read them.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use serde::de::{DeserializeOwned, Visitor};
use serde::{Deserializer, Serialize};
use serde_json::ser::{CharEscape, Formatter};

use crate::compat::text::{eq_ignore_case, read_all_text, try_parse_int};

/// The line break System.Text.Json writes (`Environment.NewLine`): CRLF on Windows.
pub const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// Reads and writes the saved files with the C# version's `System.Text.Json` options
/// (`WriteIndented`, `JsonStringEnumConverter`, `PropertyNameCaseInsensitive`).
///
/// Writing matches the C# output byte for byte:
/// - two-space indentation, `"Name": value`, line breaks from [`NEW_LINE`], `[]` and `{}` when empty,
///   no line break at the end of the file, UTF-8 without a byte order mark;
/// - properties in the C# declaration order, PascalCase names; `null` for absent optional values;
/// - enums as their names (`"Right"`);
/// - numbers in .NET's shortest round-trip form (`1`, `0.1`, `1E-05`, `1.2345678901234568E+17`);
/// - strings escaped like the default `JavaScriptEncoder`: backslash as `\\`; `\n`, `\r`, `\t`, `\b`, `\f`;
///   and `\uXXXX` (upper-case hex) for the double quote (`"`), other control chars, DEL, the chars
///   `&`, `'`, `+`, `<`, `>` and the backquote, and everything outside ASCII (in UTF-16 units, so an emoji
///   becomes a surrogate pair);
/// - dates as in [`crate::compat::DateTime`].
///
/// Reading accepts everything the C# version accepted:
/// - property names in any case (`.NET OrdinalIgnoreCase`); unknown properties are skipped; for a repeated
///   property the last one wins, applied in file order;
/// - missing properties keep their defaults (a new shelf id, `Medium` icons, and so on);
/// - `null` for a string or list gives its default (`""` or empty), as the C# migration did;
///   `null` for a number, bool, enum, point, box or date fails the whole file, as in C#;
/// - enums as a name in any case with surrounding white space, a comma-separated list of names (their
///   values or'ed, as .NET does), a number, or a numeric string. A number that is no variant (only a
///   hand-edited file could have one) reads as the enum's first variant, where C# kept the raw number;
/// - no comments, no trailing commas, no numbers in strings, no fractions for integers: such files fail.
///
/// A file that fails to read gives `None` (the C# `Json.Read` returned null), and the callers fall back to
/// defaults. (C# let a few rare errors through as crashes, such as a number too large for a `double`;
/// here they read as broken files too.)
pub struct Json;

impl Json {
    /// The JSON text for a value, exactly as `JsonSerializer.Serialize(value, Json.Options)` wrote it.
    /// Fails for a non-finite number, as System.Text.Json did.
    pub fn serialize<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
        let mut out = Vec::with_capacity(1024);
        let mut ser = serde_json::Serializer::with_formatter(&mut out, StjFormatter::default());
        value.serialize(&mut ser)?;
        Ok(String::from_utf8(out).expect("the formatter writes ASCII only"))
    }

    /// Reads JSON text; `Ok(None)` for the literal `null`, as System.Text.Json returned null.
    pub fn deserialize<T: DeserializeOwned>(text: &str) -> serde_json::Result<Option<T>> {
        serde_json::from_str::<Option<T>>(text)
    }

    /// `Json.Read<T>`: the value in the file, or `None` when the file is missing, unreadable, not JSON of
    /// the right shape, or `null`. The text is decoded like `File.ReadAllText` (byte order marks honoured).
    pub fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
        if !path.is_file() {
            return None;
        }
        let text = read_all_text(path).ok()?;
        Self::deserialize(&text).ok().flatten()
    }

    /// `Json.Write`: writes to `path` + `.tmp` and swaps it in, so a crash mid-write never leaves half a
    /// file. Creates the folder first.
    pub fn write<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
        let text = Self::serialize(value).map_err(io::Error::other)?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }
}

/// .NET's shortest round-trip text for a double (`double.ToString()` and System.Text.Json):
/// the shortest digits that read back the same, in fixed notation unless the decimal exponent is below
/// -5 or the number has more than 17 integer digits, then `d.dddE+XX`.
pub fn format_double(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-Infinity".into() } else { "Infinity".into() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let sci = format!("{v:e}");
    let (mantissa, exp) = sci.split_once('e').expect("LowerExp always has an exponent");
    let exp: i32 = exp.parse().expect("LowerExp exponent is an integer");
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let mut out = String::new();
    if v < 0.0 {
        out.push('-');
    }
    let scale = exp + 1;
    let n = digits.len() as i32;
    if scale > n.max(17) || scale < -3 {
        out.push_str(&digits[..1]);
        if n > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('E');
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.abs()));
    } else if scale <= 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-scale) as usize));
        out.push_str(&digits);
    } else if n <= scale {
        out.push_str(&digits);
        out.push_str(&"0".repeat((scale - n) as usize));
    } else {
        out.push_str(&digits[..scale as usize]);
        out.push('.');
        out.push_str(&digits[scale as usize..]);
    }
    out
}

/// serde_json formatting with System.Text.Json's indentation, line breaks, number and string forms.
#[derive(Default)]
struct StjFormatter {
    indent: usize,
    has_value: bool,
}

impl StjFormatter {
    fn new_line<W: ?Sized + io::Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(NEW_LINE.as_bytes())?;
        for _ in 0..self.indent {
            w.write_all(b"  ")?;
        }
        Ok(())
    }
}

/// True for the ASCII chars System.Text.Json writes as they are.
fn stj_plain(c: char) -> bool {
    matches!(c, ' '..='~') && !matches!(c, '"' | '\\' | '&' | '\'' | '+' | '<' | '>' | '`')
}

impl Formatter for StjFormatter {
    fn write_f64<W: ?Sized + io::Write>(&mut self, w: &mut W, value: f64) -> io::Result<()> {
        w.write_all(format_double(value).as_bytes())
    }

    fn write_f32<W: ?Sized + io::Write>(&mut self, w: &mut W, value: f32) -> io::Result<()> {
        w.write_all(format_double(f64::from(value)).as_bytes())
    }

    fn write_string_fragment<W: ?Sized + io::Write>(&mut self, w: &mut W, fragment: &str) -> io::Result<()> {
        let mut buf = [0u16; 2];
        for c in fragment.chars() {
            if stj_plain(c) {
                w.write_all(&[c as u8])?;
            } else {
                for unit in c.encode_utf16(&mut buf) {
                    write!(w, "\\u{unit:04X}")?;
                }
            }
        }
        Ok(())
    }

    fn write_char_escape<W: ?Sized + io::Write>(&mut self, w: &mut W, escape: CharEscape) -> io::Result<()> {
        let s: &[u8] = match escape {
            CharEscape::Quote => b"\\u0022",
            CharEscape::ReverseSolidus => b"\\\\",
            CharEscape::Solidus => b"/",
            CharEscape::Backspace => b"\\b",
            CharEscape::FormFeed => b"\\f",
            CharEscape::LineFeed => b"\\n",
            CharEscape::CarriageReturn => b"\\r",
            CharEscape::Tab => b"\\t",
            CharEscape::AsciiControl(b) => return write!(w, "\\u{b:04X}"),
        };
        w.write_all(s)
    }

    fn begin_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent += 1;
        self.has_value = false;
        w.write_all(b"[")
    }

    fn end_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent -= 1;
        if self.has_value {
            self.new_line(w)?;
        }
        w.write_all(b"]")
    }

    fn begin_array_value<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if !first {
            w.write_all(b",")?;
        }
        self.new_line(w)
    }

    fn end_array_value<W: ?Sized + io::Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent += 1;
        self.has_value = false;
        w.write_all(b"{")
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent -= 1;
        if self.has_value {
            self.new_line(w)?;
        }
        w.write_all(b"}")
    }

    fn begin_object_key<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if !first {
            w.write_all(b",")?;
        }
        self.new_line(w)
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

/// Reads an enum the way `JsonStringEnumConverter` does and returns its number (see [`Json`]).
pub(crate) fn deserialize_enum_value<'de, D: Deserializer<'de>>(d: D, names: &'static [&'static str]) -> Result<i32, D::Error> {
    struct V(&'static [&'static str]);
    impl Visitor<'_> for V {
        type Value = i32;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "one of {:?} or a number", self.0)
        }
        fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<i32, E> {
            parse_enum_str(s, self.0).ok_or_else(|| E::custom(format!("the JSON value {s:?} could not be converted to an enum")))
        }
        fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<i32, E> {
            i32::try_from(v).map_err(|_| E::custom("enum number out of range"))
        }
        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<i32, E> {
            i32::try_from(v).map_err(|_| E::custom("enum number out of range"))
        }
    }
    d.deserialize_any(V(names))
}

/// .NET's `Enum.TryParse(s, ignoreCase: true)`: trimmed; a number when it starts with a digit or sign;
/// otherwise comma-separated names, or'ed.
pub(crate) fn parse_enum_str(s: &str, names: &[&str]) -> Option<i32> {
    let t = s.trim();
    let first = t.chars().next()?;
    if first.is_ascii_digit() || first == '-' || first == '+' {
        return try_parse_int(t);
    }
    let mut v = 0;
    for part in t.split(',') {
        let part = part.trim();
        v |= names.iter().position(|n| eq_ignore_case(part, n))? as i32;
    }
    Some(v)
}

/// Writes an enum (with `ALL` and `NAMES` constants, numbered 0..n) as its name.
macro_rules! enum_to_json {
    ($t:ty) => {
        impl serde::Serialize for $t {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(<$t>::NAMES[*self as usize])
            }
        }
    };
}

/// Reads an enum (with `ALL` and `NAMES` constants, numbered 0..n) as [`Json`] describes.
macro_rules! enum_from_json {
    ($t:ty) => {
        impl<'de> serde::Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = $crate::model::json::deserialize_enum_value(d, &<$t>::NAMES)?;
                Ok(usize::try_from(v).ok().and_then(|i| <$t>::ALL.get(i).copied()).unwrap_or(<$t>::ALL[0]))
            }
        }
    };
}

pub(crate) use {enum_from_json, enum_to_json};

/// Matches a JSON property name to one of `names` the way `PropertyNameCaseInsensitive` does.
pub(crate) fn field(key: &str, names: &[&str]) -> Option<usize> {
    names.iter().position(|n| *n == key).or_else(|| names.iter().position(|n| eq_ignore_case(key, n)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_format_like_dotnet() {
        // Checked against JsonSerializer.Serialize on .NET 10.
        let cases: [(f64, &str); 33] = [
            (0.0, "0"),
            (-0.0, "-0"),
            (1.0, "1"),
            (-1.0, "-1"),
            (0.1, "0.1"),
            (0.5, "0.5"),
            (1.0 / 3.0, "0.3333333333333333"),
            (2.0 / 3.0, "0.6666666666666666"),
            (1e-4, "0.0001"),
            (1e-5, "1E-05"),
            (1.5e-5, "1.5E-05"),
            (123.456, "123.456"),
            (1e14, "100000000000000"),
            (1e15, "1000000000000000"),
            (1.5e15, "1500000000000000"),
            (123456789012345678.0, "1.2345678901234568E+17"),
            (1e100, "1E+100"),
            (5e-324, "5E-324"),
            (f64::MAX, "1.7976931348623157E+308"),
            (0.052083333333333336, "0.052083333333333336"),
            (0.30000000000000004, "0.30000000000000004"),
            (1e21, "1E+21"),
            (12345678901234.5, "12345678901234.5"),
            (0.00012345, "0.00012345"),
            (1e16, "10000000000000000"),
            (1e17, "1E+17"),
            (12345678901234567.0, "12345678901234568"),
            (1e-3, "0.001"),
            (-1e-5, "-1E-05"),
            (4.35, "4.35"),
            (9007199254740993.0, "9007199254740992"),
            (1e301, "1E+301"),
            (1e-7, "1E-07"),
        ];
        for (v, s) in cases {
            assert_eq!(s, format_double(v), "{v:e}");
        }
    }

    #[test]
    fn enum_text_parses_like_dotnet() {
        let names = ["None", "Left", "Top", "Right", "Bottom"];
        assert_eq!(Some(4), parse_enum_str(" Bottom ", &names));
        assert_eq!(Some(1), parse_enum_str("left", &names));
        assert_eq!(Some(3), parse_enum_str("left,top", &names));
        assert_eq!(Some(-1), parse_enum_str("-1", &names));
        assert_eq!(Some(3), parse_enum_str("3", &names));
        assert_eq!(None, parse_enum_str("Nope", &names));
        assert_eq!(None, parse_enum_str("Left,", &names));
        assert_eq!(None, parse_enum_str("", &names));
    }
}
