//! The shelf menu (themed, `ThemedMenuRenderer::menu`), colour/opacity submenus, pin,
//! sort, icon size, portals and the rename boxes.

use crate::desktop::ShellOps;
use crate::forms::dialogs::{choose_color, pick_folder};
use crate::forms::{Control, CreateParams, FontSpec, Form, HorizontalAlignment, Keys, MenuItem, TextBox};
use crate::gfx::{Color, Point, Rect, Size};
use crate::interop::native::Native;
use crate::localization::strings::L;
use crate::ui::controls::themed_menu_renderer::ThemedMenuRenderer;
use crate::ui::shelf::shelf_item::{IconCache, ShelfItem};
use crate::ui::shelf::shelf_window::ShelfWindow;
use crate::ui::styling::art::Art;
use shelves_core::geometry::Edge;
use shelves_core::model::{Colors, IconSize, SortBy};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW;

/// A shelf window's menu state (the window embeds it as `menu`).
pub struct MenuState {
    /// The open rename box (an owned borderless form with a TextBox).
    pub(crate) rename_box: RefCell<Option<Rc<Form>>>,
}

impl MenuState {
    pub fn new() -> MenuState {
        MenuState { rename_box: RefCell::new(None) }
    }
}

impl Default for MenuState {
    fn default() -> Self {
        MenuState::new()
    }
}

/// C# `Path.GetFileName(path.TrimEnd('\\'))`, or the whole path when that is empty (a drive root): a portal's title.
fn portal_title(path: &str) -> String {
    let trimmed = path.trim_end_matches('\\');
    // .NET's GetFileName: the text after the last separator, but never inside the root ("C:", "\\server\share").
    let root = path_root_len(trimmed);
    let start = match trimmed.rfind(['\\', '/']) {
        Some(i) if i + 1 > root => i + 1,
        _ => root,
    };
    let name = &trimmed[start..];
    if name.is_empty() { path.to_string() } else { name.to_string() }
}

/// The length of a Windows path's root, as .NET's `Path.GetPathRoot`: "C:" or "C:\" for a drive, "\\server\share" for
/// a UNC path, "\" for a rooted path, else 0.
fn path_root_len(p: &str) -> usize {
    let b = p.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return if b.len() >= 3 && sep(b[2]) { 3 } else { 2 };
    }
    if b.len() >= 2 && sep(b[0]) && sep(b[1]) {
        // "\\server\share": up to (not including) the separator after the share name.
        let mut i = 2;
        let mut parts = 0;
        while i < b.len() {
            if sep(b[i]) {
                parts += 1;
                if parts == 2 {
                    return i;
                }
            }
            i += 1;
        }
        return b.len();
    }
    if !b.is_empty() && sep(b[0]) { 1 } else { 0 }
}

/// The selection a rename box starts with, in UTF-16 units: the name before its last dot (as Explorer selects it), or
/// everything (`None`) for titles and names without one.
fn base_name_end(text: &str, center: bool) -> Option<i32> {
    if center {
        return None;
    }
    let dot = text.rfind('.')?;
    let units = text[..dot].encode_utf16().count() as i32;
    if units > 0 { Some(units) } else { None }
}

/// A menu item that runs `click` on the window (held weakly).
fn item(w: &ShelfWindow, text: &str, glyph: Option<&str>, check: bool, click: impl Fn(&ShelfWindow) + 'static) -> MenuItem {
    let me = w.me.clone();
    let mut it = MenuItem::new(text).checked(check).on_click(move || {
        if let Some(w) = me.upgrade() {
            click(&w);
        }
    });
    if let Some(g) = glyph {
        it = it.glyph(g);
    }
    it
}

/// A submenu with a glyph.
fn sub(text: &str, glyph: &str, children: Vec<MenuItem>) -> MenuItem {
    MenuItem::new(text).glyph(glyph).submenu(children)
}

impl ShelfWindow {
    /// The shelf's own menu (title right-click).
    pub(crate) fn show_shelf_menu(&self, screen: Point) {
        let (pinned, rolled, edge, sort, size, portal) =
            self.read_model(|m| (m.pinned, m.rolled, m.edge, m.sort, m.icon_size, m.portal_ref().is_some()));
        let mut m = ThemedMenuRenderer::menu(self.th(), L::ar());

        m.add(item(self, &L::t("Rename"), Some(Art::ICON_RENAME), false, |w| w.begin_title_rename()));
        if !pinned {
            // C# `SetRolled(!Model.Rolled)`: the state when clicked.
            m.add(item(self, &L::t(if rolled { "Unroll" } else { "RollUp" }), Some(Art::ICON_ROLL), false, |w| {
                let rolled = w.read_model(|m| m.rolled);
                w.set_rolled(!rolled);
            }));
        }
        m.add(item(self, &L::t("PinOpen"), Some(Art::ICON_PIN), pinned, |w| w.toggle_pin()));
        let dock = |text: &str, e: Edge| item(self, &L::t(text), None, edge == e, move |w| w.dock_to(e));
        m.add(sub(
            &L::t("Dock"),
            Art::ICON_DOCK,
            vec![
                dock("DockLeft", Edge::Left),
                dock("DockTop", Edge::Top),
                dock("DockRight", Edge::Right),
                dock("DockBottom", Edge::Bottom),
                MenuItem::separator(),
                dock("Undock", Edge::None),
            ],
        ));
        m.add(MenuItem::separator());
        let by = |text: &str, s: SortBy| item(self, &L::t(text), None, sort == s, move |w| w.set_sort(s));
        m.add(sub(
            &L::t("Sort"),
            Art::ICON_SORT,
            vec![by("SortNone", SortBy::None), by("SortName", SortBy::Name), by("SortType", SortBy::Type), by("SortDate", SortBy::Date)],
        ));
        let sized = |text: &str, s: IconSize| item(self, &L::t(text), None, size == s, move |w| w.set_icon_size(s));
        m.add(sub(
            &L::t("IconSize"),
            Art::ICON_SIZE,
            vec![sized("SizeSmall", IconSize::Small), sized("SizeMedium", IconSize::Medium), sized("SizeLarge", IconSize::Large)],
        ));
        m.add(self.color_menu());
        m.add(self.opacity_menu());
        m.add(MenuItem::separator());
        if !portal {
            m.add(item(self, &L::t("MakePortal"), Some(Art::ICON_FOLDER), false, |w| w.choose_portal()));
        } else {
            m.add(item(self, &L::t("OpenFolder"), Some(Art::ICON_OPEN), false, |w| {
                let portal = w.read_model(|m| m.portal_ref().map(str::to_string));
                if let Some(p) = portal {
                    ShellOps::open(w.base.handle(), &p);
                }
            }));
            m.add(item(self, &L::t("StopPortal"), Some(Art::ICON_FOLDER), false, |w| {
                w.with_model(|m| m.set_portal(None));
                let watcher = w.items.watcher.borrow_mut().take();
                drop(watcher);
                w.app().save_soon();
                w.load_items();
            }));
        }
        m.add(MenuItem::separator());
        m.add(item(self, &L::t("NewTab"), Some(Art::ICON_ADD), false, |w| w.add_tab()));
        m.add(item(self, &L::t("NewShelf"), Some(Art::ICON_ADD), false, |w| w.app().new_shelf_near(Some(w))));
        m.add(
            item(self, &L::t("DeleteShelf"), None, false, |w| w.app().delete_shelf(w))
                .fore_color(ThemedMenuRenderer::DANGER)
                .glyph_colored(Art::ICON_DELETE, ThemedMenuRenderer::DANGER),
        );

        self.input.menu_open.set(true);
        let me = self.me.clone();
        m.on_closed(move || {
            if let Some(w) = me.upgrade() {
                w.input.menu_open.set(false);
            }
        });
        m.show(screen);
    }
    /// The "Shelf colour" submenu.
    pub(crate) fn color_menu(&self) -> MenuItem {
        let tint = self.read_model(|m| m.tint.clone());
        let window = self.th().window();
        let theme_hex = Colors::to_hex(window.r as i32, window.g as i32, window.b as i32);
        let mut items = Vec::new();
        let add = |text: &str, hex: Option<String>, swatch: Option<Color>| {
            let check = tint == hex;
            let mut it = item(self, text, None, check, move |w| w.set_tint(hex.as_deref()));
            if let Some(c) = swatch {
                it = it.glyph_colored("\u{EA3B}", c); // a filled circle
            }
            it
        };
        items.push(add(&L::t("UseDefault"), None, None));
        items.push(MenuItem::separator());
        items.push(add(&L::t("ThemeColor"), Some(theme_hex.clone()), Some(window)));
        for p in Colors::PRESETS {
            let (r, g, b) = Colors::parse(Some(p.hex)).expect("preset colours parse");
            items.push(add(&L::t(&format!("Color{}", p.key)), Some(p.hex.to_string()), Some(Color::from_rgb(r, g, b))));
        }
        items.push(MenuItem::separator());
        let custom_checked = tint.as_deref().is_some_and(|t| !Colors::PRESETS.iter().any(|p| p.hex == t) && t != theme_hex);
        items.push(item(self, &L::t("CustomColor"), None, custom_checked, |w| {
            let initial = w.read_model(|m| Colors::parse(m.tint.as_deref())).map(|(r, g, b)| Color::from_rgb(r, g, b));
            w.input.menu_open.set(true);
            let chosen = choose_color(Some(w.base.handle()), initial, true, true);
            w.input.menu_open.set(false);
            if let Some(c) = chosen {
                w.set_tint(Some(&Colors::to_hex(c.r as i32, c.g as i32, c.b as i32)));
            }
        }));
        MenuItem::new(&L::t("ShelfColor")).glyph("\u{E790}").submenu(items)
    }
    /// The "Opacity" submenu.
    pub(crate) fn opacity_menu(&self) -> MenuItem {
        let own = self.read_model(|m| m.opacity);
        let all = self.app().settings.borrow().opacity;
        let mut items = vec![item(self, &format!("{}  ({}%)", L::t("UseDefault"), all), None, own.is_none(), |w| w.set_opacity(None))];
        items.push(MenuItem::separator());
        for v in [0, 20, 40, 60, 80, 100] {
            items.push(item(self, &format!("{v}%"), None, own == Some(v), move |w| w.set_opacity(Some(v))));
        }
        MenuItem::new(&L::t("ShelfOpacity")).glyph("\u{E706}").submenu(items)
    }
    pub(crate) fn set_tint(&self, hex: Option<&str>) {
        let tint = hex.map(|h| Colors::normalize(Some(h)));
        self.with_model(|m| m.tint = tint);
        self.app().save_soon();
        self.apply();
    }
    pub(crate) fn set_opacity(&self, v: Option<i32>) {
        self.with_model(|m| m.opacity = v);
        self.app().save_soon();
        self.apply();
    }
    pub(crate) fn toggle_pin(&self) {
        let (pinned, rolled) = self.with_model(|m| {
            m.pinned = !m.pinned;
            (m.pinned, m.rolled)
        });
        if pinned && rolled {
            self.set_rolled(false);
        }
        self.app().save_soon();
        self.apply();
    }
    pub(crate) fn set_sort(&self, s: SortBy) {
        self.with_model(|m| m.sort = s);
        self.app().save_soon();
        self.load_items();
    }
    pub(crate) fn set_icon_size(&self, s: IconSize) {
        self.with_model(|m| m.icon_size = s);
        self.app().save_soon();
        self.layout_items();
        self.apply();
    }
    /// Turns the shelf into a portal of a chosen folder (its desktop icons go back to the desktop).
    pub(crate) fn choose_portal(&self) {
        let title = L::t("MakePortal");
        let title = title.trim_end_matches('…');
        self.input.menu_open.set(true);
        let picked = pick_folder(Some(self.base.handle()), title);
        if let Some(path) = picked {
            let path = path.to_string_lossy().into_owned();
            // The shelf's own desktop icons go back to the desktop: a portal shows the folder instead.
            let names = self.with_model(|m| m.items().clone());
            let app = self.app();
            for n in names {
                app.layout.borrow_mut().unshelve(&n);
                app.keeper.unhide(&n, None);
            }
            self.with_model(|m| {
                m.set_portal(Some(path.clone()));
                if m.title.is_empty() {
                    m.title = portal_title(&path);
                }
            });
            app.save_soon();
            self.load_items();
        }
        self.input.menu_open.set(false);
    }

    // ---- Renaming ----------------------------------------------------------------------------------------------

    /// Opens the title for typing.
    pub(crate) fn begin_title_rename(&self) {
        if self.side_tab() {
            self.peek(true);
        }
        let open = self.open.get();
        let shift = self.content_shift(self.target());
        let t = self.title_rect(Size::new(open.w, open.h)).offset(shift.x, shift.y);
        let s = self.s();
        let title = self.read_model(|m| m.title.clone());
        let text = if !title.is_empty() { title } else { L::t("DefaultTitle") };
        let me = self.me.clone();
        self.show_rename_box(
            t.inflate(-((10.0 * s) as i32), -((4.0 * s) as i32)),
            &text,
            true,
            Box::new(move |name: String| {
                let Some(w) = me.upgrade() else { return };
                w.with_model(|m| m.title = name.trim().to_string());
                w.app().save_soon();
                w.apply();
            }),
        );
    }
    /// Renames an item through the shell.
    pub(crate) fn begin_rename(&self, it: &ShelfItem) {
        let shift = self.content_shift(self.target());
        let c = it.cell.offset(shift.x, shift.y - self.items.scroll.get());
        let s = self.s();
        let top = c.y + self.icon_px() + (8.0 * s) as i32;
        let r = Rect::new(c.x - (6.0 * s) as i32, top, c.width + (12.0 * s) as i32, (24.0 * s) as i32);
        let me = self.me.clone();
        let (name, label) = (it.name.clone(), it.label.clone());
        self.show_rename_box(
            r,
            &it.label,
            false,
            Box::new(move |new_name: String| {
                if new_name.is_empty() || new_name == label {
                    return;
                }
                let Some(w) = me.upgrade() else { return };
                let g = w.group(std::slice::from_ref(&name));
                if let Some(g) = &g
                    && ShellOps::rename(w.base.handle(), g, &new_name)
                {
                    IconCache::forget(Some(&name));
                    w.app().keeper.check();
                }
                drop(g);
            }),
        );
    }
    /// A borderless name box over a client rectangle: Enter or losing focus commits, Esc cancels; the base name is
    /// selected (not the extension) unless `center`.
    pub(crate) fn show_rename_box(&self, client: Rect, text: &str, center: bool, commit: Box<dyn Fn(String)>) {
        // Closing the box that is open commits it (it loses the focus).
        let old = self.menu.rename_box.borrow().clone();
        if let Some(old) = old {
            old.base().close();
        }
        let screen = self.base.rectangle_to_screen(client);
        let th = self.th();
        let s = self.s();

        // FormBorderStyle None, ShowInTaskbar false, StartPosition Manual, TopMost false, owned by the shelf.
        let f = Form::new(CreateParams::popup().with_ex_style(WS_EX_TOOLWINDOW));
        f.base().set_bounds(screen);
        f.base().set_back_color(Some(th.input()));
        f.base().set_owner(self.base.handle());

        // The C# picked Center in both branches of `center ? Center : Center`.
        let tb = TextBox::new(false, HorizontalAlignment::Center);
        tb.base().set_text(text);
        tb.set_font(FontSpec::points("Segoe UI", 9.5));
        tb.base().set_back_color(Some(th.input()));
        tb.base().set_fore_color(Some(th.text()));
        tb.base().set_right_to_left(Some(L::ar()));
        let height = tb.preferred_height();
        tb.base().set_bounds(Rect::new((4.0 * s) as i32, (screen.height - (18.0 * s) as i32) / 2, screen.width - (8.0 * s) as i32, height));
        f.base().add_child(&tb.as_control());

        // Finish(ok): once only; the text is read before the box goes.
        let done = Rc::new(Cell::new(false));
        let commit: Rc<dyn Fn(String)> = Rc::from(commit);
        let finish: Rc<dyn Fn(bool)> = {
            let me = self.me.clone();
            let (fw, tw) = (Rc::downgrade(&f), Rc::downgrade(&tb));
            let done = done.clone();
            Rc::new(move |ok: bool| {
                if done.replace(true) {
                    return;
                }
                let v = tw.upgrade().map(|t| t.base().text()).unwrap_or_default();
                if let Some(w) = me.upgrade() {
                    // C# `renameBox = null`; only while it is still this box (a newer box is never forgotten).
                    let mine = w.menu.rename_box.borrow().as_ref().is_some_and(|cur| std::ptr::eq(Rc::as_ptr(cur), fw.as_ptr()));
                    if mine {
                        let gone = w.menu.rename_box.borrow_mut().take();
                        drop(gone);
                    }
                }
                if let Some(f) = fw.upgrade() {
                    f.base().close();
                }
                if ok {
                    commit(v);
                }
            })
        };
        {
            let finish = finish.clone();
            tb.base().key_down.add(move |e| {
                if e.key_code() == Keys::Enter {
                    e.suppress();
                    finish(true);
                } else if e.key_code() == Keys::Escape {
                    e.suppress();
                    finish(false);
                }
            });
        }
        {
            let finish = finish.clone();
            tb.base().lost_focus.add(move |_| finish(true));
        }
        // The box this replaces (if any) is dropped after the cell is released.
        let replaced = self.menu.rename_box.replace(Some(f.clone()));
        drop(replaced);
        {
            let (fw, tw) = (Rc::downgrade(&f), Rc::downgrade(&tb));
            let dark = th.dark;
            let sel_end = base_name_end(text, center);
            f.base().shown.add(move |_| {
                let (Some(f), Some(tb)) = (fw.upgrade(), tw.upgrade()) else { return };
                Native::round_corners(f.base().handle(), dark, true);
                f.base().activate();
                tb.base().focus();
                // Select the name without its extension, as Explorer does.
                match sel_end {
                    Some(end) => tb.select(0, end),
                    None => tb.select_all(),
                }
            });
        }
        f.base().show();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_title_is_the_folder_name() {
        assert_eq!(portal_title(r"C:\Users\me\Documents"), "Documents");
        assert_eq!(portal_title(r"C:\Users\me\Documents\"), "Documents");
        assert_eq!(portal_title(r"\\server\share\Work"), "Work");
        // A drive root has no name of its own: the whole path.
        assert_eq!(portal_title(r"D:\"), r"D:\");
        // A share's root is a root too (.NET's GetFileName gives "" there).
        assert_eq!(portal_title(r"\\server\share"), r"\\server\share");
        assert_eq!(portal_title(r"\\server\share\"), r"\\server\share\");
    }

    #[test]
    fn rename_selects_the_base_name() {
        assert_eq!(base_name_end("report.docx", false), Some(6));
        assert_eq!(base_name_end("archive.tar.gz", false), Some(11));
        assert_eq!(base_name_end("README", false), None);
        assert_eq!(base_name_end(".gitignore", false), None);
        assert_eq!(base_name_end("report.docx", true), None);
        // UTF-16 units, as the edit control counts.
        assert_eq!(base_name_end("\u{1F600}a.txt", false), Some(3));
    }
}
