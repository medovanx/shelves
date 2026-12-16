//! Layout maths and the saved model of Shelves, with no Windows or UI dependencies, so it can be unit
//! tested anywhere. It reads and writes the same files as the C# `Shelves.Core` of version 1.2.3 and earlier.
//!
//! - [`geometry`]: [`Box`](geometry::Box), [`RelBox`](geometry::RelBox), [`Edge`](geometry::Edge) and the docking,
//!   rolling, snapping and remapping maths in [`ShelfGeometry`](geometry::ShelfGeometry).
//! - [`model`]: the saved data ([`Layout`](model::Layout), [`ShelfModel`](model::ShelfModel),
//!   [`Settings`](model::Settings), [`Snapshot`](model::Snapshot)), its JSON files, colours and the Fences import.
//! - [`compat`]: the .NET behaviour the C# version had (case-insensitive keys, `DateTime`, number parsing).
//!
//! The JSON files are the ones the C# version read and wrote (`layout.json`, `settings.json`, snapshots):
//! see [`model::Json`] for the exact format.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod compat;
pub mod geometry;
pub mod model;
