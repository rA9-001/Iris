//! Keeps Iris to one window.
//!
//! Double-clicking a second video starts a second process, because Windows does not know the
//! first is running. The first one claims a mutex; every later one finds it taken, hands its
//! file to the window that is already open and exits before it builds anything.

use crate::settings;
use std::{
    path::Path,
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM},
        System::{DataExchange::COPYDATASTRUCT, Threading::CreateMutexW},
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, FindWindowW, SendMessageTimeoutW, ASFW_ANY, SMTO_ABORTIFHUNG, WM_COPYDATA,
        },
    },
};

pub const WINDOW_CLASS: PCWSTR = w!("Iris.Player");

/// Marks a `WM_COPYDATA` as ours: "IRIS".
pub const HANDOVER: usize = 0x4952_4953;

/// True if this process should open a window, false if a running Iris took the file.
pub fn claim(path: Option<&Path>) -> bool {
    if settings::profile().is_some() {
        return true;
    }
    // Session-local, so another desktop session gets its own player. The handle is kept for
    // the life of the process; Windows releases it.
    let mutex = unsafe { CreateMutexW(None, true, w!(r"Local\Iris.SingleInstance")) };
    let taken = mutex.is_ok() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    // A window that never answers may be shutting down. A second window is not what was asked
    // for, but silently dropping the file somebody just double-clicked is worse.
    !taken || !hand_over(path)
}

fn hand_over(path: Option<&Path>) -> bool {
    let text = HSTRING::from(path.unwrap_or(Path::new("")).as_os_str());
    let data = COPYDATASTRUCT {
        dwData: HANDOVER,
        cbData: (text.len() * 2) as u32,
        lpData: text.as_ptr() as *mut _,
    };
    // Launched together, the winner may still be building its window, so keep looking.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(window) = unsafe { FindWindowW(WINDOW_CLASS, None) } {
            unsafe {
                // Only the process holding the foreground can give it away. Without this the
                // running window would take the file and stay buried.
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let mut answer = 0;
                let sent = SendMessageTimeoutW(
                    window,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM(&raw const data as isize),
                    SMTO_ABORTIFHUNG,
                    2000,
                    Some(&mut answer),
                );
                if sent.0 != 0 && answer != 0 {
                    return true;
                }
            }
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
