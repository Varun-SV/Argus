//! Menus that Windows itself draws and runs, as most older programs have them.
//!
//! UI Automation opens and uses them with keys that it presses, and those go to whoever has the
//! keyboard. Here the menu gets its keys as messages that nobody else sees, and after each one
//! Argus looks where the menu is now.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, POINT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GUI_INMENUMODE, GUITHREADINFO, GetGUIThreadInfo, GetMenu, GetMenuItemCount,
    GetMenuState, GetMenuStringW, GetSubMenu, GetWindowThreadProcessId, HMENU, IsWindowVisible,
    MF_BYPOSITION, MF_HILITE, MN_GETHMENU, MenuItemFromPoint, SC_KEYMENU, WM_CANCELMODE,
    WM_KEYDOWN, WM_SYSCOMMAND,
};

use super::windows::{as_number, class_of, collect, post, send};

/// How long a menu may take to show what a key did.
const REACTS: Duration = Duration::from_millis(400);
const PAUSE: Duration = Duration::from_millis(5);
/// How long a program may take to open a menu, as it can fill it only then.
const OPENS: Duration = Duration::from_secs(5);

/// One line of a menu, or one word of the bar of a window.
#[derive(Debug, Clone, Copy)]
pub(super) struct Item {
    /// The thread that runs the menu.
    thread: u32,
    /// The window that has the bar, or the one that an open menu is.
    window: HWND,
    menu: HMENU,
    place: u32,
    is_in_bar: bool,
}

impl Item {
    /// The one with this name at this place on the screen, if `window` has such a menu or is one.
    pub(super) fn find(window: *mut c_void, edges: [i32; 4], name: &str) -> Option<Self> {
        let is_in_bar = class_of(window) != "#32768";
        let menu = if is_in_bar {
            // SAFETY: Windows checks the number of the window.
            #[allow(unsafe_code)]
            unsafe {
                GetMenu(window)
            }
        } else {
            menu_of(window)
        };
        if menu.is_null() {
            return None;
        }
        let [left, top, right, bottom] = edges;
        let middle = POINT {
            x: left.midpoint(right),
            y: top.midpoint(bottom),
        };
        // SAFETY: these take plain numbers, and Windows checks those of the window and the menu.
        #[allow(unsafe_code)]
        let place = unsafe { MenuItemFromPoint(window, menu, middle) };
        let item = Self {
            thread: thread_of(window),
            window,
            menu,
            place: u32::try_from(place).ok()?,
            is_in_bar,
        };
        let is_it = item.text().is_none_or(|text| text == name.trim());
        is_it.then_some(item)
    }

    /// What it says, without the mark of its letter and without its keys. `None` if the program
    /// draws it.
    fn text(&self) -> Option<String> {
        let mut text = [0_u16; 512];
        // SAFETY: the pointer and the length are those of the array.
        #[allow(unsafe_code)]
        let length =
            unsafe { GetMenuStringW(self.menu, self.place, text.as_mut_ptr(), 512, MF_BYPOSITION) };
        let text = text.get(..usize::try_from(length).ok()?)?;
        let text = String::from_utf16_lossy(text);
        let text = text.split('\t').next()?.replace("&&", "\0");
        let text = text.replace('&', "").replace('\0', "&");
        Some(text.trim().to_owned()).filter(|text| !text.is_empty())
    }

    /// Click on it. It opens or closes what is below it, or does what it says.
    pub(super) fn press(&self) -> Result<(), &'static str> {
        if self.is_open() {
            return self.leave();
        }
        if self.is_in_bar {
            self.leave()?;
            post(self.window, WM_SYSCOMMAND, SC_KEYMENU as WPARAM, 0);
            if !wait(OPENS, || owner(self.thread).is_some()) {
                return Err("the window didn't open its menu");
            }
        }
        let has_done = self.choose();
        if !has_done {
            self.leave()?;
            return Err("the menu doesn't react");
        }
        let below = self.below();
        self.key(VK_RETURN);
        if below.is_null() {
            wait(REACTS, || owner(self.thread).is_none());
            return Ok(());
        }
        if wait(OPENS, || self.is_open()) {
            Ok(())
        } else {
            self.leave()?;
            Err("the menu didn't open")
        }
    }

    /// Move the mark of the menu to it, as somebody with a keyboard would.
    fn choose(&self) -> bool {
        // SAFETY: Windows checks the number of the menu.
        #[allow(unsafe_code)]
        let count = unsafe { GetMenuItemCount(self.menu) };
        let count = u32::try_from(count).unwrap_or_default();
        let marked = || {
            (0..count).find(|place| {
                // SAFETY: as above.
                #[allow(unsafe_code)]
                let state = unsafe { GetMenuState(self.menu, *place, MF_BYPOSITION) };
                state != u32::MAX && state & MF_HILITE != 0
            })
        };
        // The bar goes through the menu of the window too, and some lines are only lines.
        for _ in 0..(2 * count + 10) {
            let now = marked();
            let open = now.map(|place| Self { place, ..*self });
            let is_below = open.is_some_and(|open| open.is_open());
            if now == Some(self.place) && !is_below {
                return true;
            }
            self.key(match (self.is_in_bar, is_below) {
                (true, _) => VK_RIGHT,
                (false, true) => VK_LEFT,
                (false, false) => VK_DOWN,
            });
            wait(REACTS, || {
                let is_open = open.is_some_and(|open| open.is_open());
                marked() != now || is_open != is_below
            });
        }
        false
    }

    /// The menu that it opens.
    fn below(&self) -> HMENU {
        let place = i32::try_from(self.place).unwrap_or(-1);
        // SAFETY: Windows checks the numbers.
        #[allow(unsafe_code)]
        unsafe {
            GetSubMenu(self.menu, place)
        }
    }

    fn is_open(&self) -> bool {
        let below = self.below();
        !below.is_null() && open_menus(self.thread).contains(&below)
    }

    /// Close all menus of the program.
    fn leave(&self) -> Result<(), &'static str> {
        if let Some(owner) = owner(self.thread) {
            post(owner, WM_CANCELMODE, 0, 0);
        }
        for _ in 0..20 {
            if wait(REACTS, || owner(self.thread).is_none()) {
                return Ok(());
            }
            self.key(VK_ESCAPE);
        }
        Err("its menu doesn't close")
    }

    /// Give a key to the menu and to nobody else. While one is open, it takes all that its
    /// thread gets.
    fn key(&self, key: VIRTUAL_KEY) {
        // That it goes up again would only reach what comes after the menu.
        let window = owner(self.thread).unwrap_or(self.window);
        post(window, WM_KEYDOWN, WPARAM::from(key), 1);
    }
}

/// The window whose menu is open, if this thread has such a window.
fn owner(thread: u32) -> Option<HWND> {
    let mut about = GUITHREADINFO {
        cbSize: u32::try_from(size_of::<GUITHREADINFO>()).ok()?,
        ..GUITHREADINFO::default()
    };
    // SAFETY: the pointer is that of the value, and the value says how long it is.
    #[allow(unsafe_code)]
    let is_known = unsafe { GetGUIThreadInfo(thread, &raw mut about) } != 0;
    (is_known && about.flags & GUI_INMENUMODE != 0).then_some(about.hwndMenuOwner)
}

/// The menus that are open on the screen.
fn open_menus(thread: u32) -> Vec<HMENU> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: `collect` gets this list and nothing else, and only during the call. The result
    // says nothing.
    #[allow(unsafe_code)]
    unsafe {
        EnumThreadWindows(thread, Some(collect), as_number(&mut all));
    }
    all.retain(|window| {
        // SAFETY: Windows checks the number of the window.
        #[allow(unsafe_code)]
        let is_visible = unsafe { IsWindowVisible(*window) } != 0;
        is_visible && class_of(*window) == "#32768"
    });
    all.into_iter().map(menu_of).collect()
}

/// The menu that such a window shows.
fn menu_of(window: HWND) -> HMENU {
    let menu = send(window, MN_GETHMENU, 0, 0).unwrap_or_default();
    std::ptr::with_exposed_provenance_mut(menu)
}

fn thread_of(window: HWND) -> u32 {
    // SAFETY: nobody asks for the process, and Windows checks the number of the window.
    #[allow(unsafe_code)]
    unsafe {
        GetWindowThreadProcessId(window, null_mut())
    }
}

fn wait(time: Duration, is_so: impl Fn() -> bool) -> bool {
    let until = Instant::now() + time;
    loop {
        if is_so() {
            return true;
        }
        if Instant::now() > until {
            return false;
        }
        thread::sleep(PAUSE);
    }
}
