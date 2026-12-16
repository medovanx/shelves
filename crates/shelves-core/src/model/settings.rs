use std::io;
use std::path::Path;

use serde::Serialize;
use serde::de::IgnoredAny;

use super::colors::Colors;
use super::json::{Json, enum_from_json, enum_to_json, field};
use super::layout::{IconSize, object_visitor};
use crate::compat::DateTime;

/// Where a shelf's title sits in its title bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum TitleAlign {
    /// Left (start).
    #[default]
    Left = 0,
    /// Centred.
    Center = 1,
    /// Right (end).
    Right = 2,
}

impl TitleAlign {
    /// Every value, in numeric order.
    pub const ALL: [TitleAlign; 3] = [TitleAlign::Left, TitleAlign::Center, TitleAlign::Right];
    /// The JSON names, in the same order.
    pub const NAMES: [&'static str; 3] = ["Left", "Center", "Right"];
}

enum_to_json!(TitleAlign);
enum_from_json!(TitleAlign);

/// User preferences, saved as JSON beside the layout.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Settings {
    /// The file format version ([`Settings::CURRENT_VERSION`] once migrated).
    pub version: i32,
    /// `"en"` or `"ar"`; empty follows Windows.
    pub language: String,
    /// Start Shelves when Windows starts.
    pub start_with_windows: bool,
    /// Adds "New shelf" to the desktop's own right-click menu while Shelves runs.
    pub desktop_menu: bool,
    /// Double-clicking the desktop hides the shelves.
    pub double_click_hides: bool,
    /// Shelves draws the desktop's icons itself (Explorer's own are hidden while it runs).
    pub draw_desktop: bool,
    /// With grid alignment on, the desktop Shelves draws shows each grid cell faintly while icons are moved.
    pub show_grid_slots: bool,
    /// Snap desktop icons to the grid. Shelves does this itself while it runs, because Windows' own "Align icons to
    /// grid" will not let hidden icons stay off screen. Windows' switch is set to match when Shelves exits.
    pub align_to_grid: bool,
    /// How solid a shelf's colour is over the blurred wallpaper, 0 (clear glass) to 100 (solid).
    pub opacity: i32,
    /// The colour of every shelf (`"#RRGGBB"`), or empty for the theme's own.
    pub tint: String,
    /// The corner radius of shelves, 0 to 16.
    pub corner_radius: i32,
    /// Where titles sit.
    pub title_align: TitleAlign,
    /// Lines of text under an icon, 1 to 3.
    pub label_lines: i32,
    /// The icon size of new shelves.
    pub default_icon_size: IconSize,
    /// The wait before a rolled-up shelf opens under the mouse, 0 to 3000 ms.
    pub hover_delay_ms: i32,
    /// The wait before an open shelf rolls up after the mouse leaves, 0 to 5000 ms.
    pub leave_delay_ms: i32,
    /// Hovering a rolled-up shelf opens it.
    pub hover_to_peek: bool,
    /// Animate rolling up and opening. Shelves' own choice, not Windows' animation effects setting.
    pub animate_roll: bool,
    /// Check for updates.
    pub check_updates: bool,
    /// When updates were last checked (the app stores `DateTime::utc_now()`).
    pub last_update_check: DateTime,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: Self::CURRENT_VERSION,
            language: String::new(),
            start_with_windows: true,
            desktop_menu: false,
            double_click_hides: true,
            draw_desktop: false,
            show_grid_slots: false,
            align_to_grid: false,
            opacity: 50,
            tint: String::new(),
            corner_radius: 4,
            title_align: TitleAlign::Center,
            label_lines: 3,
            default_icon_size: IconSize::Medium,
            hover_delay_ms: 0,
            leave_delay_ms: 0,
            hover_to_peek: true,
            animate_roll: true,
            check_updates: true,
            last_update_check: DateTime::MIN_VALUE,
        }
    }
}

impl Settings {
    /// The current file format version.
    pub const CURRENT_VERSION: i32 = 4;

    /// Loads the settings, upgrading older versions. A missing or broken file gives the defaults.
    pub fn load(path: &Path) -> Settings {
        Self::migrate(Json::read::<Settings>(path).unwrap_or_default())
    }

    /// Upgrades older versions' untouched defaults, normalises the tint and clamps every value into range.
    /// (C# changed the object in place and returned it; see also [`Settings::migrate_in_place`].)
    pub fn migrate(mut s: Settings) -> Settings {
        s.migrate_in_place();
        s
    }

    /// [`Settings::migrate`] on this value.
    pub fn migrate_in_place(&mut self) {
        let s = self;
        if s.version < 2 {
            // Version 1's slower hover timings and weaker glass: move to the new defaults unless the user changed them.
            if s.hover_delay_ms == 300 {
                s.hover_delay_ms = 150;
            }
            if s.leave_delay_ms == 500 {
                s.leave_delay_ms = 300;
            }
            if s.opacity == 55 {
                s.opacity = 60;
            }
        }
        // Version 3 rolls up the moment the mouse leaves, unless the user chose a delay of their own.
        if s.version < 3 && matches!(s.leave_delay_ms, 300 | 500) {
            s.leave_delay_ms = 0;
        }
        // Version 4's defaults, for values the user never changed.
        if s.version < 4 {
            if s.corner_radius == 8 {
                s.corner_radius = 4;
            }
            if matches!(s.opacity, 55 | 60) {
                s.opacity = 50;
            }
            if s.label_lines == 2 {
                s.label_lines = 3;
            }
            if matches!(s.hover_delay_ms, 150 | 300) {
                s.hover_delay_ms = 0;
            }
        }
        s.tint = Colors::normalize(Some(&s.tint));
        s.opacity = s.opacity.clamp(0, 100);
        s.corner_radius = s.corner_radius.clamp(0, 16);
        s.label_lines = s.label_lines.clamp(1, 3);
        s.hover_delay_ms = s.hover_delay_ms.clamp(0, 3000);
        s.leave_delay_ms = s.leave_delay_ms.clamp(0, 5000);
        s.version = Self::CURRENT_VERSION;
    }

    /// Writes the settings (see [`Json::write`]).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        Json::write(path, self)
    }
}

const SETTINGS_FIELDS: [&str; 20] = [
    "Version",
    "Language",
    "StartWithWindows",
    "DesktopMenu",
    "DoubleClickHides",
    "DrawDesktop",
    "ShowGridSlots",
    "AlignToGrid",
    "Opacity",
    "Tint",
    "CornerRadius",
    "TitleAlign",
    "LabelLines",
    "DefaultIconSize",
    "HoverDelayMs",
    "LeaveDelayMs",
    "HoverToPeek",
    "AnimateRoll",
    "CheckUpdates",
    "LastUpdateCheck",
];

object_visitor!(Settings, "a Settings object", |map, key, s| {
    match field(&key, &SETTINGS_FIELDS) {
        Some(0) => s.version = map.next_value()?,
        // A null string is "" (C# set null, and the migration made it "").
        Some(1) => s.language = map.next_value::<Option<String>>()?.unwrap_or_default(),
        Some(2) => s.start_with_windows = map.next_value()?,
        Some(3) => s.desktop_menu = map.next_value()?,
        Some(4) => s.double_click_hides = map.next_value()?,
        Some(5) => s.draw_desktop = map.next_value()?,
        Some(6) => s.show_grid_slots = map.next_value()?,
        Some(7) => s.align_to_grid = map.next_value()?,
        Some(8) => s.opacity = map.next_value()?,
        Some(9) => s.tint = map.next_value::<Option<String>>()?.unwrap_or_default(),
        Some(10) => s.corner_radius = map.next_value()?,
        Some(11) => s.title_align = map.next_value()?,
        Some(12) => s.label_lines = map.next_value()?,
        Some(13) => s.default_icon_size = map.next_value()?,
        Some(14) => s.hover_delay_ms = map.next_value()?,
        Some(15) => s.leave_delay_ms = map.next_value()?,
        Some(16) => s.hover_to_peek = map.next_value()?,
        Some(17) => s.animate_roll = map.next_value()?,
        Some(18) => s.check_updates = map.next_value()?,
        Some(19) => s.last_update_check = map.next_value()?,
        _ => {
            map.next_value::<IgnoredAny>()?;
        }
    }
});
