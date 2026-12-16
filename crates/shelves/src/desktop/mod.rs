//! C# `Shelves.Desktop`: Explorer's desktop (view, keeper, input, wallpaper, shell operations, Fences import).

pub mod desktop_input;
pub mod desktop_view;
pub mod fences_reader;
pub mod icon_keeper;
pub mod shell_com;
pub mod shell_ops;
pub mod wallpaper;

pub use desktop_input::DesktopInput;
pub use desktop_view::{DesktopItem, DesktopView};
pub use fences_reader::FencesReader;
pub use icon_keeper::IconKeeper;
pub use shell_ops::{ItemGroup, ShellOps};
pub use wallpaper::Wallpaper;
