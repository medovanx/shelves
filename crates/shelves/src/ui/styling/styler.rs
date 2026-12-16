//! Theme application for the settings window.

use crate::forms::{Control, Cursor, FontSpec, Label, Panel, TextBox, child_controls};
use crate::gfx::Color;
use crate::ui::controls::themed_button::ThemedButton;
use crate::ui::controls::{Section, Segmented, ThemedCombo, ThemedNumber, ToggleSwitch};
use crate::ui::styling::theme::Theme;

/// Applies the theme to standard controls inside a container (C# `static class Styler`). C#'s `ThemeCombo` styled a
/// stock ComboBox the app never used (dead code): not ported.
pub struct Styler;

impl Styler {
    /// Applies the theme to standard controls (inputs, labels, buttons) inside a container: for each direct child by
    /// type (labels: Text, or Dim when tagged "dim"; buttons: flat, Input/Text, hover colour; themed controls: `Theme`;
    /// plain panels: transparent), then recursively, except into ThemedNumber/ThemedCombo. Uses
    /// `dyn Control::downcast_ref` to tell the types apart.
    ///
    /// The children are found through their windows (WinForms' `Controls` collection), so the container's window must
    /// exist.
    pub fn apply(root: &dyn Control, t: Theme) {
        for c in child_controls(root.base().handle()) {
            let c: &dyn Control = &*c;
            let b = c.base();
            if let Some(tb) = c.downcast_ref::<TextBox>() {
                // C# also set BorderStyle.FixedSingle (no stock text box is ever inside the settings window).
                tb.base().set_back_color(Some(t.input()));
                tb.base().set_fore_color(Some(t.text()));
            } else if let Some(btn) = c.downcast_ref::<ThemedButton>() {
                btn.set_border_color(Some(t.border()));
                b.set_back_color(Some(t.input()));
                b.set_fore_color(Some(t.text()));
                btn.set_mouse_over_back_color(Some(if t.dark { Color::from_rgb(64, 68, 68) } else { Color::from_rgb(236, 240, 239) }));
                b.set_cursor(Cursor::Hand);
            } else if c.downcast_ref::<Label>().is_some() {
                b.set_fore_color(Some(if b.tag() == "dim" { t.dim() } else { t.text() }));
                b.set_back_color(None);
            } else if let Some(x) = c.downcast_ref::<ToggleSwitch>() {
                x.set_theme(t);
            } else if let Some(x) = c.downcast_ref::<ThemedCombo>() {
                x.set_theme(t);
            } else if let Some(x) = c.downcast_ref::<ThemedNumber>() {
                x.set_theme(t);
            } else if let Some(x) = c.downcast_ref::<Segmented>() {
                x.set_theme(t);
            } else if let Some(x) = c.downcast_ref::<Section>() {
                x.set_theme(t);
            }
            // Panel, TableLayoutPanel and FlowLayoutPanel (a Section is its own type here).
            if c.downcast_ref::<Panel>().is_some() {
                b.set_back_color(None);
            }
            // they style their own insides
            let own_insides = c.downcast_ref::<ThemedNumber>().is_some() || c.downcast_ref::<ThemedCombo>().is_some();
            if !own_insides {
                Styler::apply(c, t);
            }
        }
    }
    /// The Save button's look: accent fill, white Semibold 9.5 pt text, hover (24, 150, 122) (a teal, as the C# had it).
    pub fn primary(b: &ThemedButton, t: Theme) {
        b.base().set_back_color(Some(t.accent_fill()));
        b.base().set_fore_color(Some(Color::WHITE));
        b.set_border_color(Some(t.accent_fill()));
        b.set_mouse_over_back_color(Some(Color::from_rgb(24, 150, 122)));
        b.base().set_font(Some(FontSpec::points("Segoe UI Semibold", 9.5)));
    }
}
