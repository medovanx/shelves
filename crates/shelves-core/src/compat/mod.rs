//! Pieces of .NET behaviour the C# version relied on, so this crate reads, compares and writes exactly as it did.

pub mod ci_map;
pub mod datetime;
pub mod text;

pub use ci_map::CiMap;
pub use datetime::{DateTime, DateTimeKind, TimeSpan};
pub use text::{eq_ignore_case, read_all_text};
