//! `SettingsForm` and its sidebar `NavList`.
//!
//! WinForms laid this window out with Dock, FlowLayoutPanel, TableLayoutPanel, AutoSize and AutoScaleMode.Dpi. There
//! is no layout engine here: lay the pages out in code from the same logical sizes (client 780 x 560, nav 210,
//! footer 62, content padding 20, cards 526 wide, rows 494 wide and >= 36 tall...) times `base.scale()`, and again on
//! DPI change. Compare with `Shelves.exe --shots` output of the C# build for both languages.
//!
//! The tree of windows is the C# one (pages, cards, the card's stack, rows, flows), so the theme walk, the tab order
//! and the backdrops work as they did. What each WinForms panel did for layout is kept beside it (a [`Node`], in 96-DPI
//! logical units) and replayed by [`SettingsForm::layout`].

use crate::forms::dialogs::{self, MessageBoxButtons, MessageBoxDefaultButton, MessageBoxIcon};
use crate::forms::{
    ContentAlignment, Control, ControlBase, CreateParams, Cursor, Event, FontSpec, Label, Message, MouseEventArgs, PaintEventArgs, Panel,
    Screen, control_from_hwnd, cursor_position, perform_click,
};
use crate::gfx::{
    Color, Icon, LinearGradientBrush, LinearGradientMode, Padding, Point, Rect, RectF, Size, SmoothingMode, SolidBrush, TextFormatFlags,
    TextRenderer,
};
use crate::interop::native::Native;
use crate::localization::L;
use crate::services::updater::{Progress as UpdateProgress, Release, Updater};
use crate::shelves_app::{DesktopMenu, ShelvesApp};
use crate::ui::controls::{
    IconButton, ProgressLine, Section, Segmented, SwatchPicker, ThemedButton, ThemedCombo, ThemedNumber, ToggleSwitch,
};
use crate::ui::styling::art::Art;
use crate::ui::styling::styler::Styler;
use crate::ui::styling::theme::Theme;
use shelves_core::compat::DateTime;
use shelves_core::model::{IconSize, TitleAlign};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetNextDlgTabItem, GetSystemMetrics, GetWindowLongPtrW, ICON_SMALL, IDOK, IsChild, IsWindow, IsWindowVisible, SM_CXICON,
    SM_CYICON, SendMessageW, WA_INACTIVE, WM_ACTIVATE, WM_COMMAND, WM_SETICON, WS_EX_LEFTSCROLLBAR, WS_EX_RIGHT, WS_EX_RTLREADING,
    WS_VISIBLE,
};

/// Settings in the Windows 11 Settings style: a sidebar of pages, each a rounded card. Modeless; one at a time (the
/// app keeps it in `settings_form` and clears it on `base.closed`). Edits `app.settings` only on Save.
pub struct SettingsForm {
    pub(crate) me: Weak<SettingsForm>,
    pub(crate) base: ControlBase,
    pub(crate) app: Weak<ShelvesApp>,
    /// The theme, captured once (the window does not follow a live theme switch, as in C#).
    pub(crate) t: Theme,
    pub(crate) cmb_lang: Rc<ThemedCombo>,
    pub(crate) tgl_startup: Rc<ToggleSwitch>,
    pub(crate) tgl_double_click: Rc<ToggleSwitch>,
    pub(crate) tgl_desktop_menu: Rc<ToggleSwitch>,
    pub(crate) tgl_grid: Rc<ToggleSwitch>,
    pub(crate) tgl_draw: Rc<ToggleSwitch>,
    pub(crate) tgl_slots: Rc<ToggleSwitch>,
    pub(crate) num_opacity: Rc<ThemedNumber>,
    pub(crate) num_radius: Rc<ThemedNumber>,
    pub(crate) num_lines: Rc<ThemedNumber>,
    pub(crate) swatches: Rc<SwatchPicker>,
    pub(crate) seg_align: Rc<Segmented>,
    pub(crate) seg_size: Rc<Segmented>,
    pub(crate) tgl_peek: Rc<ToggleSwitch>,
    pub(crate) tgl_animate: Rc<ToggleSwitch>,
    pub(crate) num_hover: Rc<ThemedNumber>,
    pub(crate) num_leave: Rc<ThemedNumber>,
    /// The snapshot rows (rebuilt by `fill_snapshots`).
    pub(crate) snap_list: Rc<Panel>,
    pub(crate) btn_snapshot: Rc<ThemedButton>,
    pub(crate) tgl_auto_check: Rc<ToggleSwitch>,
    pub(crate) btn_check: Rc<ThemedButton>,
    pub(crate) update_bar: Rc<ProgressLine>,
    pub(crate) btn_github: Rc<IconButton>,
    pub(crate) btn_notes: Rc<IconButton>,
    pub(crate) lbl_update: Rc<Label>,
    pub(crate) pending: RefCell<Option<Release>>,
    pub(crate) busy: Cell<bool>,
    pub(crate) btn_save: Rc<ThemedButton>,
    pub(crate) btn_cancel: Rc<ThemedButton>,
    /// (glyph, title, page) in nav order.
    pub(crate) pages: RefCell<Vec<(String, String, Rc<Panel>)>>,
    pub(crate) nav: RefCell<Option<Rc<NavList>>>,
    pub(crate) content: Rc<Panel>,
    /// The bottom strip with Save and Cancel (C# `footer` + its button flow).
    pub(crate) footer: Rc<Panel>,
    /// The footer's button flow (C# `buttons`, docked in the footer's padding): it clips the buttons, whose 3 px top
    /// margin pushes their last 3 px below it, as in the C# window.
    pub(crate) footer_flow: Rc<Panel>,
    /// C# `L.Ar` when the window was made (C# `RightToLeft = Yes`).
    pub(crate) rtl: bool,
    /// The window's icons (big, small): they must outlive the window.
    pub(crate) icons: RefCell<Vec<Icon>>,
    /// The control that had the focus when the window was last deactivated (WinForms' ActiveControl).
    pub(crate) last_focus: Cell<HWND>,
}

// ---------- layout records ----------

/// What WinForms' layout did with a control, in 96-DPI logical pixels (scaled at layout time, as AutoScaleMode.Dpi
/// scaled sizes, margins and paddings).
#[derive(Clone)]
struct Node {
    margin: Padding,
    kind: Kind,
}

#[derive(Clone)]
enum Kind {
    /// A control of a set size.
    Fixed(Size),
    /// `Label { AutoSize = true, MaximumSize = (max_w, 0) }` (0 = no maximum).
    Label { max_w: i32 },
    /// `ThemedButton { AutoSize = true }`: grows from this size to fit its text (GrowOnly).
    Button(Size),
    /// C# `Row`: a TableLayoutPanel 494 wide, `height` tall, label near (anchored left), control far (anchored right),
    /// both centred vertically; mirrored in RTL.
    Row { height: i32, label: Weak<Label>, ctrl: Weak<dyn Control> },
    /// C# `Flow`: a FlowLayoutPanel (left to right, auto-size, no wrap); reversed in RTL. Hidden controls take no room.
    Flow(Vec<Weak<dyn Control>>),
    /// A top-down FlowLayoutPanel (no wrap): a card's stack (494 wide), the snapshot list (auto width), a page.
    /// Right-aligned in RTL. Hidden controls take no room.
    Stack { items: Vec<Weak<dyn Control>>, width: Option<i32> },
    /// A `Section` holding its stack at (16, 44); auto height (+ the stack's bottom margin and 12), 526 wide.
    Card(Weak<dyn Control>),
}

/// WinForms' default `Margin` for controls, and for labels.
const MARGIN: Padding = Padding::all(3);
const LABEL_MARGIN: Padding = Padding::new(3, 0, 3, 0);

thread_local! {
    static NODES: RefCell<Vec<(Weak<dyn Control>, Node)>> = const { RefCell::new(Vec::new()) };
}

fn same(w: &Weak<dyn Control>, c: &Rc<dyn Control>) -> bool {
    std::ptr::eq(w.as_ptr() as *const (), Rc::as_ptr(c) as *const ())
}

fn set_node(c: &Rc<dyn Control>, n: Node) {
    NODES.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(w, _)| w.strong_count() > 0);
        match v.iter_mut().find(|(w, _)| same(w, c)) {
            Some(slot) => slot.1 = n,
            None => v.push((Rc::downgrade(c), n)),
        }
    });
}

fn node_of(c: &Rc<dyn Control>) -> Node {
    let found = NODES.with(|v| v.borrow().iter().find(|(w, _)| same(w, c)).map(|(_, n)| n.clone()));
    found.unwrap_or_else(|| Node { margin: MARGIN, kind: Kind::Fixed(c.base().size()) })
}

fn set_margin(c: &Rc<dyn Control>, m: Padding) {
    let mut n = node_of(c);
    n.margin = m;
    set_node(c, n);
}

fn ctl<T: Control>(c: &Rc<T>) -> Rc<dyn Control> {
    c.clone()
}

fn alive(items: &[Weak<dyn Control>]) -> Vec<Rc<dyn Control>> {
    items.iter().filter_map(|w| w.upgrade()).collect()
}

/// `(int)(v * S)`, as the C# scaled its logical numbers.
fn sc(v: i32, s: f32) -> i32 {
    (v as f32 * s) as i32
}

fn sc_size(z: Size, s: f32) -> Size {
    Size::new(sc(z.width, s), sc(z.height, s))
}

/// The control's own Visible (WS_VISIBLE), not whether it shows (a control on a hidden page still lays out).
fn own_visible(c: &Rc<dyn Control>) -> bool {
    let h = c.base().handle();
    if h.is_invalid() {
        return c.base().visible();
    }
    unsafe { GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 }
}

/// The logical height WinForms' `Row` saw for a control (`AutoSize ? PreferredSize.Height : Height`).
fn logical_height(c: &Rc<dyn Control>) -> i32 {
    let n = node_of(c);
    match n.kind {
        Kind::Fixed(z) | Kind::Button(z) => z.height,
        Kind::Row { height, .. } => height,
        Kind::Flow(items) => alive(&items)
            .iter()
            .map(|i| {
                let m = node_of(i).margin;
                m.top + logical_height(i) + m.bottom
            })
            .max()
            .unwrap_or(0),
        Kind::Stack { items, .. } => alive(&items)
            .iter()
            .map(|i| {
                let m = node_of(i).margin;
                m.top + logical_height(i) + m.bottom
            })
            .sum(),
        Kind::Label { .. } | Kind::Card(_) => c.base().height(),
    }
}

/// Where a row puts its label and control: (label x, label y, control x, control y). The control keeps its top and
/// bottom margins; both are centred in the row (which grows, as a TableLayoutPanel row does, if the content is
/// taller); in RTL the columns swap sides.
fn row_positions(w: i32, h: i32, label: Size, lm: Padding, ctrl: Size, cm: Padding, rtl: bool) -> (i32, i32, i32, i32) {
    let rh = h.max(label.height + lm.vertical()).max(ctrl.height + cm.vertical());
    let ly = lm.top + (rh - lm.vertical() - label.height) / 2;
    let cy = cm.top + (rh - cm.vertical() - ctrl.height) / 2;
    if rtl { (w - lm.left - label.width, ly, cm.right, cy) } else { (lm.left, ly, w - cm.right - ctrl.width, cy) }
}

/// Positions of controls side by side (C# `Flow`), each after its left margin, then its width and right margin; in
/// RTL the flow runs from the right. Returns the x of each and the flow's size.
fn flow_positions(items: &[(Size, Padding)], rtl: bool) -> (Vec<Point>, Size) {
    let mut x = 0;
    let mut height = 0;
    let mut out = Vec::with_capacity(items.len());
    for (z, m) in items {
        x += m.left;
        out.push(Point::new(x, m.top));
        x += z.width + m.right;
        height = height.max(m.top + z.height + m.bottom);
    }
    if rtl {
        for (p, (z, _)) in out.iter_mut().zip(items) {
            p.x = x - p.x - z.width;
        }
    }
    (out, Size::new(x, height))
}

/// Positions of controls stacked top-down in a column `width` wide (None = as wide as the widest, margins
/// included); right-aligned in RTL. Returns the positions and the stack's size.
fn stack_positions(items: &[(Size, Padding)], width: Option<i32>, rtl: bool) -> (Vec<Point>, Size) {
    let w = width.unwrap_or_else(|| items.iter().map(|(z, m)| m.left + z.width + m.right).max().unwrap_or(0));
    let mut y = 0;
    let mut out = Vec::with_capacity(items.len());
    for (z, m) in items {
        y += m.top;
        out.push(Point::new(if rtl { w - m.left - z.width } else { m.left }, y));
        y += z.height + m.bottom;
    }
    (out, Size::new(w, y))
}

/// Sizes a control as WinForms' layout did (and lays out its children); returns the size. The caller places it.
fn arrange(c: &Rc<dyn Control>, s: f32, rtl: bool) -> Size {
    let n = node_of(c);
    let size = match n.kind {
        Kind::Fixed(z) => sc_size(z, s),
        Kind::Label { max_w } => {
            if let Some(l) = (**c).downcast_ref::<Label>() {
                l.set_maximum_width(sc(max_w, s));
                l.set_auto_size(true);
                return l.base().size();
            }
            c.base().size()
        }
        Kind::Button(z) => {
            if let Some(b) = (**c).downcast_ref::<ThemedButton>() {
                b.base().set_size(sc_size(z, s));
                let p = b.preferred_size();
                b.base().set_size(p);
                return p;
            }
            sc_size(z, s)
        }
        Kind::Row { height, label, ctrl } => {
            let (w, h) = (sc(494, s), sc(height, s));
            if let (Some(l), Some(ct)) = (label.upgrade(), ctrl.upgrade()) {
                let cz = arrange(&ct, s, rtl);
                let cm = node_of(&ct).margin.scale(s);
                let lm = LABEL_MARGIN.scale(s);
                // The label column is what the control leaves; the label wraps at 300 or at that.
                let max = sc(300, s).min(w - cz.width - cm.horizontal() - lm.horizontal()).max(1);
                l.set_maximum_width(max);
                l.set_auto_size(true);
                let lz = l.base().size();
                let (lx, ly, cx, cy) = row_positions(w, h, lz, lm, cz, cm, rtl);
                l.base().set_location(Point::new(lx, ly));
                ct.base().set_location(Point::new(cx, cy));
            }
            Size::new(w, h)
        }
        Kind::Flow(items) => {
            let items: Vec<Rc<dyn Control>> = alive(&items).into_iter().filter(own_visible).collect();
            let sized: Vec<(Size, Padding)> = items.iter().map(|i| (arrange(i, s, rtl), node_of(i).margin.scale(s))).collect();
            let (at, size) = flow_positions(&sized, rtl);
            for (i, p) in items.iter().zip(at) {
                i.base().set_location(p);
            }
            size
        }
        Kind::Stack { items, width } => {
            let items: Vec<Rc<dyn Control>> = alive(&items).into_iter().filter(own_visible).collect();
            let sized: Vec<(Size, Padding)> = items.iter().map(|i| (arrange(i, s, rtl), node_of(i).margin.scale(s))).collect();
            let (at, size) = stack_positions(&sized, width.map(|w| sc(w, s)), rtl);
            for (i, p) in items.iter().zip(at) {
                i.base().set_location(p);
            }
            size
        }
        Kind::Card(stack) => {
            let pad = Section::PADDING.scale(s);
            let w = sc(526, s);
            match stack.upgrade() {
                Some(st) => {
                    let z = arrange(&st, s, rtl);
                    let m = node_of(&st).margin.scale(s);
                    st.base().set_location(Point::new(pad.left, pad.top));
                    Size::new(w, pad.top + z.height + m.bottom + pad.bottom)
                }
                None => Size::new(w, pad.vertical()),
            }
        }
    };
    c.base().set_size(size);
    size
}

/// A label as the C# made them (`AutoSize = true`, optional font, "dim" tag, maximum width, margin). Under
/// RightToLeft WinForms mirrors a label's alignment, so wrapped lines end on the right.
fn make_label(text: &str, dim: bool, font: Option<FontSpec>, max_w: i32, margin: Padding) -> Rc<Label> {
    let l = Label::new();
    l.base().set_text(text);
    if dim {
        l.base().set_tag("dim");
    }
    if let Some(f) = font {
        l.base().set_font(Some(f));
    }
    if L::ar() {
        l.set_text_align(ContentAlignment::TopRight);
    }
    l.set_auto_size(true);
    set_node(&l.as_control(), Node { margin, kind: Kind::Label { max_w } });
    l
}

impl SettingsForm {
    /// C# `new SettingsForm(app)`: the captioned window (FixedSingle, no maximise, centred), its pages (General,
    /// Appearance, Roll-up, Snapshots, Updates, About), nav, footer (Save = accept, Cancel = cancel), theme.
    pub fn new(app: &Rc<ShelvesApp>) -> Rc<SettingsForm> {
        let rtl = L::ar();
        let mut params = CreateParams::fixed_dialog();
        if rtl {
            // WinForms' CreateParams for RightToLeft.Yes.
            params = params.with_ex_style(WS_EX_RTLREADING | WS_EX_RIGHT | WS_EX_LEFTSCROLLBAR);
        }
        let (align_l, align_c, align_r) = (L::t("AlignLeft"), L::t("AlignCenter"), L::t("AlignRight"));
        let (size_s, size_m, size_l) = (L::t("SizeSmall"), L::t("SizeMedium"), L::t("SizeLarge"));
        let lbl_update = Label::new();
        let f = Rc::new_cyclic(|me: &Weak<SettingsForm>| SettingsForm {
            me: me.clone(),
            base: ControlBase::new_form(me.clone(), params),
            app: Rc::downgrade(app),
            t: Theme::current(),
            cmb_lang: SettingsForm::combo(220),
            tgl_startup: ToggleSwitch::new(),
            tgl_double_click: ToggleSwitch::new(),
            tgl_desktop_menu: ToggleSwitch::new(),
            tgl_grid: ToggleSwitch::new(),
            tgl_draw: ToggleSwitch::new(),
            tgl_slots: ToggleSwitch::new(),
            num_opacity: SettingsForm::num(0, 100),
            num_radius: SettingsForm::num(0, 16),
            num_lines: SettingsForm::num(1, 3),
            swatches: SwatchPicker::new(),
            seg_align: Segmented::new(&[&align_l, &align_c, &align_r]),
            seg_size: Segmented::new(&[&size_s, &size_m, &size_l]),
            tgl_peek: ToggleSwitch::new(),
            tgl_animate: ToggleSwitch::new(),
            num_hover: SettingsForm::num(0, 3000),
            num_leave: SettingsForm::num(0, 5000),
            snap_list: Panel::new(),
            btn_snapshot: ThemedButton::new(),
            tgl_auto_check: ToggleSwitch::new(),
            btn_check: ThemedButton::new(),
            update_bar: ProgressLine::new(),
            btn_github: IconButton::new(),
            btn_notes: IconButton::new(),
            lbl_update,
            pending: RefCell::new(None),
            busy: Cell::new(false),
            btn_save: ThemedButton::new(),
            btn_cancel: ThemedButton::new(),
            pages: RefCell::new(Vec::new()),
            nav: RefCell::new(None),
            content: Panel::new(),
            footer: Panel::new(),
            footer_flow: Panel::new(),
            rtl,
            icons: RefCell::new(Vec::new()),
            last_focus: Cell::new(HWND::default()),
        });
        f.init();
        f
    }

    /// The rest of the C# constructor (needs `me`).
    fn init(&self) {
        let t = self.t;
        let b = &self.base;
        b.set_text(&format!("{} - {}", L::t("Settings"), L::t("AppName")));
        let (cx, cy) = unsafe { (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON)) };
        if let Some(icon) = Icon::app(cx, cy) {
            b.set_icon(icon.handle());
            self.icons.borrow_mut().push(icon);
        }
        b.set_font(Some(FontSpec::points("Segoe UI", 9.75)));
        b.set_back_color(Some(t.window()));
        b.set_fore_color(Some(t.text()));
        if self.rtl {
            b.set_right_to_left(Some(true));
        }
        // IsDialogMessage: Tab between controls, Enter = Save (AcceptButton), Esc = Cancel (CancelButton).
        b.set_dialog_keys(true);

        // The controls' C# sizes and margins.
        for tg in [
            &self.tgl_startup,
            &self.tgl_double_click,
            &self.tgl_desktop_menu,
            &self.tgl_grid,
            &self.tgl_draw,
            &self.tgl_slots,
            &self.tgl_peek,
            &self.tgl_animate,
            &self.tgl_auto_check,
        ] {
            set_node(&ctl(tg), Node { margin: MARGIN, kind: Kind::Fixed(Size::new(44, 22)) });
        }
        set_node(&ctl(&self.swatches), Node { margin: MARGIN, kind: Kind::Fixed(Size::new(SwatchPicker::count() * 26, 26)) });
        for sg in [&self.seg_align, &self.seg_size] {
            sg.base().set_width(260);
            set_node(&ctl(sg), Node { margin: MARGIN, kind: Kind::Fixed(Size::new(260, 34)) });
        }
        set_node(&self.snap_list.as_control(), Node { margin: Padding::EMPTY, kind: Kind::Stack { items: Vec::new(), width: None } });
        for bt in [&self.btn_snapshot, &self.btn_check] {
            bt.set_auto_size(true);
            bt.base().set_height(30);
            set_node(&ctl(bt), Node { margin: MARGIN, kind: Kind::Button(Size::new(75, 30)) });
        }
        self.update_bar.base().set_size(Size::new(200, 30));
        self.update_bar.base().set_visible(false);
        set_node(&ctl(&self.update_bar), Node { margin: MARGIN, kind: Kind::Fixed(Size::new(200, 30)) });
        for ib in [&self.btn_github, &self.btn_notes] {
            ib.base().set_size(Size::new(150, 32));
            ib.set_glyph(Art::ICON_OPEN);
            set_node(&ctl(ib), Node { margin: MARGIN, kind: Kind::Fixed(Size::new(150, 32)) });
        }
        let lu = &self.lbl_update;
        lu.set_auto_size(false);
        lu.base().set_size(Size::new(400, 30));
        // WinForms mirrors a label's alignment under RightToLeft.
        lu.set_text_align(if self.rtl { ContentAlignment::MiddleRight } else { ContentAlignment::MiddleLeft });
        lu.set_auto_ellipsis(true);
        lu.base().set_tag("dim");
        lu.base().set_cursor(Cursor::Default);
        set_node(&lu.as_control(), Node { margin: LABEL_MARGIN, kind: Kind::Fixed(Size::new(400, 30)) });
        for bt in [&self.btn_save, &self.btn_cancel] {
            bt.base().set_size(Size::new(110, 34));
        }

        self.build_general();
        self.build_appearance();
        self.build_roll_up();
        self.build_snapshots();
        self.build_updates();
        self.build_about();

        let items: Vec<(String, String)> = self.pages.borrow().iter().map(|(g, title, _)| (g.clone(), title.clone())).collect();
        let nav = NavList::new(items, t);
        let me = self.me.clone();
        nav.selected_changed.add(move |i| {
            if let Some(f) = me.upgrade() {
                f.show_page(*i);
            }
        });
        *self.nav.borrow_mut() = Some(nav.clone());

        self.btn_save.base().set_text(&L::t("Save"));
        self.btn_cancel.base().set_text(&L::t("Cancel"));
        let me = self.me.clone();
        self.btn_save.base().click.add(move |_| {
            if let Some(f) = me.upgrade() {
                f.save();
            }
        });
        let me = self.me.clone();
        self.btn_cancel.base().click.add(move |_| {
            if let Some(f) = me.upgrade() {
                f.base.close();
            }
        });
        b.set_accept_button(Some(&ctl(&self.btn_save)));
        b.set_cancel_button(Some(&ctl(&self.btn_cancel)));
        self.footer_flow.base().add_child(&ctl(&self.btn_save));
        self.footer_flow.base().add_child(&ctl(&self.btn_cancel));
        self.footer.base().add_child(&self.footer_flow.as_control());

        let pages: Vec<Rc<Panel>> = self.pages.borrow().iter().map(|p| p.2.clone()).collect();
        for p in pages {
            p.base().set_visible(false);
            self.content.base().add_child(&p.as_control());
        }
        b.add_child(&self.content.as_control());
        b.add_child(&self.footer.as_control());
        b.add_child(&ctl(&nav));

        // C# StartPosition.CenterScreen: the screen under the mouse. Made there first, so the window has that
        // monitor's DPI before the sizes are scaled (AutoScaleMode.Dpi).
        let wa = Screen::from_point(cursor_position()).working_area;
        b.set_location(Point::new(wa.x, wa.y));
        b.create_handle();
        let s = b.scale();
        b.set_client_size(Size::new(sc(780, s), sc(560, s)));
        let size = b.size();
        b.set_location(Point::new(wa.x.max(wa.x + (wa.width - size.width) / 2), wa.y.max(wa.y + (wa.height - size.height) / 2)));

        Styler::apply(self, t);
        Styler::primary(&self.btn_save, t);
        self.layout();
        self.show_page(0);
        self.sync_enabled();
    }

    pub(crate) fn app(&self) -> Rc<ShelvesApp> {
        self.app.upgrade().expect("ShelvesApp alive")
    }
    /// For --shots.
    pub fn page_count(&self) -> usize {
        self.pages.borrow().len()
    }
    /// For --shots.
    pub fn show_page_for_shot(&self, i: i32) {
        self.show_page(i);
    }
    /// Shows the Updates page (found by its localized title).
    pub fn show_updates(&self) {
        let title = L::t("Updates");
        let i = self.pages.borrow().iter().position(|p| p.1 == title).map(|i| i as i32).unwrap_or(-1);
        self.show_page(i);
    }
    /// Only page `i` visible; the nav follows (no event).
    pub(crate) fn show_page(&self, i: i32) {
        if i < 0 {
            return;
        }
        let pages: Vec<Rc<Panel>> = self.pages.borrow().iter().map(|p| p.2.clone()).collect();
        for (k, p) in pages.iter().enumerate() {
            let show = k as i32 == i;
            p.base().set_visible(show);
            if !show {
                // WinForms moved the focus off a page it hid (to Save, the next tab stop), as Windows does not.
                self.select_next_if_focused(p.base());
            }
        }
        let nav = self.nav.borrow().clone();
        if let Some(nav) = nav {
            nav.set_selected(i);
        }
        // WinForms told every control on a page when the page showed or hid (OnParentVisibleChanged, all the way
        // down); the bar animates only while it shows.
        self.update_bar.sync_timer();
    }

    /// WinForms' Form activation: deactivating remembers the focused control (ActiveControl); activating gives it the
    /// focus back, or on the first activation the first tab stop (the Language combo, which then draws its focus
    /// border, as in the C# screenshots). DefWindowProc would focus the window itself, leaving no control focused.
    fn on_activate(&self, m: &mut Message) -> bool {
        let form = m.hwnd;
        let state = (m.wparam.0 & 0xFFFF) as u32;
        let minimized = (m.wparam.0 >> 16) & 0xFFFF != 0;
        unsafe {
            if state == WA_INACTIVE {
                let f = GetFocus();
                if !f.is_invalid() && IsChild(form, f).as_bool() {
                    self.last_focus.set(f);
                }
                return false;
            }
            if minimized {
                return false;
            }
            let last = self.last_focus.get();
            let usable = |h: HWND| {
                !h.is_invalid()
                    && IsWindow(Some(h)).as_bool()
                    && IsChild(form, h).as_bool()
                    && IsWindowVisible(h).as_bool()
                    && IsWindowEnabled(h).as_bool()
            };
            let target = if usable(last) { Some(last) } else { GetNextDlgTabItem(form, None, false).ok().filter(|h| usable(*h)) };
            let _ = SetFocus(Some(target.unwrap_or(form)));
        }
        m.result = LRESULT(0);
        true
    }

    /// C# `Control.SelectNextIfFocused`: hiding a control that holds the focus moves the focus to the next tab stop after
    /// it (Windows leaves it on the hidden window, where keys would still go).
    fn select_next_if_focused(&self, c: &ControlBase) {
        if c.contains_focus() {
            self.select_next(c);
        }
    }
    /// Focuses the next visible, enabled tab stop after `c` in the window (C# `SelectNextControl(c, forward, ...)`).
    fn select_next(&self, c: &ControlBase) {
        let (form, h) = (self.base.handle(), c.handle());
        if form.is_invalid() || h.is_invalid() {
            return;
        }
        let Ok(next) = (unsafe { GetNextDlgTabItem(form, Some(h), false) }) else { return };
        if next != h && unsafe { IsWindowVisible(next) }.as_bool() {
            unsafe {
                let _ = SetFocus(Some(next));
            }
        }
    }

    /// Lays the whole window out at the current DPI (C# Dock + Flow/Table panels + AutoScaleMode.Dpi).
    pub(crate) fn layout(&self) {
        if !self.base.is_handle_created() {
            return;
        }
        let s = self.base.scale();
        let rtl = self.rtl;
        let client = self.base.client_size();
        let nav_w = sc(210, s);
        let footer_h = sc(62, s);
        // Docking in reverse z-order: the nav (full height), then the footer beside it, then the content.
        let nav = self.nav.borrow().clone();
        if let Some(nav) = nav {
            nav.base().set_bounds(Rect::new(if rtl { client.width - nav_w } else { 0 }, 0, nav_w, client.height));
        }
        let rest_x = if rtl { 0 } else { nav_w };
        let rest_w = client.width - nav_w;
        self.footer.base().set_bounds(Rect::new(rest_x, client.height - footer_h, rest_w, footer_h));
        // The footer's button flow: docked in the footer's Padding (20, 12, 20, 16), as wide as its two buttons
        // (110 x 34 with 3 px margins), Save at the far end (LTR: docked right, flowing right to left; Arabic: docked
        // left, the left-to-right flow reversed by RTL). The flow is only 34 tall, so it clips the buttons' bottoms.
        let (bw, bh, m) = (sc(110, s), sc(34, s), sc(3, s));
        let (pad_x, pad_top, pad_bottom) = (sc(20, s), sc(12, s), sc(16, s));
        let flow_w = 2 * (bw + 2 * m);
        let flow_x = if rtl { pad_x } else { rest_w - pad_x - flow_w };
        self.footer_flow.base().set_bounds(Rect::new(flow_x, pad_top, flow_w, (footer_h - pad_top - pad_bottom).max(0)));
        // Either way Save ends up at the far right of the flow and Cancel left of it.
        self.btn_save.base().set_bounds(Rect::new(bw + 3 * m, m, bw, bh));
        self.btn_cancel.base().set_bounds(Rect::new(m, m, bw, bh));
        // The content: Padding (20, 20, 20, 0), each page filling it.
        let content_h = client.height - footer_h;
        self.content.base().set_bounds(Rect::new(rest_x, 0, rest_w, content_h));
        let page_rect = Rect::new(sc(20, s), sc(20, s), rest_w - sc(40, s), content_h - sc(20, s));
        let pages: Vec<Rc<Panel>> = self.pages.borrow().iter().map(|p| p.2.clone()).collect();
        for page in pages {
            page.base().set_bounds(page_rect);
            SettingsForm::arrange_page(&page, s, rtl);
        }
    }

    /// A page: its heading and cards top-down, scrolled (C# FlowLayoutPanel { TopDown, AutoScroll }).
    fn arrange_page(page: &Rc<Panel>, s: f32, rtl: bool) {
        let Kind::Stack { items, .. } = node_of(&page.as_control()).kind else { return };
        let items: Vec<Rc<dyn Control>> = alive(&items).into_iter().filter(own_visible).collect();
        let sized: Vec<(Size, Padding)> = items.iter().map(|i| (arrange(i, s, rtl), node_of(i).margin.scale(s))).collect();
        let total: i32 = sized.iter().map(|(z, m)| m.top + z.height + m.bottom).sum();
        // The scroll bar (if the page is taller than its window) narrows the client area first.
        page.set_content_height(total);
        let width = page.base().client_size().width;
        let (at, _) = stack_positions(&sized, Some(width), rtl);
        let dy = page.scroll_y();
        for (i, p) in items.iter().zip(at) {
            i.base().set_location(Point::new(p.x, p.y - dy));
        }
    }

    // ---------- pages ----------

    /// A page: heading + sections, scrolling when taller than the content area.
    pub(crate) fn add_page(&self, glyph: &str, title: &str, sections: Vec<Rc<dyn Control>>) {
        let page = Panel::new();
        if self.rtl {
            // WinForms puts an RTL control's scroll bar on the left.
            page.base().set_create_params(|p| p.ex_style |= WS_EX_LEFTSCROLLBAR);
        }
        page.set_auto_scroll(true);
        let heading = make_label(title, false, Some(FontSpec::points("Segoe UI Semibold", 17.0)), 0, Padding::new(2, 0, 0, 12));
        let mut items = vec![Rc::downgrade(&heading.as_control())];
        page.base().add_child(&heading.as_control());
        for sec in sections {
            // Width 526 (the card's own), Margin (0, 0, 0, 12).
            set_margin(&sec, Padding::new(0, 0, 0, 12));
            page.base().add_child(&sec);
            items.push(Rc::downgrade(&sec));
        }
        set_node(&page.as_control(), Node { margin: Padding::EMPTY, kind: Kind::Stack { items, width: None } });
        self.pages.borrow_mut().push((glyph.to_string(), title.to_string(), page));
    }
    pub(crate) fn build_general(&self) {
        let s = self.app().settings.borrow().clone();
        self.cmb_lang.set_items(vec![L::t("LangAuto"), "English".to_string(), "العربية".to_string()]);
        self.cmb_lang.set_selected_index(match s.language.as_str() {
            "en" => 1,
            "ar" => 2,
            _ => 0,
        });
        self.tgl_startup.set_checked(s.start_with_windows);
        self.tgl_desktop_menu.set_checked(DesktopMenu::installed());
        self.tgl_double_click.set_checked(s.double_click_hides);
        self.tgl_grid.set_checked(s.align_to_grid);
        self.tgl_draw.set_checked(s.draw_desktop);
        self.tgl_slots.set_checked(s.show_grid_slots);
        let title = L::t("General");
        let card = self.card(
            &title,
            Art::ICON_SETTINGS,
            vec![
                ctl(&SettingsForm::row(&L::t("Language"), ctl(&self.cmb_lang))),
                ctl(&SettingsForm::row(&L::t("StartWithWindows"), ctl(&self.tgl_startup))),
                ctl(&SettingsForm::row(&L::t("DesktopMenu"), ctl(&self.tgl_desktop_menu))),
                ctl(&SettingsForm::row(&L::t("AlignToGrid"), ctl(&self.tgl_grid))),
                ctl(&SettingsForm::row(&L::t("DrawDesktop"), ctl(&self.tgl_draw))),
                ctl(&SettingsForm::row(&L::t("ShowGridSlots"), ctl(&self.tgl_slots))),
                ctl(&SettingsForm::row(&L::t("DoubleClickHides"), ctl(&self.tgl_double_click))),
            ],
        );
        self.add_page(Art::ICON_SETTINGS, &title, vec![ctl(&card)]);
    }
    pub(crate) fn build_appearance(&self) {
        let s = self.app().settings.borrow().clone();
        self.num_opacity.set_value(s.opacity as f64);
        self.num_opacity.set_increment(5.0);
        self.swatches.set_theme(self.t);
        self.swatches.set_value(&s.tint);
        self.num_radius.set_value(s.corner_radius as f64);
        self.num_lines.set_value(s.label_lines as f64);
        self.seg_align.set_selected(s.title_align as i32);
        self.seg_size.set_selected(s.default_icon_size as i32);
        let title = L::t("Appearance");
        let card = self.card(
            &title,
            "\u{E790}",
            vec![
                ctl(&SettingsForm::row(&L::t("ShelfColor"), ctl(&self.swatches))),
                ctl(&SettingsForm::row(&L::t("Opacity"), ctl(&self.num_opacity))),
                ctl(&SettingsForm::row(&L::t("CornerRadius"), ctl(&self.num_radius))),
                ctl(&SettingsForm::row(&L::t("TitleAlign"), ctl(&self.seg_align))),
                ctl(&SettingsForm::row(&L::t("LabelLines"), ctl(&self.num_lines))),
                ctl(&SettingsForm::row(&L::t("DefaultIconSize"), ctl(&self.seg_size))),
            ],
        );
        self.add_page("\u{E790}", &title, vec![ctl(&card)]);
    }
    pub(crate) fn build_roll_up(&self) {
        let s = self.app().settings.borrow().clone();
        self.tgl_peek.set_checked(s.hover_to_peek);
        self.tgl_animate.set_checked(s.animate_roll);
        let me = self.me.clone();
        self.tgl_peek.checked_changed.add(move |_| {
            if let Some(f) = me.upgrade() {
                f.sync_enabled();
            }
        });
        self.num_hover.set_value(s.hover_delay_ms as f64);
        self.num_hover.set_increment(50.0);
        self.num_leave.set_value(s.leave_delay_ms as f64);
        self.num_leave.set_increment(50.0);
        let title = L::t("RollUpPage");
        let card = self.card(
            &title,
            Art::ICON_ROLL,
            vec![
                ctl(&SettingsForm::row(&L::t("AnimateRoll"), ctl(&self.tgl_animate))),
                ctl(&SettingsForm::row(&L::t("HoverToPeek"), ctl(&self.tgl_peek))),
                ctl(&SettingsForm::row(&L::t("HoverDelay"), ctl(&self.num_hover))),
                ctl(&SettingsForm::row(&L::t("LeaveDelay"), ctl(&self.num_leave))),
            ],
        );
        self.add_page(Art::ICON_ROLL, &title, vec![ctl(&card)]);
    }
    pub(crate) fn build_snapshots(&self) {
        self.btn_snapshot.base().set_text(&L::t("SaveSnapshot"));
        let me = self.me.clone();
        self.btn_snapshot.base().click.add(move |_| {
            if let Some(f) = me.upgrade() {
                f.app().save_snapshot();
                f.fill_snapshots();
            }
        });
        let hint = make_label(&L::t("SnapshotsHint"), true, None, 490, Padding::new(0, 0, 0, 8));
        self.fill_snapshots();
        let title = L::t("SnapshotsPage");
        let card = self.card(&title, Art::ICON_SNAPSHOT, vec![hint.as_control(), ctl(&self.btn_snapshot), self.snap_list.as_control()]);
        self.add_page(Art::ICON_SNAPSHOT, &title, vec![ctl(&card)]);
    }
    /// Rebuilds the snapshot rows (up to 20; Restore / Delete each). Rebuilding disposes the clicked button: defer it
    /// with `forms::invoke` from the click handler.
    pub(crate) fn fill_snapshots(&self) {
        let list_ctl = self.snap_list.as_control();
        let old = match node_of(&list_ctl).kind {
            Kind::Stack { items, .. } => alive(&items),
            _ => Vec::new(),
        };
        // C# ContainerControl.AfterControlRemoved: disposing the row that holds the focus (a Restore or Delete button
        // just clicked) moved the focus to the next tab stop after the list.
        let had_focus = self.snap_list.base().contains_focus();
        for c in old {
            c.base().dispose();
        }
        if had_focus {
            self.select_next(self.snap_list.base());
        }
        let list = self.app().snapshots.list();
        let mut items: Vec<Weak<dyn Control>> = Vec::new();
        if list.is_empty() {
            let l = make_label(&L::t("NoSnapshots"), true, None, 0, Padding::new(0, 8, 0, 0));
            self.snap_list.base().add_child(&l.as_control());
            items.push(Rc::downgrade(&l.as_control()));
        }
        for (path, snap) in list.into_iter().take(20) {
            let label = if snap.auto { format!("{}  {}", L::t("AutoSnapshot"), L::format_g(snap.time)) } else { snap.name.clone() };
            let restore = ThemedButton::new();
            restore.base().set_text(&L::t("Restore"));
            let delete = ThemedButton::new();
            delete.base().set_text(&L::t("Delete"));
            for bt in [&restore, &delete] {
                bt.set_auto_size(true);
                bt.base().set_height(27);
                set_node(&ctl(bt), Node { margin: MARGIN, kind: Kind::Button(Size::new(75, 27)) });
            }
            let me = self.me.clone();
            restore.base().click.add(move |_| {
                let Some(f) = me.upgrade() else { return };
                f.app().restore_snapshot(&snap);
                // The rebuild disposes this very button: after its click is done.
                let me = f.me.clone();
                crate::forms::invoke(move || {
                    if let Some(f) = me.upgrade() {
                        f.fill_snapshots();
                    }
                });
            });
            let me = self.me.clone();
            delete.base().click.add(move |_| {
                let Some(f) = me.upgrade() else { return };
                f.app().snapshots.delete(&path);
                let me = f.me.clone();
                crate::forms::invoke(move || {
                    if let Some(f) = me.upgrade() {
                        f.fill_snapshots();
                    }
                });
            });
            let row = SettingsForm::row(&label, ctl(&SettingsForm::flow(vec![ctl(&restore), ctl(&delete)])));
            self.snap_list.base().add_child(&row.as_control());
            items.push(Rc::downgrade(&row.as_control()));
        }
        set_node(&list_ctl, Node { margin: Padding::EMPTY, kind: Kind::Stack { items, width: None } });
        Styler::apply(&*self.snap_list, self.t);
        self.layout();
    }
    pub(crate) fn build_updates(&self) {
        let check = self.app().settings.borrow().check_updates;
        self.tgl_auto_check.set_checked(check);
        self.btn_check.base().set_text(&L::t("CheckNow"));
        let version = make_label(
            &L::f("Version", &[&Updater::current_text()]),
            false,
            Some(FontSpec::points("Segoe UI Semibold", 11.0)),
            0,
            Padding::new(0, 0, 0, 8),
        );
        let title = L::t("Updates");
        let card = self.card(
            &title,
            Art::ICON_UPDATE,
            vec![
                version.as_control(),
                ctl(&SettingsForm::row(&L::t("AutoCheck"), ctl(&self.tgl_auto_check))),
                ctl(&SettingsForm::flow(vec![ctl(&self.btn_check), ctl(&self.update_bar), self.lbl_update.as_control()])),
                ctl(&SettingsForm::flow(vec![ctl(&self.btn_github), ctl(&self.btn_notes)])),
            ],
        );
        self.add_page(Art::ICON_UPDATE, &title, vec![ctl(&card)]);
        self.btn_github.base().set_text(&L::t("GitHubRepo"));
        self.btn_notes.base().set_text(&L::t("ReleaseNotes"));
        self.btn_github.base().click.add(|_| Updater::open_page(&Updater::repo_page()));
        self.btn_notes.base().click.add(|_| Updater::open_page(&Updater::releases_page()));
        self.btn_github.set_theme(self.t);
        self.btn_notes.set_theme(self.t);
        self.update_bar.set_theme(self.t);
        let me = self.me.clone();
        self.btn_check.base().click.add(move |_| {
            if let Some(f) = me.upgrade() {
                f.check_async();
            }
        });
        let me = self.me.clone();
        self.lbl_update.base().click.add(move |_| {
            let Some(f) = me.upgrade() else { return };
            let pending = f.pending.borrow().clone();
            if let Some(rel) = pending {
                f.install_async(rel);
            }
        });
    }
    /// "Check now": `Updater::check_async`, the bar and the status label meanwhile.
    pub(crate) fn check_async(&self) {
        if self.busy.get() {
            return;
        }
        self.busy.set(true);
        self.set_busy(true, &L::t("CheckingUpdates"), None);
        let me = self.me.clone();
        let app = self.app.clone();
        Updater::check_async(move |result| {
            // The C# continuation ran even when the window had closed meanwhile (SetBusy then did nothing).
            let form = me.upgrade();
            match result {
                Ok(pending) => {
                    if let Some(app) = app.upgrade() {
                        app.settings.borrow_mut().last_update_check = DateTime::utc_now();
                    }
                    let Some(f) = form else { return };
                    *f.pending.borrow_mut() = pending.clone();
                    let status = match &pending {
                        None => L::f("UpToDate", &[&Updater::current_text()]),
                        Some(rel) => L::f("UpdateAvailable", &[&rel.version.to_string()]),
                    };
                    f.set_busy(false, &status, None);
                    f.lbl_update.base().set_cursor(if pending.is_some() { Cursor::Hand } else { Cursor::Default });
                    f.lbl_update.base().set_fore_color(Some(if pending.is_some() { f.t.accent() } else { f.t.dim() }));
                    f.busy.set(false);
                }
                Err(_) => {
                    let Some(f) = form else { return };
                    f.set_busy(false, &L::t("UpdateCheckFailed"), None);
                    f.busy.set(false);
                }
            }
        });
    }
    /// Installs a pending update (snapshot first; exits the app when the new version started).
    pub(crate) fn install_async(&self, rel: Release) {
        if self.busy.get() {
            return;
        }
        self.busy.set(true);
        // No fallback snapshot, no update. C#'s exception ended InstallAsync here with `busy` still set.
        if !self.app().before_update() {
            return;
        }
        let ver = rel.version.to_string();
        let me = self.me.clone();
        let v = ver.clone();
        let progress = crate::forms::app::Progress::new(move |p: UpdateProgress| {
            let Some(f) = me.upgrade() else { return };
            if p.verifying {
                f.set_busy(true, &L::t("UpdateVerifying"), None);
            } else {
                let amount = if p.total > 0 { format!("{} / {}", L::size(p.done), L::size(p.total)) } else { L::size(p.done) };
                let fraction = if p.total > 0 { Some(p.done as f64 / p.total as f64) } else { None };
                f.set_busy(true, &L::f("UpdateDownloading", &[&v, &amount]), fraction);
            }
        });
        let me = self.me.clone();
        let app = self.app.clone();
        let page = rel.page_url.clone();
        Updater::install_async(rel, Some(progress), move |ok| {
            let form = me.upgrade();
            if ok {
                if let Some(f) = &form {
                    f.set_busy(true, &L::f("UpdateRestarting", &[&ver]), Some(1.0));
                }
                if let Some(app) = app.upgrade() {
                    app.exit_thread();
                }
                return;
            }
            if let Some(f) = &form {
                f.set_busy(false, &L::t("UpdateFailed"), None);
            }
            Updater::open_page(&page);
            if let Some(f) = &form {
                f.busy.set(false);
            }
        });
    }
    /// Shows or hides the progress bar and sets the status (ignored once the window is gone).
    pub(crate) fn set_busy(&self, on: bool, status: &str, fraction: Option<f64>) {
        if self.base.is_disposed() {
            return;
        }
        let bar = ctl(&self.update_bar);
        let check = ctl(&self.btn_check);
        // The flow they sit in closes up around whichever is hidden.
        let relayout = own_visible(&bar) != on || own_visible(&check) == on;
        self.update_bar.base().set_visible(on);
        if !on {
            self.select_next_if_focused(self.update_bar.base());
        }
        self.btn_check.base().set_visible(!on);
        if on {
            // "Check now" usually has the focus here (a click focuses it): it goes on to the bar, as in C#.
            self.select_next_if_focused(self.btn_check.base());
        }
        self.update_bar.set_value(fraction);
        self.lbl_update.base().set_text(status);
        self.lbl_update.base().set_fore_color(Some(self.t.dim()));
        if relayout {
            self.layout();
        }
    }
    pub(crate) fn build_about(&self) {
        let name = make_label(&L::t("AppName"), false, Some(FontSpec::points("Segoe UI Semibold", 13.0)), 0, Padding::new(0, 0, 0, 4));
        let ver = make_label(&L::f("Version", &[&Updater::current_text()]), true, None, 0, Padding::new(0, 0, 0, 8));
        let text = make_label(&L::t("AboutText"), false, None, 490, Padding::new(0, 0, 0, 8));
        let copy = make_label("MIT License, medovanx", true, None, 0, LABEL_MARGIN);
        let title = L::t("About");
        let card = self.card(&title, "\u{E946}", vec![name.as_control(), ver.as_control(), text.as_control(), copy.as_control()]);
        self.add_page("\u{E946}", &title, vec![ctl(&card)]);
    }
    /// The hover delays only matter with hover-to-peek on.
    pub(crate) fn sync_enabled(&self) {
        let on = self.tgl_peek.checked();
        self.num_hover.base().set_enabled(on);
        self.num_leave.base().set_enabled(on);
    }
    /// Writes the choices into `app.settings` (desktop menu entry through UAC when it changed), applies them, closes.
    pub(crate) fn save(&self) {
        let app = self.app();
        let language = match self.cmb_lang.selected_index() {
            1 => "en",
            2 => "ar",
            _ => "",
        };
        let startup = self.tgl_startup.checked();
        {
            let mut s = app.settings.borrow_mut();
            s.language = language.to_string();
            s.start_with_windows = startup;
        }
        let want_menu = self.tgl_desktop_menu.checked();
        if want_menu != DesktopMenu::installed() {
            // Machine-wide, so Windows asks for admin rights; if refused, it stays as it was.
            if !DesktopMenu::set(want_menu) {
                dialogs::message_box(
                    Some(self.base.handle()),
                    &L::t("DesktopMenuFailed"),
                    &L::t("AppName"),
                    MessageBoxButtons::Ok,
                    MessageBoxIcon::Warning,
                    MessageBoxDefaultButton::Button1,
                    L::ar(),
                );
            }
        }
        let menu = DesktopMenu::installed();
        let (grid, draw, slots) = (self.tgl_grid.checked(), self.tgl_draw.checked(), self.tgl_slots.checked());
        let double_click = self.tgl_double_click.checked();
        let opacity = self.num_opacity.value() as i32;
        let tint = self.swatches.value();
        let radius = self.num_radius.value() as i32;
        let lines = self.num_lines.value() as i32;
        let align = self.seg_align.selected();
        let icon_size = self.seg_size.selected();
        let (peek, animate) = (self.tgl_peek.checked(), self.tgl_animate.checked());
        let (hover, leave) = (self.num_hover.value() as i32, self.num_leave.value() as i32);
        let check = self.tgl_auto_check.checked();
        let (grid_changed, draw_changed, slots_changed) = {
            let mut s = app.settings.borrow_mut();
            s.desktop_menu = menu;
            s.double_click_hides = double_click;
            let changed = (s.align_to_grid != grid, s.draw_desktop != draw, s.show_grid_slots != slots);
            s.opacity = opacity;
            s.tint = tint;
            s.corner_radius = radius;
            s.label_lines = lines;
            s.title_align = TitleAlign::ALL.get(align as usize).copied().unwrap_or_default();
            s.default_icon_size = IconSize::ALL.get(icon_size as usize).copied().unwrap_or_default();
            s.hover_to_peek = peek;
            s.animate_roll = animate;
            s.hover_delay_ms = hover;
            s.leave_delay_ms = leave;
            s.check_updates = check;
            s.migrate_in_place();
            changed
        };
        if grid_changed {
            app.set_align_to_grid(grid);
        }
        if draw_changed {
            app.set_draw_desktop(draw);
        }
        if slots_changed {
            app.set_show_grid_slots(slots);
        }
        app.apply_settings();
        self.base.close();
    }
    /// C# `Combo(width)`.
    pub(crate) fn combo(width: i32) -> Rc<ThemedCombo> {
        let c = ThemedCombo::new();
        c.base().set_width(width);
        set_node(&ctl(&c), Node { margin: MARGIN, kind: Kind::Fixed(Size::new(width, 30)) });
        c
    }
    /// C# `Num(min, max)`: width 120, increment 1, no decimals.
    pub(crate) fn num(min: i32, max: i32) -> Rc<ThemedNumber> {
        let n = ThemedNumber::new();
        n.set_minimum(min as f64);
        n.set_maximum(max as f64);
        n.set_decimal_places(0);
        n.base().set_width(120);
        n.set_increment(1.0);
        set_node(&ctl(&n), Node { margin: MARGIN, kind: Kind::Fixed(Size::new(120, 30)) });
        n
    }
    /// A titled card holding rows.
    pub(crate) fn card(&self, title: &str, glyph: &str, rows: Vec<Rc<dyn Control>>) -> Rc<Section> {
        let sec = Section::new(title);
        sec.set_glyph(glyph);
        sec.set_theme(self.t);
        sec.base().set_right_to_left(Some(self.rtl));
        let stack = Panel::new();
        stack.base().set_right_to_left(Some(self.rtl));
        for r in &rows {
            stack.base().add_child(r);
        }
        let items = rows.iter().map(Rc::downgrade).collect();
        set_node(&stack.as_control(), Node { margin: MARGIN, kind: Kind::Stack { items, width: Some(494) } });
        sec.base().add_child(&stack.as_control());
        set_node(&ctl(&sec), Node { margin: MARGIN, kind: Kind::Card(Rc::downgrade(&stack.as_control())) });
        sec
    }
    /// Label on the near side, control on the far side.
    pub(crate) fn row(label: &str, c: Rc<dyn Control>) -> Rc<Panel> {
        let p = Panel::new();
        let height = 36.max(logical_height(&c) + 8);
        let l = make_label(label, false, None, 300, LABEL_MARGIN);
        let m = node_of(&c).margin;
        set_margin(&c, Padding::new(0, m.top, 0, m.bottom));
        p.base().add_child(&l.as_control());
        p.base().add_child(&c);
        set_node(
            &p.as_control(),
            Node { margin: Padding::EMPTY, kind: Kind::Row { height, label: Rc::downgrade(&l), ctrl: Rc::downgrade(&c) } },
        );
        p
    }
    /// Controls side by side, vertically centred.
    pub(crate) fn flow(cs: Vec<Rc<dyn Control>>) -> Rc<Panel> {
        let p = Panel::new();
        let tallest = cs.iter().map(logical_height).max().unwrap_or(0);
        let last = cs.len().saturating_sub(1);
        for (i, c) in cs.iter().enumerate() {
            let top = (tallest - logical_height(c)) / 2;
            set_margin(c, Padding::new(0, top, if i < last { 8 } else { 0 }, 0));
            p.base().add_child(c);
        }
        set_node(&p.as_control(), Node { margin: Padding::new(0, 4, 0, 4), kind: Kind::Flow(cs.iter().map(Rc::downgrade).collect()) });
        p
    }
}

impl Control for SettingsForm {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    /// Enter through `IsDialogMessage`: with no default-button id it sends WM_COMMAND IDOK with the focused control as
    /// lParam. WinForms' ProcessDialogKey clicked the focused button (the default button follows focus), else the
    /// AcceptButton (Save), also from a toggle, the combo or ThemedNumber's text box (whose typed text is then not
    /// committed). The default handling would hand IDOK to a focused non-button and nothing would happen.
    fn wnd_proc(&self, m: &mut Message) -> bool {
        if m.msg == WM_ACTIVATE {
            return self.on_activate(m);
        }
        if m.msg != WM_COMMAND || (m.wparam.0 & 0xFFFF) as i32 != IDOK.0 || m.lparam.0 == 0 {
            return false;
        }
        let focused = control_from_hwnd(HWND(m.lparam.0 as *mut _));
        if focused.as_ref().is_some_and(|c| (**c).downcast_ref::<ThemedButton>().is_some()) {
            return false;
        }
        perform_click(&*self.btn_save);
        m.result = LRESULT(0);
        true
    }
    /// Rounded corners, dark caption when dark, caption colour = Window.
    fn on_handle_created(&self) {
        let h = self.base.handle();
        Native::round_corners(h, self.t.dark, true);
        // DWMWA_CAPTION_COLOR
        Native::dwm_set_int(h, 35, self.t.window().to_colorref() as i32);
        // WinForms gave the caption the icon's small frame.
        if let Some(small) = Icon::app_small() {
            unsafe { SendMessageW(h, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(small.handle().0 as isize))) };
            self.icons.borrow_mut().push(small);
        }
    }
    /// Re-lays the pages out at the new scale (C# AutoScaleMode.Dpi).
    fn on_dpi_changed(&self, _old_dpi: u32, _new_dpi: u32) {
        // After Windows has moved the window to its suggested rectangle and the children have their new DPI.
        let me = self.me.clone();
        crate::forms::invoke(move || {
            let Some(f) = me.upgrade() else { return };
            if !f.base.is_handle_created() {
                return;
            }
            let s = f.base.scale();
            f.base.set_client_size(Size::new(sc(780, s), sc(560, s)));
            f.layout();
        });
    }
}

/// Sidebar: brand header and page list with an accent selection pill.
pub struct NavList {
    pub(crate) base: ControlBase,
    pub(crate) items: Vec<(String, String)>,
    pub(crate) t: Theme,
    pub(crate) selected: Cell<i32>,
    pub(crate) hover: Cell<i32>,
    /// C# `SelectedChanged` (a click on a page).
    pub selected_changed: Event<i32>,
}

impl NavList {
    pub fn new(items: Vec<(String, String)>, t: Theme) -> Rc<NavList> {
        Rc::new_cyclic(|me: &Weak<NavList>| {
            let base = ControlBase::new(me.clone());
            base.set_resize_redraw(true);
            base.set_cursor(Cursor::Hand);
            // A WinForms Control is Selectable with TabStop on by default: Tab stops here (no key handling, as C#).
            base.set_tab_stop(true);
            NavList { base, items, t, selected: Cell::new(0), hover: Cell::new(-1), selected_changed: Event::new() }
        })
    }
    /// Sets the selection and repaints (no event).
    pub fn set_selected(&self, i: i32) {
        self.selected.set(i);
        self.base.invalidate();
    }
    pub(crate) fn s(&self) -> f32 {
        self.base.scale()
    }
    /// Page `i`'s row: (10, 112 + 44 i, W - 20, 40) logical.
    pub(crate) fn item(&self, i: i32) -> Rect {
        let s = self.s();
        Rect::new((10.0 * s) as i32, ((112 + i * 44) as f32 * s) as i32, self.base.width() - (20.0 * s) as i32, (40.0 * s) as i32)
    }
}

impl Control for NavList {
    fn base(&self) -> &ControlBase {
        &self.base
    }
    fn on_mouse_move(&self, e: &MouseEventArgs) {
        let h = (0..self.items.len() as i32).find(|&i| self.item(i).contains(e.location())).unwrap_or(-1);
        if h != self.hover.get() {
            self.hover.set(h);
            self.base.invalidate();
        }
    }
    fn on_mouse_leave(&self) {
        self.hover.set(-1);
        self.base.invalidate();
    }
    fn on_mouse_click(&self, e: &MouseEventArgs) {
        for i in 0..self.items.len() as i32 {
            if self.item(i).contains(e.location()) {
                self.selected.set(i);
                self.base.invalidate();
                self.selected_changed.raise(&i);
            }
        }
    }
    fn on_paint(&self, e: &mut PaintEventArgs) {
        let t = self.t;
        let g = &mut *e.graphics;
        g.set_smoothing_mode(SmoothingMode::AntiAlias);
        let rtl = self.base.right_to_left();
        let s = self.s();
        let (w, h) = (self.base.width(), self.base.height());
        let dpi = self.base.device_dpi();

        // Brand header: the icon's gradient with the shelves mark.
        let head = Rect::new(0, 0, w, (92.0 * s) as i32);
        g.fill_rect(
            &LinearGradientBrush::new(head.to_rectf(), Art::BRAND_LIGHT, Art::BRAND_DARK, LinearGradientMode::ForwardDiagonal),
            head,
        );
        let below = if t.dark { Color::from_rgb(26, 28, 28) } else { Color::from_rgb(236, 239, 238) };
        g.fill_rect(&SolidBrush::new(below), Rect::new(0, head.bottom(), w, h - head.bottom()));

        let gs = (32.0 * s) as i32;
        let gx = if rtl { w - (18.0 * s) as i32 - gs } else { (18.0 * s) as i32 };
        Art::mark(g, RectF::new(gx as f32, (head.height - gs) as f32 / 2.0, gs as f32, gs as f32), Color::WHITE);
        let text_rect = if rtl {
            Rect::new((10.0 * s) as i32, 0, gx - (20.0 * s) as i32, head.height)
        } else {
            Rect::new(gx + gs + (12.0 * s) as i32, 0, w - gx - gs - (22.0 * s) as i32, head.height)
        };
        let tf = TextFormatFlags::VERTICAL_CENTER
            | if rtl { TextFormatFlags::RIGHT | TextFormatFlags::RIGHT_TO_LEFT } else { TextFormatFlags::LEFT };
        let f_name = FontSpec::points("Segoe UI Semibold", 12.0).resolve(dpi);
        let f_ver = FontSpec::points("Segoe UI", 8.5).resolve(dpi);
        TextRenderer::draw_text_on(
            g,
            &L::t("AppName"),
            &f_name,
            Rect::new(text_rect.x, text_rect.y - (9.0 * s) as i32, text_rect.width, text_rect.height),
            Color::WHITE,
            None,
            tf,
        );
        TextRenderer::draw_text_on(
            g,
            &format!("v{}", Updater::current_text()),
            &f_ver,
            Rect::new(text_rect.x, text_rect.y + (12.0 * s) as i32, text_rect.width, text_rect.height),
            Color::from_rgb(220, 226, 255),
            None,
            tf,
        );

        let f_item = FontSpec::points("Segoe UI", 10.0).resolve(dpi);
        let f_item_b = FontSpec::points("Segoe UI Semibold", 10.0).resolve(dpi);
        let (selected, hover) = (self.selected.get(), self.hover.get());
        for (i, (glyph, title)) in self.items.iter().enumerate() {
            let i = i as i32;
            let r = self.item(i);
            if i == selected || i == hover {
                let p = Art::round_rect(r.to_rectf(), 6.0 * s);
                let c = if i == selected {
                    Color::with_alpha(if t.dark { 44 } else { 30 }, t.accent())
                } else {
                    Color::with_alpha(if t.dark { 22 } else { 14 }, t.text())
                };
                g.fill_path(&SolidBrush::new(c), &p);
            }
            if i == selected {
                let bar = Rect::new(
                    if rtl { r.right() - (3.0 * s) as i32 } else { r.left() },
                    r.top() + (11.0 * s) as i32,
                    (3.0 * s) as i32,
                    r.height - (22.0 * s) as i32,
                );
                g.fill_rect(&SolidBrush::new(t.accent()), bar);
            }
            let ix = if rtl { r.right() - (40.0 * s) as i32 } else { r.left() + (12.0 * s) as i32 };
            let ir = Rect::new(ix, r.top(), (28.0 * s) as i32, r.height);
            Art::glyph_centered(g, glyph, 15.0 * s, ir.to_rectf(), if i == selected { t.accent() } else { t.dim() });
            let lr = if rtl {
                Rect::new(r.left() + (8.0 * s) as i32, r.top(), r.width - (56.0 * s) as i32, r.height)
            } else {
                Rect::new(r.left() + (48.0 * s) as i32, r.top(), r.width - (56.0 * s) as i32, r.height)
            };
            let font = if i == selected { &f_item_b } else { &f_item };
            TextRenderer::draw_text_on(g, title, font, lr, t.text(), None, tf | TextFormatFlags::END_ELLIPSIS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_centre_and_mirror() {
        // A 494 x 38 row: a 66 x 17 label (margins 3, 0, 3, 0) and a 220 x 30 combo (margins 0, 3, 0, 3).
        let (lm, cm) = (Padding::new(3, 0, 3, 0), Padding::new(0, 3, 0, 3));
        let (lz, cz) = (Size::new(66, 17), Size::new(220, 30));
        assert_eq!(row_positions(494, 38, lz, lm, cz, cm, false), (3, 10, 274, 4));
        assert_eq!(row_positions(494, 38, lz, lm, cz, cm, true), (425, 10, 0, 4));
        // A label taller than the row grows the row (both stay centred in it).
        assert_eq!(row_positions(494, 36, Size::new(100, 40), lm, Size::new(44, 22), cm, false), (3, 0, 450, 9));
    }

    #[test]
    fn flows_place_side_by_side_and_reverse_in_rtl() {
        let items = [(Size::new(90, 30), Padding::new(0, 0, 8, 0)), (Size::new(400, 30), Padding::new(0, 0, 0, 0))];
        let (at, size) = flow_positions(&items, false);
        assert_eq!(at, vec![Point::new(0, 0), Point::new(98, 0)]);
        assert_eq!(size, Size::new(498, 30));
        let (at, _) = flow_positions(&items, true);
        assert_eq!(at, vec![Point::new(408, 0), Point::new(0, 0)]);
    }

    #[test]
    fn stacks_go_top_down_with_margins() {
        // A page: heading (margins 2, 0, 0, 12) and a card (0, 0, 0, 12) in a 530 wide page.
        let items = [(Size::new(120, 31), Padding::new(2, 0, 0, 12)), (Size::new(526, 169), Padding::new(0, 0, 0, 12))];
        let (at, size) = stack_positions(&items, Some(530), false);
        assert_eq!(at, vec![Point::new(2, 0), Point::new(0, 43)]);
        assert_eq!(size, Size::new(530, 224));
        let (at, _) = stack_positions(&items, Some(530), true);
        assert_eq!(at, vec![Point::new(408, 0), Point::new(4, 43)]);
        // Auto width: the widest with its margins.
        let (_, size) = stack_positions(&items, None, false);
        assert_eq!(size.width, 526);
    }

    /// Paints a control without a window (no parent: backdrops fall back) into a bitmap of its size.
    fn render(c: &dyn Control) -> crate::gfx::Bitmap {
        crate::gfx::startup();
        let z = c.base().size();
        let bmp = crate::gfx::Bitmap::new(z.width, z.height);
        {
            let mut g = crate::gfx::Graphics::from_image(&bmp);
            let mut e = PaintEventArgs { graphics: &mut g };
            c.on_paint_background(&mut e);
            c.on_paint(&mut e);
        }
        if let Ok(dir) = std::env::var("SHELVES_CONTROL_SHOTS") {
            let name = std::any::type_name_of_val(c).rsplit("::").next().unwrap_or("control").to_string();
            bmp.save_png(&std::path::Path::new(&dir).join(format!("{name}-{}x{}.png", z.width, z.height)));
        }
        bmp
    }

    #[test]
    fn controls_paint_their_parts() {
        let t = Theme::new(true);
        let nav = NavList::new(vec![(Art::ICON_SETTINGS.into(), "General".into()), ("\u{E790}".into(), "Appearance".into())], t);
        nav.base().set_size(Size::new(210, 560));
        let bmp = render(&*nav);
        // The brand gradient on top, the list background below.
        assert_eq!(bmp.get_pixel(5, 300), Color::from_rgb(26, 28, 28));
        assert!(bmp.get_pixel(5, 5).b > 200);

        let sec = Section::new("General");
        sec.set_theme(t);
        sec.set_glyph(Art::ICON_SETTINGS);
        sec.base().set_size(Size::new(526, 169));
        let bmp = render(&*sec);
        assert_eq!(bmp.get_pixel(200, 100), t.surface());

        let tg = ToggleSwitch::new();
        tg.set_theme(t);
        tg.set_checked(true);
        let bmp = render(&*tg);
        assert_eq!(bmp.get_pixel(8, 11), t.accent_fill());

        let seg = Segmented::new(&["Small", "Medium", "Large"]);
        seg.set_theme(t);
        seg.base().set_width(260);
        seg.set_selected(1);
        let bmp = render(&*seg);
        assert_eq!(bmp.get_pixel(95, 17).r, t.accent_fill().r);

        let sw = SwatchPicker::new();
        sw.set_theme(t);
        sw.set_value("#145a5a");
        assert_eq!(sw.value(), "#145A5A");
        let bmp = render(&*sw);
        assert_eq!(bmp.get_pixel(3 * 26 + 13, 13), Color::from_rgb(0x14, 0x5A, 0x5A));

        let n = ThemedNumber::new();
        n.set_theme(t);
        n.base().set_width(120);
        n.on_layout();
        n.set_value(45.0);
        assert_eq!(n.text.base().text(), "45");
        render(&*n);

        let ib = IconButton::new();
        ib.set_theme(t);
        ib.set_glyph(Art::ICON_OPEN);
        ib.base().set_size(Size::new(150, 32));
        ib.base().set_text("GitHub");
        render(&*ib);

        let b = ThemedButton::new();
        b.base().set_size(Size::new(110, 34));
        b.base().set_text("Save");
        Styler::primary(&b, t);
        let bmp = render(&*b);
        assert_eq!(bmp.get_pixel(5, 5), t.accent_fill());

        let bar = ProgressLine::new();
        bar.set_theme(t);
        bar.set_value(Some(0.5));
        let bmp = render(&*bar);
        assert_eq!(bmp.get_pixel(50, 16), t.accent());
    }

    #[test]
    fn scaling_truncates_like_the_csharp() {
        assert_eq!(sc(3, 1.5), 4);
        assert_eq!(sc(494, 1.25), 617);
        assert_eq!(sc_size(Size::new(780, 560), 1.5), Size::new(1170, 840));
    }
}
