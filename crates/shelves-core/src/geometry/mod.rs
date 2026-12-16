//! Rectangles and the shelf layout maths (the C# `Shelves.Core.Geometry` namespace).

mod boxes;
mod shelf_geometry;

pub use boxes::{Box, RelBox};
pub use shelf_geometry::{Edge, ShelfGeometry};
