//! Trial only: what answers while a control waits for its dialog.
#![allow(unsafe_code, clippy::unwrap_used, clippy::zombie_processes)]

use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage};
use windows::Win32::UI::Accessibility::{
    AccessibleObjectFromWindow, CUIAutomation8, IAccessible, IUIAutomation2, IUIAutomationElement,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, TreeScope_Children,
    TreeScope_Descendants, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId,
};
use windows::core::Interface as _;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_COMMAND};

use super::{Window, WindowId, windows_of};

fn automation(seconds: u32) -> IUIAutomation2 {
    unsafe {
        let one: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
        one.SetConnectionTimeout(seconds * 1000).unwrap();
        one.SetTransactionTimeout(seconds * 1000).unwrap();
        one
    }
}

fn handle(window: WindowId) -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(window.handle())
}

fn timed<T: std::fmt::Debug>(what: &str, work: impl FnOnce() -> T) {
    let began = Instant::now();
    let answer = work();
    println!("    {what}: {:?} {answer:?}", began.elapsed());
}

/// Ask about both windows, and say how long each answer takes.
fn ask(how: &str, one: &IUIAutomation2, dialog: WindowId, main: WindowId) {
    println!("  {how}");
    for (name, window) in [("dialog", dialog), ("main", main)] {
        unsafe {
            timed(&format!("{name} itself"), || {
                let element = one.ElementFromHandle(handle(window))?;
                element.CurrentName()
            });
            timed(&format!("{name} children"), || {
                let element = one.ElementFromHandle(handle(window))?;
                let all = one.CreateTrueCondition()?;
                element.FindAll(TreeScope_Children, &all)?.Length()
            });
        }
    }
}

fn shop() -> (Child, Window) {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        r"\..\argus-adapters\tests\windows"
    );
    let child = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(format!(r"{folder}\forms.ps1"))
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let began = Instant::now();
    loop {
        let all = windows_of(&[child.id()]).unwrap();
        if let Some(window) = all.into_iter().find(|window| window.title == "Shop") {
            thread::sleep(Duration::from_secs(1));
            return (child, window);
        }
        assert!(began.elapsed() < Duration::from_secs(40));
        thread::sleep(Duration::from_millis(100));
    }
}

fn named(one: &IUIAutomation2, window: WindowId, name: &str) -> IUIAutomationElement {
    unsafe {
        let element = one.ElementFromHandle(handle(window)).unwrap();
        let wanted = one
            .CreatePropertyCondition(UIA_NamePropertyId, &name.into())
            .unwrap();
        element.FindFirst(TreeScope_Descendants, &wanted).unwrap()
    }
}

fn press(how: &str, window: WindowId) {
    unsafe {
        let one = automation(20);
        let ask = named(&one, window, "Ask");
        let began = Instant::now();
        let result = match how {
            "invoke" => {
                let pattern: IUIAutomationInvokePattern = ask
                    .GetCurrentPattern(UIA_InvokePatternId)
                    .unwrap()
                    .cast()
                    .unwrap();
                pattern.Invoke()
            }
            "legacy" => {
                let pattern: IUIAutomationLegacyIAccessiblePattern = ask
                    .GetCurrentPattern(UIA_LegacyIAccessiblePatternId)
                    .unwrap()
                    .cast()
                    .unwrap();
                pattern.DoDefaultAction()
            }
            _ => {
                let handle = ask.CurrentNativeWindowHandle().unwrap();
                let mut object = std::ptr::null_mut();
                AccessibleObjectFromWindow(handle, 0xFFFF_FFFC, &IAccessible::IID, &raw mut object)
                    .unwrap();
                let object = IAccessible::from_raw(object);
                object.accDoDefaultAction(&0_i32.into())
            }
        };
        println!("  {how} came back after {:?}: {result:?}", began.elapsed());
    }
}

const ROLE: &str = "ARGUS_PROBE";

fn other(role: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "desktop::probe::in_another_process",
            "--nocapture",
        ])
        .env(ROLE, role)
        .spawn()
        .unwrap()
}

#[test]
fn in_another_process() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    unsafe { CoIncrementMTAUsage().unwrap() };
    let words: Vec<&str> = role.split(' ').collect();
    let window = |place: usize| WindowId::of(words[place].parse::<usize>().unwrap() as *mut _);
    match words[0] {
        "ask" => ask("another process", &automation(3), window(1), window(2)),
        how => press(how, window(1)),
    }
}

fn number(window: WindowId) -> usize {
    window.handle() as usize
}

#[test]
fn what_answers_while_a_dialog_is_open() {
    unsafe { CoIncrementMTAUsage().unwrap() };
    for how in ["invoke", "legacy", "object", "invoke elsewhere"] {
        println!("### {how}");
        let (mut child, main) = shop();
        let before = automation(3);
        println!("  before");
        ask("before", &before, main.id, main.id);
        let id = main.id;
        let mut elsewhere = None;
        let mut here = None;
        if how == "invoke elsewhere" {
            elsewhere = Some(other(&format!("invoke {}", number(id))));
        } else {
            here = Some(thread::spawn(move || press(how, id)));
        }
        let began = Instant::now();
        let dialog = loop {
            let all = windows_of(&[child.id()]).unwrap();
            if let Some(window) = all.iter().find(|window| window.title == "Question") {
                break window.id;
            }
            assert!(began.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(20));
        };
        println!("  dialog after {:?}", began.elapsed());
        thread::sleep(Duration::from_millis(500));
        ask("same automation", &before, dialog, id);
        ask("new automation", &automation(3), dialog, id);
        other(&format!("ask {} {}", number(dialog), number(id)))
            .wait()
            .unwrap();
        // "No" on the dialog.
        unsafe { PostMessageW(dialog.handle(), WM_COMMAND, 7, 0) };
        if let Some(mut elsewhere) = elsewhere {
            elsewhere.wait().unwrap();
        }
        if let Some(here) = here {
            here.join().unwrap();
        }
        ask("afterwards", &before, id, id);
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// How bright each part of a picture is.
#[test]
fn what_a_picture_shows() {
    unsafe { CoIncrementMTAUsage().unwrap() };
    let (mut child, main) = shop();
    for line in super::picture::overview(&[main.id]) {
        println!("|{line}|");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
