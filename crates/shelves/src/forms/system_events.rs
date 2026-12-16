//! `Microsoft.Win32.SystemEvents`: session ending, display changes and user preference changes, delivered on the UI
//! thread from the hidden top-level message window (only top-level windows receive these broadcasts).
//!
//! Handlers run synchronously inside the window message, as .NET raised them on its broadcast window's thread;
//! the C# app deferred display and preference work with `BeginInvoke` itself, so do that in the handler
//! (`forms::app::invoke`). `SessionEnding` must stay synchronous (Windows may end the process right after).

use super::event::Event;
use std::rc::Rc;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// C# `UserPreferenceCategory`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum UserPreferenceCategory {
    Accessibility,
    Color,
    Desktop,
    General,
    Icon,
    Keyboard,
    Menu,
    Mouse,
    Policy,
    Power,
    Screensaver,
    Window,
    Locale,
    VisualStyle,
}

thread_local! {
    static SESSION_ENDING: Rc<Event<()>> = Rc::new(Event::new());
    static SESSION_END_CANCELLED: Rc<Event<()>> = Rc::new(Event::new());
    static DISPLAY_CHANGED: Rc<Event<()>> = Rc::new(Event::new());
    static PREFERENCE_CHANGED: Rc<Event<UserPreferenceCategory>> = Rc::new(Event::new());
}

/// C# `SystemEvents.SessionEnding += ...` (WM_QUERYENDSESSION; the session is never cancelled).
pub fn on_session_ending(f: impl Fn() + 'static) {
    SESSION_ENDING.with(|e| e.add(move |_| f()));
}

/// The session did not end after all (WM_ENDSESSION with wParam FALSE after a WM_QUERYENDSESSION: another app
/// refused, or the user cancelled). C# had no such handler.
pub fn on_session_end_cancelled(f: impl Fn() + 'static) {
    SESSION_END_CANCELLED.with(|e| e.add(move |_| f()));
}

/// C# `SystemEvents.DisplaySettingsChanged += ...` (WM_DISPLAYCHANGE).
pub fn on_display_settings_changed(f: impl Fn() + 'static) {
    DISPLAY_CHANGED.with(|e| e.add(move |_| f()));
}

/// C# `SystemEvents.UserPreferenceChanged += ...` (WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_THEMECHANGED).
pub fn on_user_preference_changed(f: impl Fn(UserPreferenceCategory) + 'static) {
    PREFERENCE_CHANGED.with(|e| e.add(move |c| f(*c)));
}

pub(crate) fn session_ending() {
    let e = SESSION_ENDING.with(|e| e.clone());
    e.fire();
}

/// WM_ENDSESSION: `ending` is its wParam. Only a cancelled end is reported.
pub(crate) fn session_end(ending: bool) {
    if ending {
        return;
    }
    let e = SESSION_END_CANCELLED.with(|e| e.clone());
    e.fire();
}

pub(crate) fn display_settings_changed() {
    let e = DISPLAY_CHANGED.with(|e| e.clone());
    e.fire();
}

pub(crate) fn preference_message(msg: u32, wp: WPARAM, lp: LPARAM) {
    let Some(cat) = category(msg, wp, lp) else { return };
    let e = PREFERENCE_CHANGED.with(|e| e.clone());
    e.raise(&cat);
}

/// The category .NET's SystemEvents reports for a message (its mapping, simplified to the SPI values that matter).
/// `None` for WM_SETTINGCHANGE with "Environment" (raises no UserPreferenceChanged in .NET either).
pub fn category(msg: u32, wp: WPARAM, lp: LPARAM) -> Option<UserPreferenceCategory> {
    use UserPreferenceCategory::*;
    match msg {
        WM_SYSCOLORCHANGE => Some(Color),
        WM_THEMECHANGED => Some(VisualStyle),
        WM_SETTINGCHANGE => {
            if lp.0 != 0 {
                let s = unsafe { windows::core::PCWSTR(lp.0 as *const u16).to_string() }.unwrap_or_default();
                match s.as_str() {
                    "Policy" => return Some(Policy),
                    "intl" => return Some(Locale),
                    "Environment" => return None,
                    _ => {}
                }
            }
            let spi = SYSTEM_PARAMETERS_INFO_ACTION(wp.0 as u32);
            Some(match spi {
                SPI_SETACCESSTIMEOUT | SPI_SETFILTERKEYS | SPI_SETHIGHCONTRAST | SPI_SETMOUSEKEYS | SPI_SETSERIALKEYS
                | SPI_SETSHOWSOUNDS | SPI_SETSOUNDSENTRY | SPI_SETSTICKYKEYS | SPI_SETTOGGLEKEYS => Accessibility,
                SPI_SETDESKWALLPAPER
                | SPI_SETFONTSMOOTHING
                | SPI_SETCURSORS
                | SPI_SETDESKPATTERN
                | SPI_SETGRIDGRANULARITY
                | SPI_SETWORKAREA => Desktop,
                SPI_ICONHORIZONTALSPACING
                | SPI_ICONVERTICALSPACING
                | SPI_SETICONMETRICS
                | SPI_SETICONS
                | SPI_SETICONTITLELOGFONT
                | SPI_SETICONTITLEWRAP => Icon,
                SPI_SETDOUBLECLICKTIME
                | SPI_SETDOUBLECLKHEIGHT
                | SPI_SETDOUBLECLKWIDTH
                | SPI_SETMOUSE
                | SPI_SETMOUSEBUTTONSWAP
                | SPI_SETMOUSEHOVERHEIGHT
                | SPI_SETMOUSEHOVERTIME
                | SPI_SETMOUSESPEED
                | SPI_SETMOUSETRAILS
                | SPI_SETSNAPTODEFBUTTON
                | SPI_SETWHEELSCROLLLINES
                | SPI_SETCURSORSHADOW
                | SPI_SETHOTTRACKING
                | SPI_SETTOOLTIPANIMATION
                | SPI_SETTOOLTIPFADE => Mouse,
                SPI_SETKEYBOARDDELAY | SPI_SETKEYBOARDPREF | SPI_SETKEYBOARDSPEED | SPI_SETLANGTOGGLE => Keyboard,
                SPI_SETMENUDROPALIGNMENT | SPI_SETMENUFADE | SPI_SETMENUSHOWDELAY | SPI_SETMENUANIMATION | SPI_SETSELECTIONFADE => Menu,
                SPI_SETLOWPOWERACTIVE | SPI_SETLOWPOWERTIMEOUT | SPI_SETPOWEROFFACTIVE | SPI_SETPOWEROFFTIMEOUT => Power,
                SPI_SETSCREENSAVEACTIVE | SPI_SETSCREENSAVERRUNNING | SPI_SETSCREENSAVETIMEOUT => Screensaver,
                SPI_SETANIMATION
                | SPI_SETBORDER
                | SPI_SETCARETWIDTH
                | SPI_SETDRAGFULLWINDOWS
                | SPI_SETDRAGHEIGHT
                | SPI_SETDRAGWIDTH
                | SPI_SETFOREGROUNDFLASHCOUNT
                | SPI_SETFOREGROUNDLOCKTIMEOUT
                | SPI_SETMINIMIZEDMETRICS
                | SPI_SETNONCLIENTMETRICS => Window,
                _ => General,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_follow_dotnet_mapping() {
        assert_eq!(category(WM_SYSCOLORCHANGE, WPARAM(0), LPARAM(0)), Some(UserPreferenceCategory::Color));
        assert_eq!(category(WM_THEMECHANGED, WPARAM(0), LPARAM(0)), Some(UserPreferenceCategory::VisualStyle));
        assert_eq!(category(WM_SETTINGCHANGE, WPARAM(SPI_SETDESKWALLPAPER.0 as usize), LPARAM(0)), Some(UserPreferenceCategory::Desktop));
        assert_eq!(category(WM_SETTINGCHANGE, WPARAM(SPI_SETNONCLIENTMETRICS.0 as usize), LPARAM(0)), Some(UserPreferenceCategory::Window));
        // The light/dark switch arrives as wParam 0 with "ImmersiveColorSet": General.
        let s: Vec<u16> = "ImmersiveColorSet\0".encode_utf16().collect();
        assert_eq!(category(WM_SETTINGCHANGE, WPARAM(0), LPARAM(s.as_ptr() as isize)), Some(UserPreferenceCategory::General));
        let env: Vec<u16> = "Environment\0".encode_utf16().collect();
        assert_eq!(category(WM_SETTINGCHANGE, WPARAM(0), LPARAM(env.as_ptr() as isize)), None);
        let pol: Vec<u16> = "Policy\0".encode_utf16().collect();
        assert_eq!(category(WM_SETTINGCHANGE, WPARAM(0), LPARAM(pol.as_ptr() as isize)), Some(UserPreferenceCategory::Policy));
    }

    #[test]
    fn only_a_cancelled_session_end_is_reported() {
        let n = Rc::new(std::cell::Cell::new(0));
        let n2 = n.clone();
        on_session_end_cancelled(move || n2.set(n2.get() + 1));
        session_end(true);
        assert_eq!(0, n.get());
        session_end(false);
        assert_eq!(1, n.get());
    }
}
