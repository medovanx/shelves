//! Drawing the shelf (glass over the blurred wallpaper, tint, border, title, items) into a
//! premultiplied bitmap pushed to the layered window.

use crate::common::CoreBox;
use crate::forms::Screen;
use crate::gfx::{
    Bitmap, Color, CompositingMode, Font, FontStyle, Graphics, GraphicsPath, InterpolationMode, Pen, PixelFormat, PixelOffsetMode, Point,
    Rect, RectF, Size, SmoothingMode, SolidBrush, StringAlignment, StringFormat, StringFormatFlags, StringTrimming, TextRenderingHint,
};
use crate::interop::native::Native;
use crate::localization::strings::L;
use crate::ui::shelf::shelf_item::IconCache;
use crate::ui::shelf::shelf_window::ShelfWindow;
use crate::ui::shelf::shelf_window_input::DragKind;
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use shelves_core::geometry::Edge;
use shelves_core::model::{Colors, TitleAlign};
use std::cell::{Cell, RefCell};

/// A shelf window's paint state (the window embeds it as `paint`).
pub struct PaintState {
    /// The mouse is over the shelf.
    pub(crate) hot: Cell<bool>,
    /// The open shelf, drawn once when a roll starts; each frame of the roll is a crop of it.
    pub(crate) open_frame: RefCell<Option<Bitmap>>,
}

impl PaintState {
    pub fn new() -> PaintState {
        PaintState { hot: Cell::new(false), open_frame: RefCell::new(None) }
    }
}

impl Default for PaintState {
    fn default() -> Self {
        PaintState::new()
    }
}

/// The title bar of a window of `size`: all of it on a side tab, at the bottom for a bottom shelf, else at the top.
fn title_rect_for(size: Size, side_tab: bool, edge: Edge, title_h: i32) -> Rect {
    if side_tab {
        Rect::new(0, 0, size.width, size.height)
    } else if edge == Edge::Bottom {
        Rect::new(0, size.height - title_h, size.width, title_h)
    } else {
        Rect::new(0, 0, size.width, title_h)
    }
}

/// Where icons go in an open shelf of `w` x `h`.
fn content_rect_for(w: i32, h: i32, edge: Edge, pad: i32, title_h: i32, tab_h: i32) -> Rect {
    if edge == Edge::Bottom {
        Rect::new(pad, pad, w - pad * 2, h - title_h - tab_h - pad * 2)
    } else {
        Rect::new(pad, title_h + tab_h + pad / 2, w - pad * 2, h - title_h - tab_h - pad - pad / 2)
    }
}

/// Corners against the screen edge a shelf is docked to stay square: (tl, tr, br, bl).
fn corners_for(edge: Edge) -> (bool, bool, bool, bool) {
    match edge {
        Edge::Top => (false, false, true, true),
        Edge::Bottom => (true, true, false, false),
        Edge::Left => (false, true, true, false),
        Edge::Right => (true, false, false, true),
        Edge::None => (true, true, true, true),
    }
}

/// The part of a `w` x `h` box the border is drawn in: without the row or column against the docked screen edge.
fn border_keep(edge: Edge, w: i32, h: i32) -> Rect {
    match edge {
        Edge::Top => Rect::new(0, 1, w, h),
        Edge::Bottom => Rect::new(0, 0, w, h - 1),
        Edge::Left => Rect::new(1, 0, w, h),
        Edge::Right => Rect::new(0, 0, w - 1, h),
        Edge::None => Rect::new(0, 0, w, h),
    }
}

/// Text that reads on a tint: the theme's when see-through or untinted, else dark on light and light on dark.
fn text_color_for(tint: Color, opacity: i32, th: Theme) -> Color {
    if opacity < 35 || tint == th.window() {
        return th.text();
    }
    if Colors::is_light(tint.r as i32, tint.g as i32, tint.b as i32) { Color::from_rgb(25, 25, 25) } else { Color::from_rgb(240, 240, 240) }
}

/// The title's horizontal alignment for the setting (mirrored in Arabic).
fn title_alignment(a: TitleAlign, ar: bool) -> StringAlignment {
    match a {
        TitleAlign::Left => {
            if ar {
                StringAlignment::Far
            } else {
                StringAlignment::Near
            }
        }
        TitleAlign::Right => {
            if ar {
                StringAlignment::Near
            } else {
                StringAlignment::Far
            }
        }
        TitleAlign::Center => StringAlignment::Center,
    }
}

/// C# `new StringFormat(StringFormatFlags.NoWrap) { Alignment, LineAlignment = Center, Trimming = EllipsisCharacter }`
/// plus DirectionRightToLeft in Arabic.
fn one_line_format(align: StringAlignment) -> StringFormat {
    let sf = StringFormat::new();
    let mut flags = StringFormatFlags::NO_WRAP;
    if L::ar() {
        flags |= StringFormatFlags::DIRECTION_RIGHT_TO_LEFT;
    }
    sf.set_format_flags(flags);
    sf.set_alignment(align);
    sf.set_line_alignment(StringAlignment::Center);
    sf.set_trimming(StringTrimming::EllipsisCharacter);
    sf
}

impl ShelfWindow {
    /// The app's theme now.
    pub(crate) fn th(&self) -> Theme {
        self.app().theme.get()
    }
    /// The title bar in client coordinates: at the bottom for a bottom shelf (it rolls down to it).
    pub(crate) fn title_rect(&self, size: Size) -> Rect {
        title_rect_for(size, self.side_tab(), self.edge(), self.title_h())
    }
    /// Where icons go, in client coordinates of the open shelf.
    pub(crate) fn content_rect(&self) -> Rect {
        let open = self.open.get();
        content_rect_for(open.w, open.h, self.edge(), self.pad(), self.title_h(), self.tab_h())
    }
    /// Offset from the open shelf's client coordinates to the window's while it is part rolled: content keeps its
    /// place on screen while the window around it grows or shrinks.
    pub(crate) fn content_shift(&self, now: CoreBox) -> Point {
        let open = self.open.get();
        Point::new(open.x - now.x, open.y - now.y)
    }
    /// For --shots: the shelf as it would look on screen, at `b`, without showing a window (`roll` 1 = open).
    pub fn snapshot(&self, b: CoreBox, roll: f64) -> Bitmap {
        self.open.set(b);
        self.shown.set(roll);
        self.layout_items();
        let t = self.target();
        let bmp = Bitmap::with_format(t.w, t.h, PixelFormat::Format32bppPArgb);
        {
            let mut g = Graphics::from_image(&bmp);
            self.paint_shelf(&mut g, t);
        }
        bmp
    }
    /// For --shots: draw as hovered.
    pub fn set_hover(&self, on: bool) {
        self.paint.hot.set(on);
    }
    /// Draws the shelf for its current state and pushes it to the window.
    pub(crate) fn render(&self) {
        let b = self.target();
        if b.w <= 0 || b.h <= 0 {
            return;
        }
        let Some(bmp) = Bitmap::try_new(b.w, b.h, PixelFormat::Format32bppPArgb) else { return };
        {
            let mut g = Graphics::from_image(&bmp);
            let framed = self.anim.enabled() && self.paint.open_frame.borrow().is_some();
            if framed {
                self.paint_frame(&mut g, b);
            } else {
                self.paint_shelf(&mut g, b);
            }
        }
        Native::push_layered(self.base.handle(), &bmp, b.x, b.y, 255);
    }
    /// Draws the open shelf once, for the frames of a roll.
    pub(crate) fn cache_open_frame(&self) {
        let old = self.paint.open_frame.replace(None);
        drop(old);
        let open = self.open.get();
        let saved = self.shown.get();
        self.shown.set(1.0);
        // Painted before it is stored: painting may ask the shell for icons, which can run messages.
        let frame = Bitmap::try_new(open.w, open.h, PixelFormat::Format32bppPArgb);
        if let Some(frame) = &frame {
            let mut g = Graphics::from_image(frame);
            self.paint_shelf(&mut g, open);
        }
        self.shown.set(saved);
        *self.paint.open_frame.borrow_mut() = frame;
    }
    /// One frame of a roll: the part of the open shelf the window shows now, with its corners and border. A plain copy,
    /// so every frame is fast however many icons the shelf holds.
    pub(crate) fn paint_frame(&self, g: &mut Graphics, b: CoreBox) {
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.set_pixel_offset_mode(PixelOffsetMode::HighQuality);
        let shape = self.shape_path(b, 0.0);
        g.set_clip_path(&shape);
        g.set_compositing_mode(CompositingMode::SourceCopy);
        let open = self.open.get();
        {
            let frame = self.paint.open_frame.borrow();
            if let Some(frame) = frame.as_ref() {
                g.draw_image_src(
                    frame,
                    RectF::new(0.0, 0.0, b.w as f32, b.h as f32),
                    RectF::new((b.x - open.x) as f32, (b.y - open.y) as f32, b.w as f32, b.h as f32),
                    None,
                );
            }
        }
        g.set_compositing_mode(CompositingMode::SourceOver);
        g.reset_clip();
        self.draw_border(g, b);
    }
    /// Corners against the screen edge a shelf is docked to stay square, so it sits flush: (tl, tr, br, bl).
    pub(crate) fn corners(&self) -> (bool, bool, bool, bool) {
        corners_for(self.edge())
    }
    /// Corner radius: the setting x scale, at most half the smaller side.
    pub(crate) fn radius(&self, b: CoreBox) -> f32 {
        let r = self.app().settings.borrow().corner_radius;
        (r as f32 * self.s()).min(b.w.min(b.h) as f32 / 2.0)
    }
    /// The shelf's outline, inset by `inset`.
    pub(crate) fn shape_path(&self, b: CoreBox, inset: f32) -> GraphicsPath {
        let (tl, tr, br, bl) = self.corners();
        Art::round_rect_corners(
            RectF::new(inset, inset, b.w as f32 - inset * 2.0, b.h as f32 - inset * 2.0),
            (self.radius(b) - inset).max(0.0),
            tl,
            tr,
            br,
            bl,
        )
    }
    /// The 1 px border, left off the side that touches the screen edge.
    pub(crate) fn draw_border(&self, g: &mut Graphics, b: CoreBox) {
        let th = self.th();
        let border = Pen::new(Color::with_alpha(if th.dark { 30 } else { 28 }, if th.dark { Color::WHITE } else { Color::BLACK }), 1.0);
        let path = self.shape_path(b, 0.5);
        let state = g.save();
        // Pixel centres at half coordinates: a 1 px pen on a path inset by half a pixel covers exactly one pixel row,
        // instead of smearing over two (which read as a soft rim, like a shadow).
        g.set_pixel_offset_mode(PixelOffsetMode::HighQuality);
        g.set_clip_rect(border_keep(self.edge(), b.w, b.h));
        g.draw_path(&border, &path);
        g.restore(state);
    }
    /// The shelf's colour: its own, the setting for all shelves, or the theme's.
    pub(crate) fn tint_color(&self) -> Color {
        let own = self.read_model(|m| Colors::parse(m.tint.as_deref()));
        if let Some((r, g, b)) = own {
            return Color::from_rgb(r, g, b);
        }
        let app = self.app();
        let all = Colors::parse(Some(app.settings.borrow().tint.as_str()));
        match all {
            Some((r, g, b)) => Color::from_rgb(r, g, b),
            None => app.theme.get().window(),
        }
    }
    /// The shelf's opacity: its own, or the setting.
    pub(crate) fn opacity_percent(&self) -> i32 {
        let own = self.read_model(|m| m.opacity);
        own.unwrap_or_else(|| self.app().settings.borrow().opacity)
    }
    /// Text that reads on the shelf: dark on a light colour, light on a dark one (the theme's when see-through).
    pub(crate) fn text_color(&self) -> Color {
        text_color_for(self.tint_color(), self.opacity_percent(), self.th())
    }
    /// The whole shelf at a box: glass, tint, border, title (or side tab), tabs, items.
    pub(crate) fn paint_shelf(&self, g: &mut Graphics, b: CoreBox) {
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.set_text_rendering_hint(TextRenderingHint::AntiAliasGridFit);
        g.set_interpolation_mode(InterpolationMode::HighQualityBicubic);
        // Pixel edges on whole coordinates: a shape from 0 fills row 0 fully (no half-lit row at the screen edge).
        g.set_pixel_offset_mode(PixelOffsetMode::HighQuality);
        let s = self.s();
        let app = self.app();
        let th = self.th();
        let (edge, title_text, portal, pinned) = self.read_model(|m| (m.edge, m.title.clone(), m.portal_ref().is_some(), m.pinned));
        let size = Size::new(b.w, b.h);
        let r = RectF::new(0.0, 0.0, b.w as f32, b.h as f32);
        let shape = self.shape_path(b, 0.0);

        // Glass: the blurred wallpaper behind the shelf under the shelf's colour, as solid as its opacity says.
        g.set_clip_path(&shape);
        let mut alpha = (self.opacity_percent() as f64 / 100.0 * 255.0).round_ties_even() as i32;
        let wall = if alpha < 255 { app.wallpaper.blurred(Screen::from_rectangle(Rect::from_box(b)).bounds) } else { None };
        if let Some(wall) = wall {
            let mon = Screen::from_rectangle(Rect::from_box(b)).bounds;
            let k = wall.width() as f32 / mon.width as f32;
            let src = RectF::new((b.x - mon.x) as f32 * k, (b.y - mon.y) as f32 * k, b.w as f32 * k, b.h as f32 * k);
            g.draw_image_src(&wall, RectF::new(0.0, 0.0, b.w as f32, b.h as f32), src, None);
        } else {
            alpha = 255;
        }
        let tint_color = self.tint_color();
        g.fill_rectangle(&SolidBrush::new(Color::with_alpha(alpha, tint_color)), r);
        g.set_pixel_offset_mode(PixelOffsetMode::Default);

        // Title.
        let side_tab = self.side_tab();
        let title = self.title_rect(size);
        let btn = (24.0 * s) as i32;
        let portal_button = if portal && !side_tab {
            Some(Rect::new(
                if L::ar() { (6.0 * s) as i32 } else { b.w - btn - (6.0 * s) as i32 },
                title.y + (title.height - btn) / 2,
                btn,
                btn,
            ))
        } else {
            None
        };
        self.input.portal_button.set(portal_button);
        let text = if !title_text.is_empty() { title_text } else { L::t("DefaultTitle") };
        let title_font = Font::new("Segoe UI Semibold", 13.0 * s, FontStyle::REGULAR);
        let text_color = self.text_color();
        let dim = Color::with_alpha(170, text_color);
        if side_tab {
            self.draw_side_title(g, &text, &title_font, title);
        } else {
            let tr = title.inflate(-((12.0 * s) as i32), 0);
            let align = title_alignment(app.settings.borrow().title_align, L::ar());
            let sf = one_line_format(align);
            g.draw_string(&text, &title_font, &SolidBrush::new(text_color), tr.to_rectf(), Some(&sf));
            if let Some(pb) = portal_button
                && self.is_open()
            {
                let c = if self.input.hot_portal.get() { th.accent() } else { dim };
                Art::glyph_centered(g, Art::ICON_OPEN, 13.0 * s, pb.to_rectf(), c);
            }
            if pinned {
                // A small pin at the title's start, so a pinned shelf is told apart from one that can roll up.
                let pw = (24.0 * s) as i32;
                let pr = Rect::new(
                    if L::ar() { b.w - pw - (6.0 * s) as i32 } else { (6.0 * s) as i32 },
                    title.y + (title.height - pw) / 2,
                    pw,
                    pw,
                );
                Art::glyph_centered(g, Art::ICON_PIN, 11.0 * s, pr.to_rectf(), dim);
            }

            // A faint line between title and icons while open.
            if self.shown.get() > 0.05 {
                let ly = (if edge == Edge::Bottom { title.top() } else { title.bottom() - 1 }) as f32;
                let lp = Pen::new(Color::with_alpha(if th.dark { 36 } else { 30 }, text_color), 1.0);
                g.draw_line(&lp, 0.0, ly, b.w as f32, ly);
            }
        }

        // Tabs, then icons, clipped to the visible part of the shelf.
        if self.shown.get() > 0.05 && !side_tab || self.is_open() {
            self.paint_tabs(g, b);
            self.paint_items(g, b, s);
        }

        g.reset_clip();
        self.draw_border(g, b);

        if self.input.drop_hover.get() {
            let dp = Pen::new(Color::with_alpha(220, th.accent()), 2.0 * s);
            let dr = self.shape_path(b, 1.0);
            g.draw_path(&dp, &dr);
        }
    }
    /// The title rotated on a side tab.
    pub(crate) fn draw_side_title(&self, g: &mut Graphics, text: &str, f: &Font, tab: Rect) {
        // Right edge reads bottom to top, left edge top to bottom: the tops of the letters face the screen's edge.
        let s = self.s();
        let state = g.save();
        let left = self.edge() == Edge::Left;
        g.translate_transform(tab.width as f32 / 2.0, tab.height as f32 / 2.0);
        g.rotate_transform(if left { 90.0 } else { -90.0 });
        let rr =
            RectF::new(-(tab.height as f32) / 2.0 + 10.0 * s, -(tab.width as f32) / 2.0, tab.height as f32 - 20.0 * s, tab.width as f32);
        let sf = one_line_format(StringAlignment::Center);
        g.draw_string(text, f, &SolidBrush::new(self.text_color()), rr, Some(&sf));
        g.restore(state);
    }
    /// The icons and labels (selection, hover, cut, empty-shelf message).
    pub(crate) fn paint_items(&self, g: &mut Graphics, b: CoreBox, s: f32) {
        let shift = self.content_shift(b);
        let content = self.content_rect().offset(shift.x, shift.y);
        let edge = self.edge();
        let title = self.title_rect(Size::new(b.w, b.h));
        let mut clip = Rect::intersect(content, Rect::new(0, 0, b.w, b.h));
        clip = if edge == Edge::Bottom {
            Rect::from_ltrb(clip.left(), clip.top(), clip.right(), clip.bottom().min(title.top()))
        } else {
            Rect::from_ltrb(clip.left(), clip.top().max(title.bottom()), clip.right(), clip.bottom())
        };
        if clip.width <= 0 || clip.height <= 0 {
            return;
        }
        let old_clip = g.save();
        g.intersect_clip(clip.to_rectf());

        let app = self.app();
        let th = self.th();
        let scroll = self.items.scroll.get();
        let px = self.icon_px();
        let label_h = self.label_h();
        let lf = Font::new("Segoe UI", 12.0 * s, FontStyle::REGULAR);
        let text_color = self.text_color();
        let text_brush = SolidBrush::new(text_color);
        // Windows' icon-label shadows setting, for light text only (a shadow under dark text just smudges it).
        let shadowed = app.label_shadows.get() && text_color.brightness() > 0.5;
        let shadow_hard = SolidBrush::new(Color::from_argb(170, 0, 0, 0));
        let shadow_soft = SolidBrush::new(Color::from_argb(70, 0, 0, 0));
        let sf = StringFormat::new();
        sf.set_alignment(StringAlignment::Center);
        sf.set_line_alignment(StringAlignment::Near);
        sf.set_trimming(StringTrimming::EllipsisWord);
        if L::ar() {
            sf.set_format_flags(sf.format_flags() | StringFormatFlags::DIRECTION_RIGHT_TO_LEFT);
        }

        // A copy: drawing asks the shell for icons, which can run messages that change the list.
        let items = self.items.items.borrow().clone();
        let hover_item = self.items.hover_item.borrow().clone();
        if items.is_empty() {
            let eb = SolidBrush::new(Color::with_alpha(170, text_color));
            let ef = StringFormat::new();
            ef.set_alignment(StringAlignment::Center);
            ef.set_line_alignment(StringAlignment::Center);
            let portal = self.read_model(|m| m.portal_ref().map(str::to_string));
            let msg = match portal {
                None => L::t("Empty"),
                Some(p) if std::path::Path::new(&p).is_dir() => L::t("EmptyPortal"),
                Some(_) => L::t("PortalMissing"),
            };
            g.draw_string(&msg, &lf, &eb, content.to_rectf(), Some(&ef));
        }

        for it in &items {
            let cell = it.cell.offset(shift.x, shift.y - scroll);
            if !cell.intersects_with(clip) {
                continue;
            }
            let sel = self.items.selected.borrow().contains_key(&it.name);
            let over = hover_item.as_deref() == Some(it.name.as_str());
            if sel || over {
                let hc = if sel {
                    Color::with_alpha(if th.dark { 70 } else { 50 }, th.accent())
                } else {
                    Color::with_alpha(if th.dark { 28 } else { 20 }, text_color)
                };
                Art::fill_round(g, cell.inflate(-((2.0 * s) as i32), -((1.0 * s) as i32)).to_rectf(), 5.0 * s, hc);
            }
            let icon = IconCache::get(&it.name, px);
            let ir = Rect::new(cell.x + (cell.width - px) / 2, cell.y + (6.0 * s) as i32, px, px);
            if let Some(icon) = icon {
                // Thumbnails keep their aspect ratio inside the icon square.
                let (iw, ih) = (icon.width() as f32, icon.height() as f32);
                let k = (px as f32 / iw).min(px as f32 / ih);
                let dr = RectF::new(ir.x as f32 + (px as f32 - iw * k) / 2.0, ir.y as f32 + (px as f32 - ih * k) / 2.0, iw * k, ih * k);
                g.draw_image(&icon, dr);
            }
            let lr = RectF::new(cell.x as f32 + 2.0 * s, ir.bottom() as f32 + 4.0 * s, cell.width as f32 - 4.0 * s, label_h as f32);
            if shadowed {
                // Like the desktop's labels: a soft dark shadow down and to the right.
                g.draw_string(&it.label, &lf, &shadow_soft, lr.offset(1.0, 2.0), Some(&sf));
                g.draw_string(&it.label, &lf, &shadow_soft, lr.offset(2.0, 1.0), Some(&sf));
                g.draw_string(&it.label, &lf, &shadow_hard, lr.offset(1.0, 1.0), Some(&sf));
            }
            g.draw_string(&it.label, &lf, &text_brush, lr, Some(&sf));
        }

        if self.input.drag.get() == DragKind::Marquee {
            let mr = self.marquee_rect().offset(shift.x, shift.y - scroll);
            let mb = SolidBrush::new(Color::with_alpha(40, th.accent()));
            let mp = Pen::new(Color::with_alpha(160, th.accent()), 1.0);
            g.fill_rect(&mb, mr);
            g.draw_rectangle(&mp, mr.to_rectf());
        }

        // Scrollbar when the icons do not fit.
        let content_h = self.content_height();
        let cr = self.content_rect();
        if content_h > cr.height && self.is_open() {
            let (visible, total) = (cr.height as f32, content_h as f32);
            let bar_h = (24.0 * s).max(visible * visible / total);
            let bar_y = content.top() as f32 + (visible - bar_h) * (scroll as f32 / 1f32.max(total - visible));
            let pad = self.pad() as f32;
            let bar_x = if L::ar() { content.left() as f32 - pad / 2.0 } else { content.right() as f32 + pad / 2.0 - 3.0 * s };
            Art::fill_round(
                g,
                RectF::new(bar_x, bar_y, 3.0 * s, bar_h),
                1.5 * s,
                Color::with_alpha(if th.dark { 90 } else { 80 }, text_color),
            );
        }
        g.restore(old_clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_bar_sits_by_the_edge() {
        let size = Size::new(300, 200);
        assert_eq!(title_rect_for(size, false, Edge::None, 30), Rect::new(0, 0, 300, 30));
        assert_eq!(title_rect_for(size, false, Edge::Bottom, 30), Rect::new(0, 170, 300, 30));
        assert_eq!(title_rect_for(size, true, Edge::Left, 30), Rect::new(0, 0, 300, 200));
    }

    #[test]
    fn content_leaves_room_for_title_and_tabs() {
        // Top title, a tab strip, padding 8.
        assert_eq!(content_rect_for(320, 240, Edge::None, 8, 30, 28), Rect::new(8, 62, 304, 170));
        // Bottom shelf: title and tabs below the icons.
        assert_eq!(content_rect_for(320, 240, Edge::Bottom, 8, 30, 0), Rect::new(8, 8, 304, 194));
        // Odd padding keeps C#'s integer halves.
        assert_eq!(content_rect_for(100, 100, Edge::None, 9, 30, 0), Rect::new(9, 34, 82, 57));
    }

    #[test]
    fn docked_corners_and_border_stay_square_at_the_edge() {
        assert_eq!(corners_for(Edge::Top), (false, false, true, true));
        assert_eq!(corners_for(Edge::Right), (true, false, false, true));
        assert_eq!(corners_for(Edge::None), (true, true, true, true));
        assert_eq!(border_keep(Edge::Left, 50, 40), Rect::new(1, 0, 50, 40));
        assert_eq!(border_keep(Edge::Bottom, 50, 40), Rect::new(0, 0, 50, 39));
    }

    #[test]
    fn text_reads_on_its_tint() {
        let th = Theme::new(true);
        assert_eq!(text_color_for(th.window(), 90, th), th.text());
        assert_eq!(text_color_for(Color::from_rgb(236, 238, 242), 20, th), th.text());
        assert_eq!(text_color_for(Color::from_rgb(236, 238, 242), 50, th), Color::from_rgb(25, 25, 25));
        assert_eq!(text_color_for(Color::from_rgb(46, 54, 72), 50, th), Color::from_rgb(240, 240, 240));
    }

    #[test]
    fn title_alignment_mirrors_in_arabic() {
        assert_eq!(title_alignment(TitleAlign::Left, false), StringAlignment::Near);
        assert_eq!(title_alignment(TitleAlign::Left, true), StringAlignment::Far);
        assert_eq!(title_alignment(TitleAlign::Right, true), StringAlignment::Near);
        assert_eq!(title_alignment(TitleAlign::Center, true), StringAlignment::Center);
    }
}
