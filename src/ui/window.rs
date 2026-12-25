//! Win32 odds and ends shared by the player window and the dialogs.

use crate::gfx::{colorref, BACKGROUND, TEXT_PRIMARY};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT},
            WindowsAndMessaging::*,
        },
    },
};

pub fn register_class(name: PCWSTR, wndproc: WindowProc, style: WNDCLASS_STYLES) {
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let brush = CreateSolidBrush(COLORREF(colorref(BACKGROUND)));
        let class = WNDCLASSW {
            style,
            lpfnWndProc: Some(wndproc),
            hInstance: module.into(),
            // The icon winresource embeds.
            hIcon: LoadIconW(Some(module.into()), PCWSTR(1 as _)).unwrap_or_default(),
            // Windows fills new client area with this before anything is drawn. Dark, so
            // no window of ours ever flashes white. The class owns the brush.
            hbrBackground: brush,
            lpszClassName: name,
            ..Default::default()
        };
        // A dialog opened a second time has its class already.
        if RegisterClassW(&class) == 0 {
            let _ = DeleteObject(brush.into());
        }
    }
}

pub type WindowProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

fn attribute(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) {
    // Older Windows refuses the newer attributes, which only costs the look.
    let _ = unsafe { DwmSetWindowAttribute(hwnd, attribute, (&raw const value).cast(), 4) };
}

/// Paints the title bar and border to match, so the window reads as one dark surface.
pub fn dark_frame(hwnd: HWND) {
    attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    attribute(hwnd, DWMWA_CAPTION_COLOR, colorref(BACKGROUND));
    attribute(hwnd, DWMWA_BORDER_COLOR, colorref(BACKGROUND));
    attribute(hwnd, DWMWA_TEXT_COLOR, colorref(TEXT_PRIMARY));
}

/// Keeps a window off the screen while it is put together, so its first appearance is
/// complete, and without the opening animation that would only delay it.
pub fn cloak(hwnd: HWND, on: bool) {
    if on {
        attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 1);
    }
    attribute(hwnd, DWMWA_CLOAK, on as u32);
    if !on {
        attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 0);
    }
}

pub fn monitor_info(monitor: HMONITOR) -> MONITORINFO {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    info
}

/// The display a window is on.
pub fn monitor(hwnd: HWND) -> MONITORINFO {
    monitor_info(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
}

/// The main display.
pub fn primary() -> MONITORINFO {
    monitor_info(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) })
}

/// The point of a mouse message in device-independent client units.
pub fn mouse_point(lparam: LPARAM, scale: f32) -> (f32, f32) {
    (lparam.0 as i16 as f32 / scale, (lparam.0 >> 16) as i16 as f32 / scale)
}

/// Asks for a message once the mouse leaves the window.
pub fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = unsafe { TrackMouseEvent(&mut track) };
}

pub fn set_cursor(cursor: PCWSTR) {
    unsafe {
        SetCursor(LoadCursorW(None, cursor).ok());
    }
}
