//! `Theme`: the colours shared by shelves, menus and the settings window.

use crate::gfx::Color;
use crate::interop::native::Native;

/// Colours shared by shelves, menus and the settings window. A value (C# `sealed record Theme(bool Dark)`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Theme {
    pub dark: bool,
}

impl Theme {
    #[cfg(test)]
    pub const fn new(dark: bool) -> Theme {
        Theme { dark }
    }
    /// C# `Theme.Current`: Windows' app theme now (registry, read on every call; `Native::force_dark` wins).
    pub fn current() -> Theme {
        Theme { dark: Native::system_dark() }
    }
    pub const fn window(&self) -> Color {
        if self.dark { Color::from_rgb(30, 32, 32) } else { Color::from_rgb(243, 245, 244) }
    }
    pub const fn surface(&self) -> Color {
        if self.dark { Color::from_rgb(40, 43, 43) } else { Color::WHITE }
    }
    pub const fn input(&self) -> Color {
        if self.dark { Color::from_rgb(52, 56, 56) } else { Color::from_rgb(246, 247, 247) }
    }
    pub const fn border(&self) -> Color {
        if self.dark { Color::from_rgb(62, 66, 66) } else { Color::from_rgb(222, 225, 224) }
    }
    pub const fn text(&self) -> Color {
        if self.dark { Color::from_rgb(238, 238, 238) } else { Color::from_rgb(25, 25, 25) }
    }
    pub const fn dim(&self) -> Color {
        if self.dark { Color::from_rgb(160, 166, 166) } else { Color::from_rgb(105, 110, 110) }
    }
    pub const fn accent(&self) -> Color {
        if self.dark { Color::from_rgb(140, 160, 255) } else { Color::from_rgb(60, 78, 200) }
    }
    pub const fn accent_fill(&self) -> Color {
        Color::from_rgb(76, 96, 226)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_match_the_csharp_record() {
        let d = Theme::new(true);
        let l = Theme::new(false);
        assert_eq!(d.window(), Color::from_rgb(30, 32, 32));
        assert_eq!(l.surface(), Color::WHITE);
        assert_eq!(d.accent(), Color::from_rgb(140, 160, 255));
        assert_eq!(l.accent_fill(), d.accent_fill());
        assert_eq!(l.dim(), Color::from_rgb(105, 110, 110));
    }
}
