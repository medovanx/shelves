//! WinForms `Label` and `Panel` (with vertical `AutoScroll`), the plain building blocks of the settings window.
//! Layout (WinForms' Dock/Flow/Table panels) is done by the owner, from logical sizes times the DPI scale.

use super::control::{Control, ControlBase, PaintEventArgs};
use super::keys::MouseEventArgs;
use super::keys::SystemInformation;
use crate::gfx::{Size, TextFormatFlags, TextRenderer};
use std::cell::Cell;
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::LRESULT;
use windows::Win32::UI::Controls::{SetScrollInfo, ShowScrollBar};
use windows::Win32::UI::WindowsAndMessaging::*;

/// C# `ContentAlignment`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ContentAlignment {
    #[default]
    TopLeft,
    TopRight,
    MiddleLeft,
    MiddleRight,
}

impl ContentAlignment {
    /// The `TextFormatFlags` WinForms derives from a `ContentAlignment`.
    pub fn flags(self) -> TextFormatFlags {
        use ContentAlignment::*;
        let h = match self {
            TopRight | MiddleRight => TextFormatFlags::RIGHT,
            TopLeft | MiddleLeft => TextFormatFlags::LEFT,
        };
        let v = match self {
            MiddleLeft | MiddleRight => TextFormatFlags::VERTICAL_CENTER,
            TopLeft | TopRight => TextFormatFlags::TOP,
        };
        h | v
    }
}

/// C# `Label`: text drawn with `TextRenderer` (word wrap, optional end ellipsis, RTL), auto-sized on request.
pub struct Label {
    me: Weak<Label>,
    base: ControlBase,
    auto_size: Cell<bool>,
    max_width: Cell<i32>,
    text_align: Cell<ContentAlignment>,
    auto_ellipsis: Cell<bool>,
}

impl Label {
    pub fn new() -> Rc<Label> {
        Rc::new_cyclic(|me: &Weak<Label>| Label {
            me: me.clone(),
            base: ControlBase::new(me.clone()),
            auto_size: Cell::new(false),
            max_width: Cell::new(0),
            text_align: Cell::new(ContentAlignment::TopLeft),
            auto_ellipsis: Cell::new(false),
        })
    }
    pub fn as_control(&self) -> Rc<dyn Control> {
        self.me.upgrade().expect("Label alive")
    }
    /// C# `AutoSize = true`: the label takes its text's size (wrapping at the maximum width, if set).
    pub fn set_auto_size(&self, on: bool) {
        self.auto_size.set(on);
        self.apply_auto_size();
    }
    /// C# `MaximumSize = new Size(w, 0)` (pixels; 0 = none).
    pub fn set_maximum_width(&self, w: i32) {
        self.max_width.set(w);
        self.apply_auto_size();
    }
    pub fn set_text_align(&self, a: ContentAlignment) {
        self.text_align.set(a);
        self.base.invalidate();
    }
    pub fn set_auto_ellipsis(&self, on: bool) {
        self.auto_ellipsis.set(on);
        self.base.invalidate();
    }
    fn flags(&self) -> TextFormatFlags {
        let mut f = self.text_align.get().flags() | TextFormatFlags::WORD_BREAK | TextFormatFlags::TEXT_BOX_CONTROL;
        if self.auto_ellipsis.get() {
            f |= TextFormatFlags::END_ELLIPSIS;
        }
        if self.base.right_to_left() {
            f |= TextFormatFlags::RIGHT_TO_LEFT;
        }
        f
    }
    /// C# `GetPreferredSize`: the text's size, wrapped at the maximum width when one is set.
    pub fn preferred_size(&self) -> Size {
        let text = self.base.text();
        let font = self.base.font();
        let w = if self.max_width.get() > 0 { self.max_width.get() } else { i32::MAX };
        let s = TextRenderer::measure_text_with(if text.is_empty() { " " } else { &text }, &font, Size::new(w, i32::MAX), self.flags());
        Size::new(s.width.min(w), s.height)
    }
    /// Resizes to the preferred size when auto-size is on.
    pub fn apply_auto_size(&self) {
        if self.auto_size.get() {
            self.base.set_size(self.preferred_size());
        }
    }
}

impl Control for Label {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_text_changed(&self) {
        self.apply_auto_size();
    }
    fn on_dpi_changed(&self, _old: u32, _new: u32) {
        self.apply_auto_size();
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let text = self.base.text();
        if text.is_empty() {
            return;
        }
        let font = self.base.font();
        let fore = if self.base.enabled() { self.base.fore_color() } else { crate::gfx::Color::from_rgb(109, 109, 109) };
        let r = self.base.client_rectangle();
        TextRenderer::draw_text_on(e.graphics, &text, &font, r, fore, None, self.flags());
    }
}

/// C# `Panel`: a container (WS_EX_CONTROLPARENT, so Tab walks into it) with an optional vertical scroll bar
/// (`AutoScroll`). The owner lays out the children; with scrolling, place them at `y - scroll_y()`.
pub struct Panel {
    me: Weak<Panel>,
    base: ControlBase,
    auto_scroll: Cell<bool>,
    scroll_y: Cell<i32>,
    content_height: Cell<i32>,
}

impl Panel {
    pub fn new() -> Rc<Panel> {
        Rc::new_cyclic(|me: &Weak<Panel>| {
            let base = ControlBase::new(me.clone());
            base.set_create_params(|p| {
                p.style |= WS_CLIPCHILDREN;
                p.ex_style |= WS_EX_CONTROLPARENT;
            });
            Panel { me: me.clone(), base, auto_scroll: Cell::new(false), scroll_y: Cell::new(0), content_height: Cell::new(0) }
        })
    }
    pub fn as_control(&self) -> Rc<dyn Control> {
        self.me.upgrade().expect("Panel alive")
    }
    /// C# `AutoScroll = true`.
    pub fn set_auto_scroll(&self, on: bool) {
        self.auto_scroll.set(on);
        if on {
            self.base.set_create_params(|p| p.style |= WS_VSCROLL);
        }
        self.update_scrollbar();
    }
    /// The height of everything inside, for the scroll range (pixels).
    pub fn set_content_height(&self, h: i32) {
        self.content_height.set(h.max(0));
        self.update_scrollbar();
    }
    /// How far the content is scrolled down (C# `-AutoScrollPosition.Y`).
    pub fn scroll_y(&self) -> i32 {
        self.scroll_y.get()
    }
    fn max_scroll(&self) -> i32 {
        (self.content_height.get() - self.base.client_size().height).max(0)
    }
    /// Scrolls so `y` is at the top (clamped), moving the children.
    pub fn scroll_to(&self, y: i32) {
        let y = y.clamp(0, self.max_scroll());
        let old = self.scroll_y.replace(y);
        let h = self.base.handle();
        if old != y && !h.is_invalid() {
            unsafe {
                ScrollWindowEx(
                    h,
                    0,
                    old - y,
                    None,
                    None,
                    None,
                    None,
                    SCROLL_WINDOW_FLAGS(SW_SCROLLCHILDREN.0 | SW_INVALIDATE.0 | SW_ERASE.0),
                );
            }
        }
        self.update_scrollbar();
    }
    fn update_scrollbar(&self) {
        let h = self.base.handle();
        if h.is_invalid() || !self.auto_scroll.get() {
            return;
        }
        let page = self.base.client_size().height.max(0);
        if self.scroll_y.get() > self.max_scroll() {
            self.scroll_to(self.max_scroll());
            return;
        }
        let si = SCROLLINFO {
            cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: (self.content_height.get() - 1).max(0),
            nPage: page as u32,
            nPos: self.scroll_y.get(),
            nTrackPos: 0,
        };
        unsafe {
            SetScrollInfo(h, SB_VERT, &si, true);
            let _ = ShowScrollBar(h, SB_VERT, self.content_height.get() > page);
        }
    }
}

impl Control for Panel {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_handle_created(&self) {
        self.update_scrollbar();
    }
    fn on_size_changed(&self) {
        self.update_scrollbar();
    }
    fn on_mouse_wheel(&self, e: &MouseEventArgs) {
        if !self.auto_scroll.get() || self.max_scroll() == 0 {
            return;
        }
        let line = (self.base.font().height()).max(1);
        let lines = SystemInformation::mouse_wheel_scroll_lines().max(1);
        self.scroll_to(self.scroll_y.get() - e.delta * lines * line / 120);
        e.handled.set(true);
    }
    fn wnd_proc(&self, m: &mut super::control::Message) -> bool {
        if m.msg != WM_VSCROLL || !self.auto_scroll.get() {
            return false;
        }
        let page = self.base.client_size().height;
        let line = self.base.font().height().max(1);
        let code = SCROLLBAR_COMMAND((m.wparam.0 & 0xFFFF) as i32);
        let y = self.scroll_y.get();
        let target = match code {
            SB_LINEUP => y - line,
            SB_LINEDOWN => y + line,
            SB_PAGEUP => y - page,
            SB_PAGEDOWN => y + page,
            SB_TOP => 0,
            SB_BOTTOM => self.max_scroll(),
            SB_THUMBTRACK | SB_THUMBPOSITION => {
                let mut si = SCROLLINFO { cbSize: std::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_TRACKPOS, ..Default::default() };
                unsafe {
                    let _ = GetScrollInfo(m.hwnd, SB_VERT, &mut si);
                }
                si.nTrackPos
            }
            _ => y,
        };
        self.scroll_to(target);
        m.result = LRESULT(0);
        true
    }
}
