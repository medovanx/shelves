//! .NET string rules the C# version relied on: `StringComparison.OrdinalIgnoreCase`, `int.TryParse`
//! (`NumberStyles.Integer` and `NumberStyles.HexNumber`, invariant culture) and `File.ReadAllText`.

use std::io;
use std::path::Path;

/// The key one char is compared by under .NET's `StringComparison.OrdinalIgnoreCase`.
///
/// .NET compares the simple upper-case mapping, so `K` (Kelvin sign) equals `k` and `ς` equals `Σ`,
/// but the dotless `ı` and the long `ſ` match nothing else, and `ß` stays `ß`.
/// (Rust has only the full case mappings; a char whose mapping is several chars keeps itself, which
/// differs from .NET only for a few Greek letters with iota subscripts.)
pub fn ignore_case_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_uppercase();
    }
    if c == '\u{0131}' || c == '\u{017F}' {
        return c;
    }
    let lower = single(c.to_lowercase()).unwrap_or(c);
    single(lower.to_uppercase()).unwrap_or(c)
}

fn single(mut it: impl Iterator<Item = char>) -> Option<char> {
    let a = it.next()?;
    if it.next().is_some() { None } else { Some(a) }
}

/// `string.Equals(a, b, StringComparison.OrdinalIgnoreCase)`.
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().map(ignore_case_char).eq(b.chars().map(ignore_case_char))
}

/// A string that is equal for every spelling `OrdinalIgnoreCase` treats as equal (a hash key).
pub fn ignore_case_key(s: &str) -> String {
    s.chars().map(ignore_case_char).collect()
}

/// `s.EndsWith(suffix, StringComparison.OrdinalIgnoreCase)`.
pub fn ends_with_ignore_case(s: &str, suffix: &str) -> bool {
    let n = suffix.chars().count();
    let len = s.chars().count();
    len >= n && s.chars().skip(len - n).map(ignore_case_char).eq(suffix.chars().map(ignore_case_char))
}

/// The white space .NET's number parsing skips (U+0009..U+000D and U+0020).
fn is_number_white(c: char) -> bool {
    c == ' ' || ('\u{9}'..='\u{D}').contains(&c)
}

/// `int.TryParse(s, out v)`: `NumberStyles.Integer` (surrounding white space, a leading `+` or `-`,
/// ASCII digits) in the invariant culture. Like .NET, trailing `'\0'` chars are allowed.
pub fn try_parse_int(s: &str) -> Option<i32> {
    parse_number(s, false)
}

/// `int.TryParse(s, NumberStyles.HexNumber, null, out v)`: surrounding white space and hex digits, no sign
/// or prefix; up to 8 significant digits, read as the bits of an `int`.
pub fn try_parse_hex_int(s: &str) -> Option<i32> {
    parse_number(s, true)
}

fn parse_number(s: &str, hex: bool) -> Option<i32> {
    let s = s.trim_start_matches(is_number_white);
    let mut chars = s.chars().peekable();
    let mut negative = false;
    if !hex {
        match chars.peek() {
            Some('-') => {
                negative = true;
                chars.next();
            }
            Some('+') => {
                chars.next();
            }
            _ => {}
        }
    }
    let radix = if hex { 16 } else { 10 };
    let mut value: u64 = 0;
    let mut any = false;
    while let Some(d) = chars.peek().and_then(|c| c.to_digit(radix)) {
        chars.next();
        any = true;
        value = value * radix as u64 + d as u64;
        if value > u32::MAX as u64 + 1 {
            return None;
        }
    }
    if !any {
        return None;
    }
    // Trailing white space, then nothing but NULs.
    let rest: String = chars.collect();
    let rest = rest.trim_start_matches(is_number_white);
    if !rest.chars().all(|c| c == '\0') {
        return None;
    }
    if hex {
        u32::try_from(value).ok().map(|v| v as i32)
    } else if negative {
        i32::try_from(-(value as i64)).ok()
    } else {
        i32::try_from(value).ok()
    }
}

/// `File.ReadAllText(path)`: detects a UTF-8, UTF-16 (LE or BE) or UTF-32 (LE or BE) byte order mark and
/// strips it; without one the text is read as UTF-8. Invalid sequences become U+FFFD.
pub fn read_all_text(path: &Path) -> io::Result<String> {
    Ok(decode_text(&std::fs::read(path)?))
}

/// The decoding half of [`read_all_text`].
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE, 0, 0]) {
        return decode_utf32(rest, u32::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0, 0, 0xFE, 0xFF]) {
        return decode_utf32(rest, u32::from_be_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, u16::from_be_bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|c| unit(*c));
    let mut s: String = char::decode_utf16(units).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    if !bytes.len().is_multiple_of(2) {
        s.push(char::REPLACEMENT_CHARACTER);
    }
    s
}

fn decode_utf32(bytes: &[u8], unit: fn([u8; 4]) -> u32) -> String {
    let mut s: String = bytes.as_chunks::<4>().0.iter().map(|c| char::from_u32(unit(*c)).unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    if !bytes.len().is_multiple_of(4) {
        s.push(char::REPLACEMENT_CHARACTER);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinal_ignore_case_matches_dotnet() {
        // Pairs checked against .NET 10's string.Equals(a, b, StringComparison.OrdinalIgnoreCase).
        let cases = [
            ("ı", "I", false),
            ("ı", "i", false),
            ("ſ", "S", false),
            ("ς", "Σ", true),
            ("σ", "Σ", true),
            ("é", "É", true),
            ("ǅ", "Ǆ", true),
            ("ǆ", "ǅ", true),
            ("\u{212A}", "k", true),
            ("ß", "ẞ", false),
            ("ж", "Ж", true),
            ("ﬁ", "FI", false),
            ("µ", "Μ", true),
            ("ÿ", "Ÿ", true),
            ("İ", "i", false),
            ("𐐨", "𐐀", true),
            ("ⓐ", "Ⓐ", true),
            ("ϐ", "Β", true),
            ("ẛ", "Ṡ", true),
        ];
        for (a, b, eq) in cases {
            assert_eq!(eq, eq_ignore_case(a, b), "{a} {b}");
        }
    }

    #[test]
    fn numbers_parse_like_dotnet() {
        assert_eq!(Some(3), try_parse_int(" 3 "));
        assert_eq!(Some(3), try_parse_int("+3"));
        assert_eq!(Some(0), try_parse_int("-0"));
        assert_eq!(Some(1), try_parse_int("1\0"));
        assert_eq!(Some(1), try_parse_int("1 \0\0"));
        assert_eq!(None, try_parse_int("1\0 "));
        assert_eq!(None, try_parse_int("\x001"));
        assert_eq!(None, try_parse_int("9999999999"));
        assert_eq!(Some(i32::MIN), try_parse_int("-2147483648"));
        assert_eq!(None, try_parse_int("2147483648"));
        assert_eq!(None, try_parse_int("- 1"));
        assert_eq!(None, try_parse_int(""));
        assert_eq!(None, try_parse_int("1.0"));
        assert_eq!(Some(0x12345), try_parse_hex_int(" 12345"));
        assert_eq!(Some(-1), try_parse_hex_int("FFFFFFFF"));
        assert_eq!(Some(-1), try_parse_hex_int("00FFFFFFFF"));
        assert_eq!(None, try_parse_hex_int("1FFFFFFFF"));
        assert_eq!(None, try_parse_hex_int("-1"));
        assert_eq!(None, try_parse_hex_int("0x1"));
    }

    #[test]
    fn text_decodes_by_byte_order_mark() {
        assert_eq!("hé", decode_text("hé".as_bytes()));
        assert_eq!("hé", decode_text(&[0xEF, 0xBB, 0xBF, b'h', 0xC3, 0xA9]));
        assert_eq!("hé", decode_text(&[0xFF, 0xFE, b'h', 0, 0xE9, 0]));
        assert_eq!("hé", decode_text(&[0xFE, 0xFF, 0, b'h', 0, 0xE9]));
        assert_eq!("h", decode_text(&[0xFF, 0xFE, 0, 0, b'h', 0, 0, 0]));
        assert_eq!("h\u{FFFD}", decode_text(&[b'h', 0xFF]));
    }
}
