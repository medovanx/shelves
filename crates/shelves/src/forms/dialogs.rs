//! WinForms `MessageBox`, `OpenFileDialog`, `FolderBrowserDialog` (both the Vista `IFileOpenDialog`, as .NET uses) and
//! `ColorDialog` (`ChooseColorW`). All are modal: they run a nested message loop, so timers, invokes and hooks keep
//! running while they are up (see the reentrancy rule in `control`).

use crate::gfx::Color;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Controls::Dialogs::{CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};

/// C# `MessageBoxButtons`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MessageBoxButtons {
    Ok,
    OkCancel,
}

/// C# `MessageBoxIcon`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MessageBoxIcon {
    Question,
    Warning,
}

/// C# `MessageBoxDefaultButton`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MessageBoxDefaultButton {
    Button1,
    Button2,
}

/// C# `DialogResult`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogResult {
    None,
    Ok,
    Cancel,
    Yes,
    No,
}

/// C# `MessageBox.Show(owner, text, caption, buttons, icon, defaultButton, options)`. With no owner WinForms used the
/// active window, as this does. `rtl` adds `MB_RTLREADING | MB_RIGHT` (C# `RtlReading | RightAlign`).
pub fn message_box(
    owner: Option<HWND>,
    text: &str,
    caption: &str,
    buttons: MessageBoxButtons,
    icon: MessageBoxIcon,
    default_button: MessageBoxDefaultButton,
    rtl: bool,
) -> DialogResult {
    let mut style = match buttons {
        MessageBoxButtons::Ok => MB_OK,
        MessageBoxButtons::OkCancel => MB_OKCANCEL,
    };
    style |= match icon {
        MessageBoxIcon::Question => MB_ICONQUESTION,
        MessageBoxIcon::Warning => MB_ICONWARNING,
    };
    style |= match default_button {
        MessageBoxDefaultButton::Button1 => MB_DEFBUTTON1,
        MessageBoxDefaultButton::Button2 => MB_DEFBUTTON2,
    };
    if rtl {
        style |= MB_RTLREADING | MB_RIGHT;
    }
    let owner = owner.unwrap_or_else(|| unsafe { GetActiveWindow() });
    let r =
        unsafe { MessageBoxW(if owner.is_invalid() { None } else { Some(owner) }, &HSTRING::from(text), &HSTRING::from(caption), style) };
    match r {
        IDOK => DialogResult::Ok,
        IDCANCEL => DialogResult::Cancel,
        IDYES => DialogResult::Yes,
        IDNO => DialogResult::No,
        _ => DialogResult::None,
    }
}

/// C# `OpenFileDialog { Title, Filter, InitialDirectory }.ShowDialog()`; `filter` uses the .NET form
/// `"Label (*.xml;*.reg)|*.xml;*.reg"` (pairs separated by `|`). Returns the chosen file, or None.
pub fn open_file(owner: Option<HWND>, title: &str, filter: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = dlg.SetTitle(&HSTRING::from(title));
        let parts: Vec<&str> = filter.split('|').collect();
        let wides: Vec<(HSTRING, HSTRING)> =
            parts.chunks(2).filter(|c| c.len() == 2).map(|c| (HSTRING::from(c[0]), HSTRING::from(c[1]))).collect();
        let specs: Vec<COMDLG_FILTERSPEC> =
            wides.iter().map(|(n, s)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(s.as_ptr()) }).collect();
        if !specs.is_empty() {
            let _ = dlg.SetFileTypes(&specs);
        }
        if let Some(dir) = initial_dir
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir.as_os_str()), None)
        {
            let _ = dlg.SetFolder(&item);
        }
        if let Ok(opts) = dlg.GetOptions() {
            let _ = dlg.SetOptions(opts | FOS_FORCEFILESYSTEM);
        }
        dlg.Show(owner).ok()?;
        item_path(&dlg.GetResult().ok()?)
    }
}

/// C# `FolderBrowserDialog { Description, UseDescriptionForTitle = true, ShowNewFolderButton = true }.ShowDialog()`.
pub fn pick_folder(owner: Option<HWND>, title: &str) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = dlg.SetTitle(&HSTRING::from(title));
        if let Ok(opts) = dlg.GetOptions() {
            let _ = dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        }
        dlg.Show(owner).ok()?;
        item_path(&dlg.GetResult().ok()?)
    }
}

unsafe fn item_path(item: &IShellItem) -> Option<PathBuf> {
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

thread_local! {
    /// The dialog's 16 custom colours, kept for the session as WinForms kept `CustomColors` per dialog object.
    static CUSTOM: RefCell<[COLORREF; 16]> = const { RefCell::new([COLORREF(0x00FF_FFFF); 16]) };
}

/// C# `ColorDialog { FullOpen, AnyColor, Color }.ShowDialog(owner)`: the chosen colour, or None when cancelled.
pub fn choose_color(owner: Option<HWND>, initial: Option<Color>, full_open: bool, any_color: bool) -> Option<Color> {
    let mut custom = CUSTOM.with(|c| *c.borrow());
    let mut flags = CC_RGBINIT;
    if full_open {
        flags |= CC_FULLOPEN;
    }
    if any_color {
        flags |= CC_ANYCOLOR;
    }
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner.unwrap_or_default(),
        rgbResult: COLORREF(initial.unwrap_or(Color::BLACK).to_colorref()),
        lpCustColors: custom.as_mut_ptr(),
        Flags: flags,
        ..Default::default()
    };
    let ok = unsafe { ChooseColorW(&mut cc) }.as_bool();
    CUSTOM.with(|c| *c.borrow_mut() = custom);
    ok.then(|| Color::from_colorref(cc.rgbResult.0))
}
