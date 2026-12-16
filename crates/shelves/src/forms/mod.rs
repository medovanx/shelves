//! The WinForms replacement: just what the C# app used, with the same behaviour.
//!
//! | C#                                              | here                                                       |
//! |-------------------------------------------------|------------------------------------------------------------|
//! | `Application.Run` / `ExitThread` / `DoEvents`   | [`app::run`], [`app::exit`], [`app::do_events`]            |
//! | `Control.BeginInvoke` (UI thread)               | [`app::invoke`] (always deferred, FIFO)                     |
//! | `invoker.BeginInvoke` from a worker thread      | [`app::ui_sender`]`().send(..)`                            |
//! | `await Task.Run(..)` / `Progress<T>`            | [`app::spawn`], [`app::Progress`]                          |
//! | `Control`, `Form`, `NativeWindow`               | [`Control`] trait + [`ControlBase`] ([`control`]), [`Form`] |
//! | `TextBox`, `Label`, `Panel`                     | [`TextBox`], [`Label`], [`Panel`]                          |
//! | `System.Windows.Forms.Timer`                    | [`Timer`]                                                  |
//! | `event Action<T>` / `Func<T,R>` property        | [`Event`], [`Callback`]                                    |
//! | `ContextMenuStrip` + `ToolStripRenderer`        | [`ContextMenu`], [`MenuItem`], [`MenuRenderer`] ([`menu`]) |
//! | `ToolStripDropDown` hosting a control           | [`PopupHost`]                                              |
//! | `NotifyIcon`                                    | [`NotifyIcon`]                                             |
//! | `Screen`, `DeviceDpi`                           | [`Screen`], [`screen`]                                     |
//! | `Keys`, `MouseButtons`, event args, `Cursors`   | [`keys`]                                                   |
//! | `AllowDrop` + `OnDrag*`                         | [`dragdrop::register`] + [`DropTarget`]                    |
//! | `MessageBox`, file/folder/colour dialogs        | [`dialogs`]                                                |
//! | `Clipboard.SetText`                             | [`clipboard::set_text`]                                    |
//! | `SystemEvents`                                  | [`system_events`]                                          |

pub mod app;
pub mod clipboard;
pub mod control;
pub mod dialogs;
pub mod dragdrop;
pub mod event;
pub mod form;
pub mod keys;
pub mod label;
pub mod menu;
pub mod popup;
pub mod screen;
pub mod system_events;
pub mod textbox;
pub mod timer;
pub mod tray;

pub use app::{guard, invoke};
pub use control::{
    Control, ControlBase, CreateParams, FontSpec, Message, PaintEventArgs, child_controls, control_from_hwnd, perform_click,
};
pub use dragdrop::{DragEventArgs, DropTarget};
pub use event::{Callback, Event};
pub use form::Form;
pub use keys::{
    Cursor, KeyEventArgs, KeyPressEventArgs, Keys, MouseButtons, MouseEventArgs, SystemInformation, cursor_position, modifier_keys,
};
pub use label::{ContentAlignment, Label, Panel};
pub use menu::{ContextMenu, MenuItem};
pub use popup::PopupHost;
pub use screen::Screen;
pub use system_events::UserPreferenceCategory;
pub use textbox::{HorizontalAlignment, TextBox};
pub use timer::Timer;
pub use tray::{NotifyIcon, ToolTipIcon};
