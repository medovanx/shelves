//! `ThemedCombo` and its popup list `ThemedList` (the C# `BorderRenderer` is the list's own 1 px
//! Border-coloured frame here, since `forms::PopupHost` has no ToolStrip renderer).

use crate::forms::{Control, ControlBase, Cursor, Event, KeyEventArgs, Keys, MouseButtons, MouseEventArgs, PaintEventArgs, PopupHost};
use crate::gfx::{Color, Font, FontStyle, Pen, Point, Rect, RectF, Size, SmoothingMode, SolidBrush, TextFormatFlags, TextRenderer};
use crate::ui::styling::art::Art;
use crate::ui::styling::theme::Theme;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// At most this many rows show in the list; more scroll.
const MAX_ROWS: i32 = 10;

/// Row height of the list: 30 logical px at a DPI (C# `(int)(30 * DeviceDpi / 96f)`).
fn row_height(dpi: u32) -> i32 {
    (30.0 * dpi as f32 / 96.0) as i32
}

/// The text flags of the combo's and the list's item text.
fn item_flags(rtl: bool) -> TextFormatFlags {
    let dir = if rtl { TextFormatFlags(TextFormatFlags::RIGHT.0 | TextFormatFlags::RIGHT_TO_LEFT.0) } else { TextFormatFlags::LEFT };
    TextFormatFlags(TextFormatFlags::VERTICAL_CENTER.0 | TextFormatFlags::END_ELLIPSIS.0 | TextFormatFlags::SINGLE_LINE.0 | dir.0)
}

/// The first row shown so `selected` is visible: on the last visible row once it is past the first page (C#
/// `Math.Clamp(selected - VisibleRows + 1, 0, Math.Max(0, count - VisibleRows))`).
fn first_row_for(selected: i32, visible: i32, count: i32) -> i32 {
    (selected - visible + 1).clamp(0, (count - visible).max(0))
}

/// The row under client y (C# `top + (y - 1) / RowH`, truncating toward zero), or -1 outside the items.
fn row_at(top: i32, y: i32, row_h: i32, count: i32) -> i32 {
    let i = top + (y - 1) / row_h.max(1);
    if i >= 0 && i < count { i } else { -1 }
}

/// Dropdown drawn in the app theme, with its own themed list popup (the stock ComboBox ignores colours).
pub struct ThemedCombo {
    pub(crate) me: Weak<ThemedCombo>,
    pub(crate) base: ControlBase,
    pub(crate) items: RefCell<Vec<String>>,
    pub(crate) theme: Cell<Theme>,
    pub(crate) selected: Cell<i32>,
    pub(crate) hover: Cell<bool>,
    pub(crate) open: Cell<bool>,
    pub(crate) popup: RefCell<Option<Rc<PopupHost>>>,
    /// C# `SelectedIndexChanged`.
    pub selected_index_changed: Event<()>,
}

impl ThemedCombo {
    /// 220 x 30, hand cursor, selectable, tab stop.
    pub fn new() -> Rc<ThemedCombo> {
        let c = Rc::new_cyclic(|me: &Weak<ThemedCombo>| ThemedCombo {
            me: me.clone(),
            base: ControlBase::new(me.clone()),
            items: RefCell::new(Vec::new()),
            theme: Cell::new(Theme::current()),
            selected: Cell::new(-1),
            hover: Cell::new(false),
            open: Cell::new(false),
            popup: RefCell::new(None),
            selected_index_changed: Event::new(),
        });
        c.base.set_resize_redraw(true);
        c.base.set_selectable(true);
        c.base.set_size(Size::new(220, 30));
        c.base.set_cursor(Cursor::Hand);
        c.base.set_tab_stop(true);
        c
    }
    pub fn set_items(&self, items: Vec<String>) {
        *self.items.borrow_mut() = items;
        self.base.invalidate();
    }
    pub fn set_theme(&self, t: Theme) {
        self.theme.set(t);
    }
    pub fn selected_index(&self) -> i32 {
        self.selected.get()
    }
    /// Ignores values below -1, past the items, or unchanged; repaints and raises `selected_index_changed`.
    pub fn set_selected_index(&self, i: i32) {
        let count = self.items.borrow().len() as i32;
        if i < -1 || i >= count || i == self.selected.get() {
            return;
        }
        self.selected.set(i);
        self.base.invalidate();
        self.selected_index_changed.fire();
    }
    /// C# `popup?.Close()` (the popup is cloned out first: closing raises `closed`, which takes it from the cell).
    fn close_popup(&self) {
        let popup = self.popup.borrow().clone();
        if let Some(p) = popup {
            p.close();
        }
    }
    /// Opens the list popup under the control (`PopupHost`, up to 10 rows of 30 logical px).
    pub(crate) fn open_list(&self) {
        let count = self.items.borrow().len() as i32;
        if self.open.get() || count == 0 {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        let theme = self.theme.get();
        let list = ThemedList::new(&me);
        list.theme.set(theme);
        list.base.set_right_to_left(Some(self.base.right_to_left()));
        list.base.set_font(Some(self.base.font_spec()));
        let row_h = row_height(self.base.device_dpi());
        let visible = count.min(MAX_ROWS);
        let size = Size::new(self.base.width(), row_h * visible + 2);
        list.base.set_size(size);
        let popup = PopupHost::new();
        popup.base().set_back_color(Some(theme.surface()));
        let weak = self.me.clone();
        popup.closed.add(move |_| {
            let Some(c) = weak.upgrade() else { return };
            c.open.set(false);
            c.base.invalidate();
            // The C# disposed the dropdown later (WinForms' menu filter still touched it after Closed); the popup is
            // already destroyed here, and the last reference goes once this call has unwound.
            let closing = c.popup.borrow_mut().take();
            if let Some(closing) = closing
                && c.base.is_handle_created()
            {
                crate::forms::invoke(move || drop(closing));
            }
        });
        *self.popup.borrow_mut() = Some(popup.clone());
        self.open.set(true);
        self.base.invalidate();
        // C# `popup.Show(this, new Point(0, Height + 2))`: flips above the control when there is no room below.
        let below = self.base.point_to_screen(Point::new(0, self.base.height() + 2));
        let top = self.base.point_to_screen(Point::new(0, 0)).y;
        let content: Rc<dyn Control> = list.clone();
        popup.show(self.base.handle(), &content, Rect::new(below.x, below.y, size.width, size.height), Some(top));
        list.base.focus();
    }
    /// The list picked a row: select it, close the popup, focus back here.
    pub(crate) fn pick(&self, index: i32) {
        self.set_selected_index(index);
        self.close_popup();
        self.base.focus();
    }
}

impl Control for ThemedCombo {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_mouse_enter(&self) {
        self.hover.set(true);
        self.base.invalidate();
    }
    fn on_mouse_leave(&self) {
        self.hover.set(false);
        self.base.invalidate();
    }
    fn on_got_focus(&self) {
        self.base.invalidate();
    }
    fn on_lost_focus(&self) {
        self.base.invalidate();
    }
    fn on_enabled_changed(&self) {
        self.base.invalidate();
    }
    fn on_mouse_down(&self, e: &MouseEventArgs) {
        self.base.focus();
        if e.button == MouseButtons::LEFT && !self.items.borrow().is_empty() {
            self.open_list();
        }
    }
    /// Up/Down are input keys (not dialog navigation).
    fn is_input_key(&self, k: Keys) -> bool {
        matches!(k.key_code(), Keys::Up | Keys::Down)
    }
    fn on_key_down(&self, e: &KeyEventArgs) {
        let k = e.key_code();
        let count = self.items.borrow().len() as i32;
        if k == Keys::Down && e.alt() || matches!(k, Keys::F4 | Keys::Space | Keys::Enter) {
            self.open_list();
        } else if k == Keys::Down {
            self.set_selected_index((count - 1).min(self.selected.get() + 1));
        } else if k == Keys::Up {
            self.set_selected_index(0.max(self.selected.get() - 1));
        }
    }
    fn on_mouse_wheel(&self, e: &MouseEventArgs) {
        let count = self.items.borrow().len() as i32;
        if !self.base.focused() || count == 0 {
            return;
        }
        let step = if e.delta > 0 { -1 } else { 1 };
        self.set_selected_index((self.selected.get() + step).clamp(0, count - 1));
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        g.clear(self.base.backdrop(t.surface()));
        let s = self.base.scale();
        let rtl = self.base.right_to_left();
        let (w, h) = (self.base.width(), self.base.height());
        let enabled = self.base.enabled();
        let focused = self.base.focused();
        let open = self.open.get();
        let frame = RectF::new(0.5, 0.5, (w - 1) as f32, (h - 1) as f32);
        let p = Art::round_rect(frame, 6.0 * s);
        let fill = if self.hover.get() && enabled {
            if t.dark { Color::from_rgb(60, 64, 64) } else { Color::from_rgb(238, 241, 240) }
        } else {
            t.input()
        };
        g.fill_path(&SolidBrush::new(fill), &p);
        let pen = if open || focused { Pen::new(t.accent(), 1.4 * s) } else { Pen::new(t.border(), 1.0) };
        g.draw_path(&pen, &p);

        let fg = if enabled { t.text() } else { t.dim() };
        let chev_w = (28.0 * s) as i32;
        let pad = (10.0 * s) as i32;
        let chev = Rect::new(if rtl { 0 } else { w - chev_w }, 0, chev_w, h);
        // C# `new Font(Art.IconFontName, 8f)`: 8 pt (at the window's DPI here).
        let f = Font::from_points(Art::icon_font_name(), 8.0, FontStyle::REGULAR, self.base.device_dpi());
        let centre = TextFormatFlags(TextFormatFlags::HORIZONTAL_CENTER.0 | TextFormatFlags::VERTICAL_CENTER.0);
        TextRenderer::draw_text_on(g, "\u{E70D}", &f, chev, t.dim(), None, centre);
        let sel = self.selected.get();
        let text = if sel >= 0 { self.items.borrow().get(sel as usize).cloned() } else { None };
        if let Some(text) = text {
            let tr = if rtl { Rect::new(chev_w, 0, w - chev_w - pad, h) } else { Rect::new(pad, 0, w - chev_w - pad, h) };
            let font = self.base.font();
            TextRenderer::draw_text_on(g, &text, &font, tr, fg, None, item_flags(rtl));
        }
    }
}

/// The list shown inside the popup.
pub struct ThemedList {
    pub(crate) base: ControlBase,
    pub(crate) owner: Weak<ThemedCombo>,
    pub(crate) theme: Cell<Theme>,
    pub(crate) hover: Cell<i32>,
    pub(crate) top: Cell<i32>,
}

impl ThemedList {
    pub fn new(owner: &Rc<ThemedCombo>) -> Rc<ThemedList> {
        Rc::new_cyclic(|me: &Weak<ThemedList>| ThemedList {
            base: ControlBase::new(me.clone()),
            owner: Rc::downgrade(owner),
            theme: Cell::new(Theme::current()),
            hover: Cell::new(-1),
            top: Cell::new(0),
        })
    }
    /// Row height: 30 logical px.
    pub(crate) fn row_h(&self) -> i32 {
        (30.0 * self.base.device_dpi() as f32 / 96.0) as i32
    }
    pub(crate) fn visible_rows(&self) -> i32 {
        ((self.base.height() - 2) / self.row_h().max(1)).max(1)
    }
    /// The row at a client point (C# truncation toward zero), or -1.
    pub(crate) fn index_at(&self, p: Point) -> i32 {
        row_at(self.top.get(), p.y, self.row_h(), self.count())
    }
    fn count(&self) -> i32 {
        self.owner.upgrade().map(|o| o.items.borrow().len() as i32).unwrap_or(0)
    }
    /// The furthest first row (the last page).
    fn max_top(&self) -> i32 {
        (self.count() - self.visible_rows()).max(0)
    }
}

impl Control for ThemedList {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    /// C# `OnCreateControl`: hover = the selection; scroll so it shows (on the last visible row past the first page).
    fn on_handle_created(&self) {
        let Some(owner) = self.owner.upgrade() else { return };
        let sel = owner.selected.get();
        self.hover.set(sel);
        self.top.set(first_row_for(sel, self.visible_rows(), self.count()));
    }
    fn on_mouse_move(&self, e: &MouseEventArgs) {
        let i = self.index_at(e.location());
        if i != self.hover.get() {
            self.hover.set(i);
            self.base.invalidate();
        }
    }
    fn on_mouse_click(&self, e: &MouseEventArgs) {
        let i = self.index_at(e.location());
        if i >= 0
            && let Some(owner) = self.owner.upgrade()
        {
            owner.pick(i);
        }
    }
    fn on_mouse_wheel(&self, e: &MouseEventArgs) {
        let step = if e.delta > 0 { -1 } else { 1 };
        self.top.set((self.top.get() + step).clamp(0, self.max_top()));
        self.base.invalidate();
    }
    /// Up/Down/Enter are input keys; Esc closes the popup (the C# dropdown did that).
    fn is_input_key(&self, k: Keys) -> bool {
        matches!(k.key_code(), Keys::Up | Keys::Down | Keys::Enter | Keys::Escape)
    }
    fn on_key_down(&self, e: &KeyEventArgs) {
        let count = self.count();
        let k = e.key_code();
        if k == Keys::Down {
            self.hover.set((count - 1).min(self.hover.get() + 1));
        } else if k == Keys::Up {
            self.hover.set(0.max(self.hover.get() - 1));
        } else if k == Keys::Enter && self.hover.get() >= 0 {
            if let Some(owner) = self.owner.upgrade() {
                owner.pick(self.hover.get());
            }
            return;
        } else if k == Keys::Escape {
            // ToolStripDropDown closed itself on Esc; the focus goes back to the combo.
            if let Some(owner) = self.owner.upgrade() {
                owner.close_popup();
                owner.base.focus();
            }
            return;
        }
        let (hover, visible) = (self.hover.get(), self.visible_rows());
        if hover < self.top.get() {
            self.top.set(hover);
        }
        if hover >= self.top.get() + visible {
            self.top.set(hover - visible + 1);
        }
        self.base.invalidate();
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.theme.get();
        let g = &mut *e.graphics;
        g.clear(t.surface());
        let (w, h) = (self.base.width(), self.base.height());
        // C# BorderRenderer: a 1 px Border-coloured frame, drawn without anti-aliasing.
        g.draw_rectangle(&Pen::new(t.border(), 1.0), RectF::new(0.0, 0.0, (w - 1) as f32, (h - 1) as f32));
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        let Some(owner) = self.owner.upgrade() else { return };
        let items = owner.items.borrow().clone();
        let selected = owner.selected.get();
        let s = self.base.scale();
        let rtl = self.base.right_to_left();
        let (row_h, top, hover) = (self.row_h(), self.top.get(), self.hover.get());
        let font = self.base.font();
        let end = (items.len() as i32).min(top + self.visible_rows());
        for i in top.max(0)..end {
            let r = Rect::new(1, 1 + (i - top) * row_h, w - 2, row_h);
            let inner = r.inflate(-((4.0 * s) as i32), -((2.0 * s) as i32));
            let sel = i == selected;
            if i == hover || sel {
                let p = Art::round_rect(inner.to_rectf(), 5.0 * s);
                let c = if i == hover {
                    Color::with_alpha(if t.dark { 40 } else { 24 }, t.accent())
                } else {
                    Color::with_alpha(if t.dark { 22 } else { 12 }, t.text())
                };
                g.fill_path(&SolidBrush::new(c), &p);
            }
            if sel {
                let bar_w = (3.0 * s) as i32;
                let x = if rtl { inner.right() - bar_w } else { inner.left() };
                let bar = Rect::new(x, inner.top() + (7.0 * s) as i32, bar_w, inner.height - (14.0 * s) as i32);
                g.fill_rect(&SolidBrush::new(t.accent()), bar);
            }
            let tr = inner.inflate(-((10.0 * s) as i32), 0);
            let fore = if sel { t.accent() } else { t.text() };
            TextRenderer::draw_text_on(g, &items[i as usize], &font, tr, fore, None, item_flags(rtl));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_30_logical_px() {
        assert_eq!(row_height(96), 30);
        assert_eq!(row_height(120), 37);
        assert_eq!(row_height(144), 45);
    }

    #[test]
    fn selection_shows_on_the_last_row_past_the_first_page() {
        // 3 items, all visible: no scroll.
        assert_eq!(first_row_for(2, 3, 3), 0);
        // Nothing selected.
        assert_eq!(first_row_for(-1, 10, 20), 0);
        // Item 14 of 20 with 10 rows: rows 5..14.
        assert_eq!(first_row_for(14, 10, 20), 5);
        // Never past the last page.
        assert_eq!(first_row_for(19, 10, 20), 10);
    }

    #[test]
    fn row_under_a_point() {
        assert_eq!(row_at(0, 1, 30, 3), 0);
        assert_eq!(row_at(0, 30, 30, 3), 0);
        assert_eq!(row_at(0, 31, 30, 3), 1);
        assert_eq!(row_at(0, 91, 30, 3), -1);
        assert_eq!(row_at(2, 31, 30, 5), 3);
        // y = 0 truncates toward zero: still the first row, as C#.
        assert_eq!(row_at(0, 0, 30, 3), 0);
        assert_eq!(row_at(0, -40, 30, 3), -1);
    }
}
