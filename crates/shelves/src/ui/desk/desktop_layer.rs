//! `LayerIcon` and the window/drawing half of `DesktopLayer` (the input half, with its state
//! `LayerInputState`, is in `desktop_layer_input.rs`).

use crate::common::{CiSet, Pt, ci_set, eq_ignore_case};
use crate::desktop::ShellOps;
use crate::forms::{Control, ControlBase, CreateParams, DropTarget, KeyEventArgs, KeyPressEventArgs, Message, MouseEventArgs, Screen};
use crate::gfx::{
    Bitmap, Color, CompositingMode, DashStyle, Font, FontStyle, Graphics, ImageAttributes, InterpolationMode, Pen, PixelFormat, Point,
    Rect, RectF, SizeF, SmoothingMode, SolidBrush, StringAlignment, StringFormat, StringFormatFlags, StringTrimming, TextRenderingHint,
    with_measure_graphics,
};
use crate::interop::native::{Native, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER};
use crate::localization::L;
use crate::services::Log;
use crate::shelves_app::ShelvesApp;
use crate::ui::desk::desktop_layer_input::LayerInputState;
use crate::ui::desk::layer_surface::LayerSurface;
use crate::ui::shelf::IconCache;
use crate::ui::shelf::drag_ghost::DragGhost;
use crate::ui::styling::Art;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{HWND, LRESULT};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BOTTOM, SET_WINDOW_POS_FLAGS, WINDOWPOS, WM_CLIPBOARDUPDATE, WM_DPICHANGED, WM_WINDOWPOSCHANGING,
};

/// One desktop icon as the layer draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerIcon {
    /// Parsing name: a full path, or ::{GUID} for items such as the Recycle Bin.
    pub name: String,
    /// Index in Explorer's (hidden) desktop list, which keeps the item's position.
    pub index: i32,
    /// Position in Explorer's list-view coordinates (what Explorer saves).
    pub pos: Pt,
    pub label: String,
    /// The icon and its label, in layer client coordinates.
    pub r#box: Rect,
}

/// A label measurement key: (label, width, font size bits).
type MeasureKey = (String, i32, u32);

/// The desktop's icons, drawn by Shelves over one monitor. Explorer's own desktop list is hidden while this runs: it
/// still holds the items and their saved positions, but it never draws, takes a click or handles a drop, so nothing
/// Windows does with dropped icons can shuffle them. The window sits right above the desktop and below the shelves;
/// every pixel is at least faintly drawn, so it takes every click on the desktop. This part holds the window and the
/// drawing; the mouse, keys and drops are in desktop_layer_input.rs.
///
/// A layered window (WS_EX_LAYERED | WS_EX_TOOLWINDOW, shown without activation): no WM_PAINT; `render` draws into
/// the `LayerSurface` and pushes the dirty part.
pub struct DesktopLayer {
    pub(crate) me: Weak<DesktopLayer>,
    pub(crate) base: ControlBase,
    pub(crate) app: Weak<ShelvesApp>,
    /// C# `Screen` (the monitor this layer covers).
    pub(crate) screen: RefCell<Screen>,
    /// The picture (an `Rc` so a render can draw into it without holding the cell's borrow).
    pub(crate) surface: RefCell<Option<Rc<LayerSurface>>>,
    pub(crate) icons: RefCell<Rc<Vec<LayerIcon>>>,
    pub(crate) selected: RefCell<CiSet>,
    pub(crate) hover_name: RefCell<Option<String>>,
    pub(crate) focus_name: RefCell<Option<String>>,
    pub(crate) drop_name: RefCell<Option<String>>,
    /// Label measurements by (label, width, font size bits): size and line height.
    pub(crate) measured: RefCell<HashMap<MeasureKey, (SizeF, f32)>>,
    /// The part to draw at the next `render`, in client coordinates.
    pub(crate) dirty: Cell<Option<Rect>>,
    /// Input state (`desktop_layer_input`).
    pub(crate) input: LayerInputState,
}

/// The icons to redraw after the list changed: every icon that came, went, moved or was renamed (old and new).
/// Names compare case-insensitively; a duplicate name keeps its first entry (the C# threw on duplicates).
pub(crate) fn changed_icons(old: &[LayerIcon], new: &[LayerIcon]) -> Vec<LayerIcon> {
    let mut old_by: shelves_core::compat::CiMap<&LayerIcon> = shelves_core::compat::CiMap::new();
    for i in old {
        old_by.try_add(i.name.as_str(), i);
    }
    let mut now_by: shelves_core::compat::CiMap<&LayerIcon> = shelves_core::compat::CiMap::new();
    for i in new {
        now_by.try_add(i.name.as_str(), i);
    }
    let mut res = Vec::new();
    for (n, o) in old_by.iter() {
        match now_by.get(n) {
            None => res.push((*o).clone()),
            Some(i) if i.r#box != o.r#box || i.label != o.label => {
                res.push((*o).clone());
                res.push((*i).clone());
            }
            _ => {}
        }
    }
    for (n, i) in now_by.iter() {
        if !old_by.contains_key(n) {
            res.push((*i).clone());
        }
    }
    res
}

/// The icon's square in its box: centred across, centred in the icon area (Explorer's LVIR_ICON height) down.
pub(crate) fn icon_rect_in(r#box: Rect, px: i32, area_h: i32) -> Rect {
    Rect::new(r#box.x + (r#box.width - px) / 2, r#box.y + (area_h - px) / 2, px, px)
}

/// The label's rectangle from its measured size and line height: two lines at most, eight when expanded, centred
/// under the icon area.
pub(crate) fn label_rect_in(r#box: Rect, size: SizeF, line: f32, w: f32, s: f32, area_h: i32, expanded: bool) -> RectF {
    let h = if expanded { size.height.min(line * 8.0) } else { size.height.min(line * 2.0) };
    let tw = w.min(size.width + 2.0 * s);
    RectF::new(r#box.x as f32 + (r#box.width as f32 - tw) / 2.0, r#box.y as f32 + area_h as f32 + 1.0 * s, tw, h)
}

/// A screen rectangle (a drop cell or a grid slot) as the inset square drawn on a layer at `bounds`.
fn cell_rect(cr: Rect, bounds: Rect, s: f32) -> Rect {
    Rect::new(cr.x - bounds.x + (3.0 * s) as i32, cr.y - bounds.y, cr.width - (6.0 * s) as i32, cr.height - (4.0 * s) as i32)
}

/// `DrawRectangle(pen, x, y, w - 1, h - 1)`: the outline inside a rectangle.
fn outline(r: Rect) -> RectF {
    RectF::new(r.x as f32, r.y as f32, (r.width - 1) as f32, (r.height - 1) as f32)
}

impl DesktopLayer {
    /// C# `new DesktopLayer(app, screen)`: borderless layered tool window at the monitor's bounds, AllowDrop, typeTimer.
    pub fn new(app: &Rc<ShelvesApp>, screen: Screen) -> Rc<DesktopLayer> {
        let bounds = screen.bounds;
        let layer = Rc::new_cyclic(|me: &Weak<DesktopLayer>| DesktopLayer {
            me: me.clone(),
            // FormBorderStyle.None, ShowInTaskbar = false, WS_EX_TOOLWINDOW | WS_EX_LAYERED.
            base: ControlBase::new_form(me.clone(), CreateParams::desktop_tool()),
            app: Rc::downgrade(app),
            screen: RefCell::new(screen),
            surface: RefCell::new(None),
            icons: RefCell::new(Rc::new(Vec::new())),
            selected: RefCell::new(CiSet::new()),
            hover_name: RefCell::new(None),
            focus_name: RefCell::new(None),
            drop_name: RefCell::new(None),
            measured: RefCell::new(HashMap::new()),
            dirty: Cell::new(None),
            input: LayerInputState::new(),
        });
        layer.base.set_show_without_activation(true);
        layer.base.set_activate_on_press(true);
        // Owned, as a WinForms form with no taskbar button is: see forms::app::taskbar_owner.
        layer.base.set_owner(crate::forms::app::taskbar_owner());
        // StartPosition = Manual, Bounds = screen.Bounds.
        layer.base.set_bounds(bounds);
        let w = layer.me.clone();
        layer.input.type_timer.on_tick(move |_| {
            if let Some(l) = w.upgrade() {
                l.type_reset();
            }
        });
        // AllowDrop: the drop target is registered once the window exists (on_handle_created).
        layer
    }
    pub(crate) fn app(&self) -> Rc<ShelvesApp> {
        self.app.upgrade().expect("ShelvesApp alive")
    }
    /// C# `Screen`.
    pub fn screen(&self) -> Screen {
        self.screen.borrow().clone()
    }
    /// The monitor's bounds (screen coordinates).
    fn bounds(&self) -> Rect {
        self.screen.borrow().bounds
    }
    /// C# `S`: the window's DPI scale.
    pub(crate) fn s(&self) -> f32 {
        self.base.scale()
    }
    /// The monitor moved or changed size.
    pub fn set_screen(&self, s: Screen) {
        *self.screen.borrow_mut() = s;
        let old = self.surface.replace(None);
        drop(old);
        self.render_all();
    }

    // ---- Z-order: right above the desktop, below the shelves -------------------------------------------------------

    /// Right above Progman (below the shelves), without activating.
    pub fn place_above_desktop(&self) {
        if !self.base.is_handle_created() {
            return;
        }
        let h = self.base.handle();
        let after = self.above_desktop();
        if after == h {
            return;
        }
        Native::set_window_pos(h, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    /// The window to insert after so this one lands directly above Progman.
    pub(crate) fn above_desktop(&self) -> HWND {
        let progman = Native::find_window("Progman");
        if progman.is_invalid() {
            return HWND_BOTTOM;
        }
        // Zero (none above Progman) is HWND_TOP, as in the C#.
        Native::get_window(progman, 3 /* GW_HWNDPREV */)
    }

    // ---- Icons -----------------------------------------------------------------------------------------------------

    /// C# `Icons`.
    pub fn icons(&self) -> Rc<Vec<LayerIcon>> {
        self.icons.borrow().clone()
    }
    /// The icons on this monitor, from the app's last read of Explorer's list. Redraws what changed. (C# threw on
    /// duplicate names; keep the first.)
    pub fn set_icons(&self, list: Vec<LayerIcon>) {
        let old = self.icons();
        let names = ci_set(list.iter().map(|i| i.name.as_str()));
        {
            let mut sel = self.selected.borrow_mut();
            let gone: Vec<String> = sel.keys().filter(|n| !names.contains_key(n)).map(String::from).collect();
            for n in gone {
                sel.remove(&n);
            }
        }
        // Redraw only where an icon came, went, moved or was renamed.
        let changed = changed_icons(&old, &list);
        *self.icons.borrow_mut() = Rc::new(list);
        for i in &changed {
            self.invalidate_icon(Some(i));
        }
        self.render();
    }
    /// The icon whose hit box holds a client point (the last drawn wins).
    pub(crate) fn icon_at(&self, client: Point) -> Option<LayerIcon> {
        // Last drawn is on top.
        let icons = self.icons();
        icons.iter().rev().find(|i| self.hit_box(i).contains(client)).cloned()
    }
    /// The part of an icon's box that takes clicks: its icon and its label as drawn, like Explorer's.
    pub(crate) fn hit_box(&self, i: &LayerIcon) -> Rect {
        let lr = self.label_rect(i, self.expanded(i));
        let ir = self.icon_rect(i);
        let s = self.s();
        Rect::union(Rect::new(i.r#box.x, ir.y - (2.0 * s) as i32, i.r#box.width, ir.height + (4.0 * s) as i32), lr.round())
    }
    /// The selected icons' names, in drawing order.
    pub fn selected_names(&self) -> Vec<String> {
        let icons = self.icons();
        let sel = self.selected.borrow();
        icons.iter().filter(|i| sel.contains_key(&i.name)).map(|i| i.name.clone()).collect()
    }
    pub fn clear_selection(&self) {
        let names: Vec<String> = {
            let sel = self.selected.borrow();
            if sel.is_empty() {
                return;
            }
            sel.keys().map(String::from).collect()
        };
        for n in &names {
            self.invalidate_name(Some(n));
        }
        self.selected.borrow_mut().clear();
        self.render();
    }

    // ---- Drawing ---------------------------------------------------------------------------------------------------

    /// Explorer's icon size (from the app).
    pub(crate) fn icon_px(&self) -> i32 {
        self.app().desktop_icon_px()
    }
    /// The icon's square inside its box.
    pub(crate) fn icon_rect(&self, i: &LayerIcon) -> Rect {
        let app = self.app();
        icon_rect_in(i.r#box, app.desktop_icon_px(), app.icon_area_height())
    }
    /// Segoe UI 12 px x scale.
    pub(crate) fn label_font(&self) -> Font {
        Font::new("Segoe UI", 12.0 * self.s(), FontStyle::REGULAR)
    }
    /// The selected icon with focus shows its whole name, as on the desktop; the others two lines at most.
    pub(crate) fn expanded(&self, i: &LayerIcon) -> bool {
        let sel = self.selected.borrow();
        if !sel.contains_key(&i.name) || sel.len() != 1 {
            return false;
        }
        match self.focus_name.borrow().as_deref() {
            None => true,
            Some(f) => eq_ignore_case(f, &i.name),
        }
    }
    /// The label's rectangle (GDI+ measured, cached).
    pub(crate) fn label_rect(&self, i: &LayerIcon, expanded: bool) -> RectF {
        let s = self.s();
        let w = i.r#box.width as f32 - 4.0 * s;
        let key = (i.label.clone(), w as i32, s.to_bits());
        let cached = self.measured.borrow().get(&key).copied();
        let (size, line) = match cached {
            Some(m) => m,
            None => {
                let f = self.label_font();
                let sf = DesktopLayer::label_format();
                let m = with_measure_graphics(|g| (g.measure_string(&i.label, &f, (w as i32) as f32, Some(&sf)), f.get_height()));
                self.measured.borrow_mut().insert(key, m);
                m
            }
        };
        label_rect_in(i.r#box, size, line, w, s, self.app().icon_area_height(), expanded)
    }
    /// Centred, ellipsis trimming, RTL when Arabic.
    pub(crate) fn label_format() -> StringFormat {
        let sf = StringFormat::new();
        sf.set_alignment(StringAlignment::Center).set_line_alignment(StringAlignment::Near).set_trimming(StringTrimming::EllipsisCharacter);
        if L::ar() {
            sf.set_format_flags(sf.format_flags() | StringFormatFlags::DIRECTION_RIGHT_TO_LEFT);
        }
        sf
    }
    /// Everything that shows for an icon (its highlight, icon and label), for redrawing just it.
    pub(crate) fn drawn_area(&self, i: &LayerIcon) -> Rect {
        let s = self.s();
        let r = Rect::union(i.r#box, self.label_rect(i, true).ceiling());
        r.inflate((4.0 * s) as i32, (4.0 * s) as i32)
    }
    /// Adds an icon's drawn area to the dirty rectangle.
    pub(crate) fn invalidate_icon(&self, i: Option<&LayerIcon>) {
        let Some(i) = i else { return };
        let r = self.drawn_area(i);
        self.invalidate_rect(r);
    }
    /// Invalidates the icon with that name, if any.
    pub(crate) fn invalidate_name(&self, name: Option<&str>) {
        let Some(name) = name else { return };
        let icons = self.icons();
        let found = icons.iter().find(|i| eq_ignore_case(&i.name, name));
        self.invalidate_icon(found);
    }
    /// Redraws screen rectangles that fall on this monitor (the drop preview's cells).
    pub fn redraw_screen_rects(&self, screen_rects: &[Rect]) {
        let b = self.bounds();
        let mut any = false;
        for r in screen_rects {
            if !r.intersects_with(b) {
                continue;
            }
            self.invalidate_rect(Rect::new(r.x - b.x, r.y - b.y, r.width, r.height).inflate(2, 2));
            any = true;
        }
        if any {
            self.render();
        }
    }
    /// Adds a client rectangle to the dirty rectangle.
    pub(crate) fn invalidate_rect(&self, r: Rect) {
        self.dirty.set(Some(match self.dirty.get() {
            Some(d) => Rect::union(d, r),
            None => r,
        }));
    }
    /// Redraws everything.
    pub fn render_all(&self) {
        let b = self.bounds();
        self.dirty.set(Some(Rect::new(0, 0, b.width, b.height)));
        self.render();
    }
    /// Draws the changed part of the picture and shows it.
    pub(crate) fn render(&self) {
        if !self.base.is_handle_created() {
            return;
        }
        let Some(mut area) = self.dirty.take() else { return };
        let b = self.bounds();
        let current = self.surface.borrow().clone();
        let surface = match current {
            Some(s) if s.width() == b.width && s.height() == b.height => s,
            _ => {
                let old = self.surface.replace(None);
                drop(old);
                let s = Rc::new(LayerSurface::new(b.width, b.height));
                *self.surface.borrow_mut() = Some(s.clone());
                area = Rect::new(0, 0, b.width, b.height);
                s
            }
        };
        area = Rect::intersect(area, Rect::new(0, 0, b.width, b.height));
        if area.width <= 0 || area.height <= 0 {
            return;
        }
        {
            let mut g = Graphics::from_image(surface.bitmap());
            g.set_clip_rect(area);
            g.set_compositing_mode(CompositingMode::SourceCopy);
            // Faintly drawn everywhere (alpha 1 of 255, invisible): a layered window takes clicks only where it draws.
            g.fill_rect(&SolidBrush::new(Color::from_argb(1, 0, 0, 0)), area);
            g.set_compositing_mode(CompositingMode::SourceOver);
            self.paint_icons(&mut g, area);
        }
        surface.push(self.base.handle(), b.location(), Some(area));
    }
    /// Draws the icons, labels, selection, cut fading, drop target, grid slots and drop cells in `area`.
    pub(crate) fn paint_icons(&self, g: &mut Graphics, area: Rect) {
        let icons = self.icons();
        let hover = self.hover_name.borrow().clone();
        self.paint_list(g, area, &icons, hover.as_deref());
    }
    /// `paint_icons` for a given list of icons and hovered name (C# `GhostOf` swapped `icons` and `hoverName` around
    /// its call; here they are passed instead).
    fn paint_list(&self, g: &mut Graphics, area: Rect, icons: &[LayerIcon], hover: Option<&str>) {
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.set_interpolation_mode(InterpolationMode::HighQualityBicubic);
        g.set_text_rendering_hint(TextRenderingHint::AntiAliasGridFit);
        let app = self.app();
        let s = self.s();
        let px = app.desktop_icon_px();
        let font = self.label_font();
        let sf = DesktopLayer::label_format();
        let white = SolidBrush::new(Color::WHITE);
        let shadow_hard = SolidBrush::new(Color::from_argb(190, 0, 0, 0));
        let shadow_soft = SolidBrush::new(Color::from_argb(80, 0, 0, 0));
        let shadows = app.label_shadows.get();
        let link = app.link_overlay(px);
        let cut = app.cut_names();
        let b = self.bounds();

        // Where the dragged icons would land if dropped now.
        let drop_cells = app.drop_cells();
        if !drop_cells.is_empty() {
            let cell_fill = SolidBrush::new(Color::from_argb(50, 255, 255, 255));
            let cell_pen = Pen::new(Color::from_argb(150, 255, 255, 255), 1.0);
            for cr in &drop_cells {
                let r = cell_rect(*cr, b, s);
                if !r.intersects_with(area) {
                    continue;
                }
                g.fill_rect(&cell_fill, r);
                g.draw_rectangle(&cell_pen, outline(r));
            }
        }

        if app.grid_slots_shown() {
            let smoothing = g.smoothing_mode();
            g.set_smoothing_mode(SmoothingMode::None); // crisp 1 px square outlines
            // Faint outlines of the grid's cells, under the icons.
            let slot_pen = Pen::new(Color::from_argb(55, 255, 255, 255), 1.0);
            let slot_fill = SolidBrush::new(Color::from_argb(14, 255, 255, 255));
            let screen = self.screen();
            for sr in app.grid_slots(&screen) {
                let r = cell_rect(sr, b, s);
                if !r.intersects_with(area) {
                    continue;
                }
                g.fill_rect(&slot_fill, r);
                g.draw_rectangle(&slot_pen, outline(r));
            }
            g.set_smoothing_mode(smoothing);
        }

        let focus = self.focus_name.borrow().clone();
        let drop_name = self.drop_name.borrow().clone();
        let renaming = self.input.renaming_name.borrow().clone();
        let focus_shown = self.input.focus_shown.get();
        let is = |a: &Option<String>, name: &str| a.as_deref().is_some_and(|x| eq_ignore_case(x, name));
        for it in icons {
            if !self.drawn_area(it).intersects_with(area) {
                continue;
            }
            let sel = self.selected.borrow().contains_key(&it.name);
            let over = hover.is_some_and(|h| eq_ignore_case(h, &it.name));
            let drop = is(&drop_name, &it.name);
            let expanded = self.expanded(it);
            let lr = self.label_rect(it, expanded);
            let ir = icon_rect_in(it.r#box, px, app.icon_area_height());
            if sel || over || drop {
                // Windows' desktop highlight: a light wash, stronger and outlined when selected.
                let hl = Rect::new(it.r#box.x, it.r#box.y, it.r#box.width, (lr.bottom() - it.r#box.y as f32 + 3.0 * s).ceil() as i32);
                let fill = if sel {
                    if over { 110 } else { 90 }
                } else if drop {
                    90
                } else {
                    45
                };
                g.fill_rect(&SolidBrush::new(Color::from_argb(fill, 200, 225, 255)), hl);
                if sel || drop {
                    let pen = Pen::new(Color::from_argb(140, 225, 240, 255), 1.0);
                    g.draw_rectangle(&pen, outline(hl));
                }
            }
            if is(&focus, &it.name) && !sel && focus_shown {
                let pen = Pen::new(Color::from_argb(160, 255, 255, 255), 1.0);
                pen.set_dash_style(DashStyle::Dot);
                let h = (lr.bottom() - it.r#box.y as f32 + 2.0 * s) as i32;
                g.draw_rectangle(&pen, RectF::new(it.r#box.x as f32, it.r#box.y as f32, (it.r#box.width - 1) as f32, h as f32));
            }

            let icon = IconCache::get(&it.name, px);
            let faded = cut.contains_key(&it.name);
            if let Some(icon) = icon {
                let (iw, ih) = (icon.width() as f32, icon.height() as f32);
                let k = (px as f32 / iw).min(px as f32 / ih);
                let dr = RectF::new(ir.x as f32 + (px as f32 - iw * k) / 2.0, ir.y as f32 + (px as f32 - ih * k) / 2.0, iw * k, ih * k);
                if faded {
                    DesktopLayer::draw_faded(g, &icon, dr);
                } else {
                    g.draw_image(&icon, dr);
                }
            }
            if let Some(link) = &link
                && ShellOps::is_link(&it.name)
            {
                g.draw_image(link, ir.to_rectf());
            }

            if is(&renaming, &it.name) {
                continue;
            }
            if shadows {
                g.draw_string(&it.label, &font, &shadow_soft, RectF::new(lr.x + 1.0, lr.y + 2.0, lr.width, lr.height), Some(&sf));
                g.draw_string(&it.label, &font, &shadow_soft, RectF::new(lr.x + 2.0, lr.y + 1.0, lr.width, lr.height), Some(&sf));
                g.draw_string(&it.label, &font, &shadow_hard, RectF::new(lr.x + 1.0, lr.y + 1.0, lr.width, lr.height), Some(&sf));
            }
            g.draw_string(&it.label, &font, &white, lr, Some(&sf));
        }

        if let Some(mr) = self.input.marquee.get()
            && mr.intersects_with(area)
        {
            let mb = SolidBrush::new(Color::from_argb(70, 0, 120, 215));
            let mp = Pen::new(Color::from_argb(200, 0, 120, 215), 1.0);
            g.fill_rect(&mb, mr);
            g.draw_rectangle(&mp, outline(mr));
        }
        if let Some(nb) = self.input.new_shelf_box.get()
            && nb.width > 4
            && nb.height > 4
            && nb.intersects_with(area)
        {
            let t = app.theme.get();
            let fill = SolidBrush::new(Color::with_alpha(60, t.accent()));
            let pen = Pen::new(Color::with_alpha(220, t.accent()), 2.0 * s);
            pen.set_dash_style(DashStyle::Dash);
            let path =
                Art::round_rect(RectF::new((nb.x + 1) as f32, (nb.y + 1) as f32, (nb.width - 2) as f32, (nb.height - 2) as f32), 8.0 * s);
            g.fill_path(&fill, &path);
            g.draw_path(&pen, &path);
        }
    }
    /// The picture that follows the mouse while icons are dragged: each dragged icon on this monitor with its label,
    /// faded, laid out as they sit now, with the press point as the spot under the mouse.
    pub(crate) fn ghost_of(&self, names: &[String], press_screen: Point) -> Option<Rc<DragGhost>> {
        let set = ci_set(names.iter().map(String::as_str));
        let icons = self.icons();
        let list: Vec<LayerIcon> = icons.iter().filter(|i| set.contains_key(&i.name)).cloned().collect();
        if list.is_empty() {
            return None;
        }
        let mut bounds = list.iter().map(|i| self.drawn_area(i)).reduce(Rect::union)?;
        let b = self.bounds();
        bounds = Rect::intersect(bounds, Rect::new(0, 0, b.width, b.height));
        if bounds.width <= 0 || bounds.height <= 0 {
            return None;
        }
        let bmp = Bitmap::with_format(bounds.width, bounds.height, PixelFormat::Format32bppPArgb);
        {
            let layer = Bitmap::with_format(bounds.width, bounds.height, PixelFormat::Format32bppPArgb);
            {
                let mut g = Graphics::from_image(&layer);
                g.translate_transform(-bounds.x as f32, -bounds.y as f32);
                self.paint_list(&mut g, Rect::new(bounds.x, bounds.y, bounds.width, bounds.height), &list, None);
            }
            let mut g2 = Graphics::from_image(&bmp);
            let ia = ImageAttributes::faded(0.75);
            let whole = RectF::new(0.0, 0.0, bounds.width as f32, bounds.height as f32);
            g2.draw_image_src(&layer, whole, whole, Some(&ia));
        }
        let press = self.to_client(press_screen);
        Some(DragGhost::from_picture(bmp, Point::new(press.x - bounds.x, press.y - bounds.y)))
    }
    /// An icon at half opacity (cut icons).
    pub(crate) fn draw_faded(g: &mut Graphics, icon: &Bitmap, dr: RectF) {
        let ia = ImageAttributes::faded(0.5);
        let src = RectF::new(0.0, 0.0, icon.width() as f32, icon.height() as f32);
        g.draw_image_src(icon, dr.round().to_rectf(), src, Some(&ia));
    }
}

impl Control for DesktopLayer {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn only_closed_by_app(&self) -> bool {
        true
    }
    /// C# `OnHandleCreated`: no Windows frame, clipboard listener, drop target, first render, z-order.
    fn on_handle_created(&self) {
        let h = self.base.handle();
        // AllowDrop (WinForms registers the drop target in its own OnHandleCreated, before ours).
        if let Some(rc) = self.me.upgrade() {
            let target: Weak<dyn DropTarget> = Rc::downgrade(&rc) as Weak<dyn DropTarget>;
            if let Err(e) = crate::forms::dragdrop::register(h, target) {
                Log::error_debug(&e);
            }
        }
        // DWMWA_NCRENDERING_POLICY = DWMNCRP_DISABLED: no frame or shadow from DWM.
        Native::dwm_set_int(h, 2, 1);
        self.place_above_desktop();
        self.render_all();
        crate::forms::clipboard::add_listener(h);
    }
    /// C# `Dispose`: timers stop, drop target revoked, surface freed.
    fn on_handle_destroyed(&self) {
        let h = self.base.handle();
        crate::forms::dragdrop::revoke(h);
        crate::forms::clipboard::remove_listener(h);
        self.input.type_timer.stop();
        // The C# ran Dispose after Close, when a render was a no-op. Here the handle still exists (WM_DESTROY), and
        // `end_ghost` can render every layer (set_moving_icons): end it first, so no new surface is made after the
        // old one is freed. With the app already gone it only closes the ghost.
        self.end_ghost();
        let old = self.surface.replace(None);
        drop(old);
        self.dirty.set(None);
    }
    /// WM_WINDOWPOSCHANGING (stay right above the desktop), WM_CLIPBOARDUPDATE (`app.clipboard_changed`),
    /// WM_DPICHANGED (keep bounds, reload icons), and the shell menu messages (`ShellOps::handle_menu_message`).
    fn wnd_proc(&self, m: &mut Message) -> bool {
        if m.msg == WM_WINDOWPOSCHANGING {
            if m.lparam.0 != 0 {
                // Keep the monitor's bounds, and never come forward over other windows when clicked.
                let b = self.bounds();
                let wp = unsafe { &mut *(m.lparam.0 as *mut WINDOWPOS) };
                wp.x = b.x;
                wp.y = b.y;
                wp.cx = b.width;
                wp.cy = b.height;
                if wp.flags.0 & SWP_NOZORDER == 0 {
                    let after = self.above_desktop();
                    if after == m.hwnd {
                        wp.flags |= SET_WINDOW_POS_FLAGS(SWP_NOZORDER);
                    } else {
                        wp.hwndInsertAfter = after;
                    }
                }
            }
        } else if m.msg == WM_CLIPBOARDUPDATE {
            if let Some(app) = self.app.upgrade() {
                app.clipboard_changed();
            }
        } else if m.msg == WM_DPICHANGED {
            IconCache::forget(None);
            if let Some(app) = self.app.upgrade() {
                app.reload_layers(false);
            }
            m.result = LRESULT(0);
            return true;
        }
        ShellOps::handle_menu_message(m)
    }
    fn on_mouse_move(&self, e: &MouseEventArgs) {
        self.mouse_move(e);
    }
    fn on_mouse_leave(&self) {
        self.mouse_leave();
    }
    fn on_mouse_down(&self, e: &MouseEventArgs) {
        self.mouse_down(e);
    }
    fn on_mouse_up(&self, e: &MouseEventArgs) {
        self.mouse_up(e);
    }
    fn on_mouse_double_click(&self, e: &MouseEventArgs) {
        self.mouse_double_click(e);
    }
    fn on_key_down(&self, e: &KeyEventArgs) {
        self.key_down(e);
    }
    fn on_key_press(&self, e: &KeyPressEventArgs) {
        self.key_press(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon(name: &str, x: i32, label: &str) -> LayerIcon {
        LayerIcon { name: name.into(), index: 0, pos: Pt::new(x, 0), label: label.into(), r#box: Rect::new(x, 0, 75, 90) }
    }

    #[test]
    fn only_changed_icons_are_redrawn() {
        let old = vec![icon("a", 0, "A"), icon("b", 100, "B"), icon("c", 200, "C")];
        // a unchanged (other case), b moved, c gone, d new.
        let new = vec![icon("A", 0, "A"), icon("b", 150, "B"), icon("d", 300, "D")];
        let ch = changed_icons(&old, &new);
        let names: Vec<(String, i32)> = ch.iter().map(|i| (i.name.clone(), i.r#box.x)).collect();
        assert_eq!(names, vec![("b".into(), 100), ("b".into(), 150), ("c".into(), 200), ("d".into(), 300)]);
        // A renamed label counts too.
        let ch = changed_icons(&[icon("a", 0, "A")], &[icon("a", 0, "A2")]);
        assert_eq!(ch.len(), 2);
        // Duplicate names keep the first entry instead of failing.
        assert!(changed_icons(&[icon("a", 0, "A"), icon("a", 5, "A")], &[icon("a", 0, "A")]).is_empty());
    }

    #[test]
    fn icon_rect_centres_in_the_icon_area() {
        assert_eq!(icon_rect_in(Rect::new(10, 20, 75, 90), 48, 57), Rect::new(10 + 13, 20 + 4, 48, 48));
        assert_eq!(icon_rect_in(Rect::new(0, 0, 76, 90), 32, 57), Rect::new(22, 12, 32, 32));
    }

    #[test]
    fn labels_show_two_lines_or_eight_when_expanded() {
        let b = Rect::new(0, 0, 75, 90);
        let size = SizeF::new(60.0, 64.0);
        let r = label_rect_in(b, size, 16.0, 71.0, 1.0, 57, false);
        assert_eq!(r, RectF::new((75.0 - 62.0) / 2.0, 58.0, 62.0, 32.0));
        let r = label_rect_in(b, size, 16.0, 71.0, 1.0, 57, true);
        assert_eq!(r.height, 64.0);
        // A wide label is held to the box width less the margins.
        let r = label_rect_in(b, SizeF::new(200.0, 16.0), 16.0, 71.0, 1.0, 57, false);
        assert_eq!(r.width, 71.0);
    }

    #[test]
    fn cells_are_inset_on_the_layer() {
        assert_eq!(cell_rect(Rect::new(1930, 5, 75, 90), Rect::new(1920, 0, 1920, 1080), 1.5), Rect::new(14, 5, 66, 84));
        assert_eq!(outline(Rect::new(1, 2, 10, 20)), RectF::new(1.0, 2.0, 9.0, 19.0));
    }

    #[test]
    fn label_measurement_wraps_long_names() {
        crate::gfx::startup();
        let f = Font::new("Segoe UI", 12.0, FontStyle::REGULAR);
        let sf = DesktopLayer::label_format();
        let (one, many) = with_measure_graphics(|g| {
            (g.measure_string("x", &f, 71.0, Some(&sf)), g.measure_string("a rather long file name that wraps", &f, 71.0, Some(&sf)))
        });
        assert!(many.height > one.height);
        assert!(many.width <= 71.0 + 0.5);
    }
}
