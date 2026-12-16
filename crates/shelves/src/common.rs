//! Names shared across the app.

use shelves_core::compat::CiMap;

pub use shelves_core::compat::{DateTime, eq_ignore_case};
/// C# `Shelves.Core.Geometry.Box` (named so it does not shadow `std::boxed::Box`).
pub use shelves_core::geometry::Box as CoreBox;
pub use shelves_core::model::Pt;

/// C# `HashSet<string>(StringComparer.OrdinalIgnoreCase)`: use `insert(name, ())`, `contains_key`, `remove`, `keys`.
pub type CiSet = CiMap<()>;

/// A case-insensitive set from names (C# `new HashSet<string>(names, StringComparer.OrdinalIgnoreCase)`).
pub fn ci_set<I, S>(names: I) -> CiSet
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    names.into_iter().map(|n| (n, ())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ci_set_ignores_case() {
        let s = ci_set(["C:\\Users\\A\\Desktop\\x.txt", "::{645FF040-5081-101B-9F08-00AA002F954E}"]);
        assert!(s.contains_key("c:\\users\\a\\desktop\\X.TXT"));
        assert!(s.contains_key("::{645ff040-5081-101b-9f08-00aa002f954e}"));
        assert_eq!(s.len(), 2);
    }
}
