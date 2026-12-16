//! `Section`: a rounded card with a title that holds a group of settings.

use crate::forms::{Control, ControlBase, FontSpec, PaintEventArgs};
use crate::gfx::{Font, FontStyle, Pen, Rect, RectF, SmoothingMode, SolidBrush, TextFormatFlags, TextRenderer};
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::UI::WindowsAndMessaging::{WS_CLIPCHILDREN, WS_EX_CONTROLPARENT};

/// A rounded "card" with a title, holding a settings group (C# `Panel` subclass: a container with
/// WS_EX_CONTROLPARENT; its own back colour is the theme's Surface so children's backdrops find it).
pub struct Section {
    pub(crate) base: ControlBase,
    pub(crate) theme: Cell<Theme>,
    pub(crate) glyph: RefCell<String>,
}

impl Section {
    /// The C# `Padding` (16, 44, 16, 12), logical pixels: the title area above, the margins around the content.
    pub const PADDING: crate::gfx::Padding = crate::gfx::Padding::new(16, 44, 16, 12);

    /// C# `new Section(title)`: Text = title, Padding (16, 44, 16, 12), auto-size height (the owner lays it out).
    pub fn new(title: &str) -> Rc<Section> {
        Rc::new_cyclic(|me: &Weak<Section>| {
            let base = ControlBase::new(me.clone());
            // A Panel: a container that Tab walks into, painting under its children only.
            base.set_create_params(|p| {
                p.style |= WS_CLIPCHILDREN;
                p.ex_style |= WS_EX_CONTROLPARENT;
            });
            base.set_resize_redraw(true);
            base.set_text(title);
            let t = Theme::current();
            // Styler.Backdrop treated any Section ancestor as its Surface colour: being opaque Surface does that.
            base.set_back_color(Some(t.surface()));
            Section { base, theme: Cell::new(t), glyph: RefCell::new(String::new()) }
        })
    }
    pub fn set_theme(&self, t: Theme) {
        self.theme.set(t);
        self.base.set_back_color(Some(t.surface()));
    }
    pub fn set_glyph(&self, g: &str) {
        *self.glyph.borrow_mut() = g.to_string();
        self.base.invalidate();
    }
}

impl Control for Section {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    /// The card: corners in the backdrop colour, rounded Surface fill with a Border line, glyph and title.
    fn on_paint_background(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.clear(self.base.backdrop(t.window()));
        let s = self.base.scale();
        let (w, h) = (self.base.width(), self.base.height());
        {
            let p = Art::round_rect(RectF::new(0.5, 0.5, (w - 1) as f32, (h - 1) as f32), 10.0 * s);
            g.fill_path(&SolidBrush::new(t.surface()), &p);
            g.draw_path(&Pen::new(t.border(), 1.0), &p);
        }
        let rtl = self.base.right_to_left();
        let (x, y, gs) = ((16.0 * s) as i32, (12.0 * s) as i32, (20.0 * s) as i32);
        let glyph_rect = Rect::new(if rtl { w - x - gs } else { x }, y, gs, gs);
        let dpi = self.base.device_dpi();
        let glyph = self.glyph.borrow().clone();
        if !glyph.is_empty() {
            let gf = Font::from_points(Art::icon_font_name(), 11.0, FontStyle::REGULAR, dpi);
            TextRenderer::draw_text_on(
                g,
                &glyph,
                &gf,
                glyph_rect,
                t.accent(),
                None,
                TextFormatFlags::HORIZONTAL_CENTER | TextFormatFlags::VERTICAL_CENTER,
            );
        }
        let tf = FontSpec::points("Segoe UI Semibold", 10.5).resolve(dpi);
        let tx = x + gs + (8.0 * s) as i32;
        let tr = if rtl { Rect::new(x, y, w - tx - x, gs) } else { Rect::new(tx, y, w - tx - x, gs) };
        let flags = TextFormatFlags::VERTICAL_CENTER
            | if rtl { TextFormatFlags::RIGHT | TextFormatFlags::RIGHT_TO_LEFT } else { TextFormatFlags::LEFT };
        TextRenderer::draw_text_on(g, &self.base.text(), &tf, tr, t.text(), None, flags);
    }
}
