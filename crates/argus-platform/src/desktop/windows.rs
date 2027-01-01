//! Windows at the top of the desktop, as Windows itself knows them. No program is asked, so one
//! that hangs keeps nobody.

use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::ptr::{from_mut, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, BringWindowToTop, EnumChildWindows, EnumWindows, GW_OWNER, GetClassNameW,
    GetForegroundWindow, GetWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, PostMessageW,
    RealGetWindowClassW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, SetForegroundWindow, WM_CLOSE, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_SYSCOMMAND,
};

/// The number of a window. Windows can give it to another one after this one is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(usize);

impl WindowId {
    pub(super) fn of(handle: *mut c_void) -> Self {
        Self(handle.expose_provenance())
    }

    pub(super) fn handle(self) -> HWND {
        std::ptr::with_exposed_provenance_mut(self.0)
    }
}

/// A window that is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// Its number.
    pub id: WindowId,
    /// The process that it belongs to.
    pub process: u32,
    /// The kind of window, as its program calls it.
    pub class: String,
    /// What its title bar says.
    pub title: String,
    /// It can be used. One that waits for the answer to a dialog can't.
    pub enabled: bool,
    /// The window that it is a dialog of.
    pub owner: Option<WindowId>,
    /// It is only a button on the task bar now.
    pub minimized: bool,
}

/// The shown windows of these processes, the topmost one first.
///
/// # Errors
/// There is no desktop.
pub fn windows_of(processes: &[u32]) -> io::Result<Vec<Window>> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: `collect` gets this list and nothing else, and only during the call.
    #[allow(unsafe_code)]
    let result = unsafe { EnumWindows(Some(collect), as_number(&mut all)) };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    let windows = all.into_iter().filter_map(|handle| {
        let process = process_of(handle).filter(|process| processes.contains(process))?;
        is_shown(handle).then(|| Window {
            id: WindowId::of(handle),
            process,
            class: class_of(handle),
            title: title_of(handle),
            // SAFETY: Windows checks the number of the window in each of these.
            #[allow(unsafe_code)]
            enabled: unsafe { IsWindowEnabled(handle) } != 0,
            // SAFETY: as above.
            #[allow(unsafe_code)]
            owner: Some(unsafe { GetWindow(handle, GW_OWNER) })
                .filter(|owner| !owner.is_null())
                .map(WindowId::of),
            // SAFETY: as above.
            #[allow(unsafe_code)]
            minimized: unsafe { IsIconic(handle) } != 0,
        })
    });
    Ok(windows.collect())
}

/// The kinds of everything that Windows itself knows to be in a window.
#[must_use]
pub fn classes_in(window: WindowId) -> Vec<String> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: as in `windows_of`. The result says nothing.
    #[allow(unsafe_code)]
    unsafe {
        EnumChildWindows(window.handle(), Some(collect), as_number(&mut all));
    }
    all.into_iter().map(class_of).collect()
}

/// Ask a window to close, as its button for that does. It doesn't have to.
pub fn close(window: WindowId) {
    post(window.handle(), WM_CLOSE, 0, 0);
}

/// Click on a button in the title bar of a window. UI Automation calls it `id` in every language.
pub(super) fn press_in_title_bar(window: HWND, id: &str) -> bool {
    // SAFETY: Windows checks the number of the window.
    #[allow(unsafe_code)]
    let (is_small, is_large) = unsafe { (IsIconic(window) != 0, IsZoomed(window) != 0) };
    let command = match id {
        "Close" => SC_CLOSE,
        "Minimize-Restore" if !is_small => SC_MINIMIZE,
        "Maximize-Restore" if !is_large => SC_MAXIMIZE,
        "Minimize-Restore" | "Maximize-Restore" => SC_RESTORE,
        _ => return false,
    };
    post(window, WM_SYSCOMMAND, command as WPARAM, 0);
    true
}

/// Click on a button that Windows itself has made.
pub(super) fn press_button(window: HWND) -> bool {
    let mut class = [0_u16; 32];
    // SAFETY: the pointer and the length are those of the array.
    #[allow(unsafe_code)]
    let length = unsafe { RealGetWindowClassW(window, class.as_mut_ptr(), 32) };
    let class = String::from_utf16_lossy(&class[..length as usize]);
    if class != "Button" {
        return false;
    }
    post(window, BM_CLICK, 0, 0);
    true
}

/// Click on a tab or a button that isn't a window itself, in those controls of Windows that have
/// such. They only look at what the message says, and not at the mouse.
pub(super) fn press_part(window: HWND, [left, top, right, bottom]: [i32; 4]) -> bool {
    // Others build on these, and put their own name around it.
    let class = class_of(window).to_lowercase();
    let parts = ["systabcontrol32", "toolbarwindow32"];
    if !parts.iter().any(|part| class.contains(part)) {
        return false;
    }
    let mut middle = POINT {
        x: left.midpoint(right),
        y: top.midpoint(bottom),
    };
    // SAFETY: the pointer is that of the value, and Windows checks the number of the window.
    #[allow(unsafe_code)]
    if unsafe { ScreenToClient(window, &raw mut middle) } == 0 {
        return false;
    }
    let (Ok(x @ 0..), Ok(y @ 0..)) = (i16::try_from(middle.x), i16::try_from(middle.y)) else {
        return false;
    };
    // The left button is down.
    const MK_LBUTTON: WPARAM = 1;
    let place = isize::from(y) << 16 | isize::from(x);
    post(window, WM_LBUTTONDOWN, MK_LBUTTON, place);
    post(window, WM_LBUTTONUP, 0, place);
    true
}

/// Send a message to a window, and don't wait for what comes of it.
pub(super) fn post(window: HWND, message: u32, first: WPARAM, second: LPARAM) {
    // SAFETY: this takes plain numbers, and Windows checks that of the window. Nobody here sends
    // a message that has a pointer in it.
    #[allow(unsafe_code)]
    unsafe {
        PostMessageW(window, message, first, second);
    }
}

/// Send a message to a window, and get its answer. `None` if there is none in time.
pub(super) fn send(window: HWND, message: u32, first: WPARAM, second: LPARAM) -> Option<usize> {
    const PATIENCE: u32 = 2000;
    let mut answer = 0;
    // SAFETY: as in `post`, and the pointer is that of the value.
    #[allow(unsafe_code)]
    let has_come = unsafe {
        let how = SMTO_ABORTIFHUNG;
        SendMessageTimeoutW(
            window,
            message,
            first,
            second,
            how,
            PATIENCE,
            &raw mut answer,
        )
    };
    (has_come != 0).then_some(answer)
}

/// The window that the keyboard goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Foreground {
    window: WindowId,
    /// The process that it belongs to.
    pub process: u32,
}

/// Where the keyboard goes now. `None` while it changes, and if nobody is signed in.
#[must_use]
pub fn foreground() -> Option<Foreground> {
    // SAFETY: this takes nothing.
    #[allow(unsafe_code)]
    let handle = unsafe { GetForegroundWindow() };
    let process = process_of(handle)?;
    Some(Foreground {
        window: WindowId::of(handle),
        process,
    })
}

impl Foreground {
    /// Give the keyboard back to this window, if one of these processes has taken it. Whatever
    /// else has it now was chosen by somebody.
    pub fn give_back(&self, taken_by: &[u32]) {
        let has_it = |now: &Foreground| taken_by.contains(&now.process);
        let Some(now) = foreground().filter(has_it) else {
            return;
        };
        let handle = self.window.handle();
        // SAFETY: Windows checks the number of the window.
        #[allow(unsafe_code)]
        let is_there = unsafe { IsWindow(handle) } != 0;
        if !is_there || process_of(handle) != Some(self.process) {
            return;
        }
        // SAFETY: as above.
        #[allow(unsafe_code)]
        if unsafe { SetForegroundWindow(handle) } != 0 {
            return;
        }
        // Windows lets only the one in front choose another one. So it has to look as if the
        // one that has taken it gives it back.
        // SAFETY: these take plain numbers, which Windows checks. What is joined is parted again.
        #[allow(unsafe_code)]
        unsafe {
            let here = GetCurrentThreadId();
            let there = GetWindowThreadProcessId(now.window.handle(), null_mut());
            if there == 0 || there == here || AttachThreadInput(here, there, 1) == 0 {
                return;
            }
            if foreground() == Some(now) {
                BringWindowToTop(handle);
                SetForegroundWindow(handle);
            }
            AttachThreadInput(here, there, 0);
        }
    }
}

/// Where a window is on the screen: left, top, right and bottom. Windows counts an invisible
/// border to it, and the second one here is without that.
pub(super) fn place_of(window: WindowId) -> Option<(RECT, RECT)> {
    let mut whole = RECT::default();
    // SAFETY: the pointer is that of the value, and Windows checks the number of the window.
    #[allow(unsafe_code)]
    if unsafe { GetWindowRect(window.handle(), &raw mut whole) } == 0 {
        return None;
    }
    let mut seen = RECT::default();
    let inside = |seen: &RECT| {
        seen.left >= whole.left
            && seen.top >= whole.top
            && seen.right <= whole.right
            && seen.bottom <= whole.bottom
            && seen.left < seen.right
            && seen.top < seen.bottom
    };
    let known = attribute(window.handle(), DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen);
    let seen = if known && inside(&seen) { seen } else { whole };
    (whole.left < whole.right && whole.top < whole.bottom).then_some((whole, seen))
}

/// Ask for something that the part of Windows that draws the desktop knows.
fn attribute<T: Copy>(handle: HWND, which: i32, value: &mut T) -> bool {
    let (Ok(which), Ok(size)) = (u32::try_from(which), u32::try_from(size_of::<T>())) else {
        return false;
    };
    // SAFETY: the pointer and the size are those of the value, and each caller gives the type
    // that belongs to what it asks for.
    #[allow(unsafe_code)]
    let result =
        unsafe { DwmGetWindowAttribute(handle, which, from_mut(value).cast::<c_void>(), size) };
    result >= 0
}

fn is_shown(handle: HWND) -> bool {
    // SAFETY: Windows checks the number of the window.
    #[allow(unsafe_code)]
    let is_visible = unsafe { IsWindowVisible(handle) } != 0;
    // One can be visible and still not drawn, as those of an app that sleeps.
    let mut hidden = 0_u32;
    let is_hidden = attribute(handle, DWMWA_CLOAKED, &mut hidden) && hidden != 0;
    is_visible && !is_hidden && place_of(WindowId::of(handle)).is_some()
}

fn process_of(handle: HWND) -> Option<u32> {
    let mut process = 0;
    // SAFETY: the pointer is that of the value, and Windows checks the number of the window.
    #[allow(unsafe_code)]
    unsafe {
        GetWindowThreadProcessId(handle, &raw mut process);
    }
    (process != 0).then_some(process)
}

pub(super) fn class_of(handle: HWND) -> String {
    // No name of a class is longer.
    let mut name = [0_u16; 257];
    // SAFETY: the pointer and the length are those of the array.
    #[allow(unsafe_code)]
    let length = unsafe { GetClassNameW(handle, name.as_mut_ptr(), 257) };
    String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or_default()])
}

fn title_of(handle: HWND) -> String {
    // SAFETY: Windows checks the number of the window.
    #[allow(unsafe_code)]
    let length = unsafe { GetWindowTextLengthW(handle) };
    let Ok(length) = usize::try_from(length) else {
        return String::new();
    };
    let mut title = vec![0_u16; length + 1];
    // SAFETY: the pointer and the length are those of the list. Windows doesn't ask the program
    // of another window for its title.
    #[allow(unsafe_code)]
    let length = unsafe {
        let room = i32::try_from(title.len()).unwrap_or(i32::MAX);
        GetWindowTextW(handle, title.as_mut_ptr(), room)
    };
    title.truncate(usize::try_from(length).unwrap_or_default());
    String::from_utf16_lossy(&title)
}

/// The list as the number that Windows gives to [`collect`].
pub(super) fn as_number(list: &mut Vec<HWND>) -> LPARAM {
    from_mut(list).expose_provenance().cast_signed()
}

/// Windows calls this for each window.
///
/// # Safety
/// `list` has to come from [`as_number`], and its list must be there and in no other hands.
#[allow(unsafe_code)]
pub(super) unsafe extern "system" fn collect(handle: HWND, list: LPARAM) -> i32 {
    let list = std::ptr::with_exposed_provenance_mut::<Vec<HWND>>(list.cast_unsigned());
    // SAFETY: this is what the caller promises.
    if let Some(list) = unsafe { list.as_mut() } {
        list.push(handle);
    }
    1
}
