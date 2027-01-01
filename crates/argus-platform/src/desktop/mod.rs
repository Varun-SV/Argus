//! The windows of a program on a Windows desktop: which ones there are, what is in them, and
//! how to use that (ARG-08).
//!
//! Argus moves no mouse and presses no key. It asks a control itself to do something, over UI
//! Automation, so somebody can go on working at this computer meanwhile. It looks only at the
//! windows of the processes that it is told.

mod controls;
mod picture;
mod windows;

use std::sync::OnceLock;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ::windows::Win32::System::Com::CoIncrementMTAUsage;
use ::windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};

pub use controls::{Control, Controls, Problem, Use, read};
pub use picture::{Picture, take};
pub use windows::{Foreground, Window, WindowId, classes_in, close, foreground, windows_of};

/// How often Argus looks whether it still has to wait.
const PAUSE: Duration = Duration::from_millis(50);

/// Do something on a thread of its own, because a window that hangs keeps whoever asks it.
/// `None` if it takes longer than `limit`, or if `is_enough` says so before. It then goes on by
/// itself, and nobody hears of it.
fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
    mut is_enough: impl FnMut() -> bool,
) -> Option<T> {
    /// Objects of UI Automation belong to all threads that haven't chosen otherwise, as long as
    /// this lasts. It lasts as long as Argus does.
    static SHARED: OnceLock<bool> = OnceLock::new();
    SHARED.get_or_init(|| {
        // SAFETY: this takes nothing, and what it returns isn't needed again.
        #[allow(unsafe_code)]
        let result = unsafe { CoIncrementMTAUsage() };
        result.is_ok()
    });
    let (sender, receiver) = mpsc::sync_channel(1);
    let thread = thread::Builder::new().name("argus-desktop".to_owned());
    let job = move || {
        // Otherwise Windows would tell sizes that aren't those of the picture.
        // SAFETY: this takes a constant, and concerns only this thread, which ends soon.
        #[allow(unsafe_code)]
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let _ = sender.send(work());
    };
    thread.spawn(job).ok()?;
    let until = Instant::now() + limit;
    loop {
        let rest = until.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(rest.min(PAUSE)) {
            Ok(answer) => return Some(answer),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) if rest.is_zero() || is_enough() => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Trial only: where the mouse is, when somebody last used it or the keyboard, and who has that.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn hands() -> String {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId,
    };
    let mut at = POINT::default();
    let mut last = LASTINPUTINFO {
        cbSize: 8,
        dwTime: 0,
    };
    let mut process = 0;
    let mut class = [0; 64];
    // SAFETY: each pointer is to a local of the right type.
    let length = unsafe {
        GetCursorPos(&raw mut at);
        GetLastInputInfo(&raw mut last);
        let front = GetForegroundWindow();
        GetWindowThreadProcessId(front, &raw mut process);
        GetClassNameW(front, class.as_mut_ptr(), 64)
    };
    let class = String::from_utf16_lossy(&class[..usize::try_from(length).unwrap_or(0)]);
    format!(
        "mouse {},{} last used {} front {class} of {process}",
        at.x, at.y, last.dwTime
    )
}

/// Trial only: open a menu of a window by its letter.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn key_menu(window: WindowId, letter: char) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_KEYMENU, WM_SYSCOMMAND};
    // SAFETY: a message without pointers.
    unsafe {
        PostMessageW(
            window.handle(),
            WM_SYSCOMMAND,
            SC_KEYMENU as usize,
            letter as isize,
        );
    }
}

/// Trial only: leave a menu.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn leave_menu(window: WindowId) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CANCELMODE};
    // SAFETY: a message without pointers.
    unsafe {
        PostMessageW(window.handle(), WM_CANCELMODE, 0, 0);
    }
}
