//! Trial only: how to click so that the program still answers, and how to take a picture.
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::zombie_processes,
    clippy::cast_sign_loss
)]

use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    AccessibleChildren, AccessibleObjectFromWindow, CUIAutomation8, IAccessible, IUIAutomation2,
    IUIAutomationElement, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
    IUIAutomationLegacyIAccessiblePattern, TreeScope_Children, TreeScope_Descendants,
    UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId,
    UIA_NamePropertyId,
};
use windows::core::Interface as _;
use windows_sys::Win32::UI::WindowsAndMessaging::{BM_CLICK, PostMessageW, WM_COMMAND};

use super::{Window, WindowId, windows_of};

const CLIENT: u32 = 0xFFFF_FFFC;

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

/// Do it on a thread of its own, and say how long it takes. Nobody waits longer than 5 seconds.
fn timed<T: std::fmt::Debug + Send + 'static>(
    what: &str,
    work: impl FnOnce() -> T + Send + 'static,
) {
    let began = Instant::now();
    let (sender, receiver) = std::sync::mpsc::channel();
    thread::spawn(move || sender.send(work()));
    let answer = receiver.recv_timeout(Duration::from_secs(5));
    println!("    {what}: {:?} {answer:?}", began.elapsed());
}

fn ask(how: &str, dialog: WindowId, main: WindowId) {
    println!("  {how}");
    for (name, window) in [("dialog", dialog), ("main", main)] {
        timed(&format!("{name} over UIA"), move || unsafe {
            let one = automation(1);
            let element = one.ElementFromHandle(handle(window))?;
            let all = element.FindAll(TreeScope_Children, &one.CreateTrueCondition()?)?;
            let names = (0..all.Length()?).map(|place| all.GetElement(place)?.CurrentName());
            names
                .map(|name| name.map(|name| name.to_string()))
                .collect::<windows::core::Result<Vec<_>>>()
        });
        timed(&format!("{name} over MSAA"), move || unsafe {
            let object = object_of(handle(window))?;
            let mut all = vec![VARIANT::default(); 40];
            let mut count = 0;
            AccessibleChildren(&object, 0, &mut all, &raw mut count)?;
            let names = all.iter().take(count as usize).map(|child| {
                let name = match child.vt() {
                    windows::Win32::System::Variant::VT_DISPATCH => {
                        let child = &child.Anonymous.Anonymous.Anonymous.pdispVal;
                        let child: IAccessible = child.as_ref().unwrap().cast()?;
                        let role = child.get_accRole(&0_i32.into())?;
                        format!(
                            "{} {role:?}",
                            child.get_accName(&0_i32.into()).unwrap_or_default()
                        )
                    }
                    _ => object.get_accName(child)?.to_string(),
                };
                Ok(name)
            });
            names.collect::<windows::core::Result<Vec<_>>>()
        });
    }
}

unsafe fn object_of(
    window: windows::Win32::Foundation::HWND,
) -> windows::core::Result<IAccessible> {
    let mut object = std::ptr::null_mut();
    unsafe {
        AccessibleObjectFromWindow(window, CLIENT, &IAccessible::IID, &raw mut object)?;
        Ok(IAccessible::from_raw(object))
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

fn named(one: &IUIAutomation2, window: WindowId, name: &str) -> Option<IUIAutomationElement> {
    unsafe {
        let element = one.ElementFromHandle(handle(window)).unwrap();
        let wanted = one
            .CreatePropertyCondition(UIA_NamePropertyId, &name.into())
            .unwrap();
        element.FindFirst(TreeScope_Descendants, &wanted).ok()
    }
}

fn press(how: &str, name: &str, window: WindowId) -> Option<()> {
    unsafe {
        let one = automation(20);
        if name == "Empty" {
            let file = named(&one, window, "File").unwrap();
            match file.GetCurrentPattern(UIA_ExpandCollapsePatternId) {
                Ok(pattern) => {
                    let pattern: IUIAutomationExpandCollapsePattern = pattern.cast().ok()?;
                    println!("  open {:?}", pattern.Expand());
                }
                Err(error) => println!("  no way to open: {error:?}"),
            }
            if let Ok(pattern) = file.GetCurrentPattern(UIA_InvokePatternId)
                && let Ok(pattern) = pattern.cast::<IUIAutomationInvokePattern>()
            {
                println!("  clicked on File: {:?}", pattern.Invoke());
            }
            thread::sleep(Duration::from_millis(300));
        }
        let Some(ask) = named(&one, window, name) else {
            println!("  there is no {name}");
            return None;
        };
        let own = ask.CurrentNativeWindowHandle().unwrap();
        let began = Instant::now();
        let result = match how {
            "message" => {
                if own.is_invalid() {
                    println!("  no window of its own");
                    return None;
                }
                PostMessageW(own.0, BM_CLICK, 0, 0);
                Ok(())
            }
            "invoke" => {
                let pattern: IUIAutomationInvokePattern = ask
                    .GetCurrentPattern(UIA_InvokePatternId)
                    .unwrap()
                    .cast()
                    .unwrap();
                pattern.Invoke()
            }
            "object" => {
                if own.is_invalid() {
                    println!("  no window of its own");
                    return None;
                }
                object_of(own).and_then(|object| object.accDoDefaultAction(&0_i32.into()))
            }
            _ => {
                let pattern: IUIAutomationLegacyIAccessiblePattern = ask
                    .GetCurrentPattern(UIA_LegacyIAccessiblePatternId)
                    .unwrap()
                    .cast()
                    .unwrap();
                let object = pattern.GetIAccessible();
                let child = pattern.CurrentChildId();
                println!("  the pattern has {object:?} {child:?}");
                let (object, child) = (object.ok()?, child.ok()?);
                object.accDoDefaultAction(&child.into())
            }
        };
        println!("  {how} came back after {:?}: {result:?}", began.elapsed());
    }
    Some(())
}

#[test]
fn what_answers_while_a_dialog_is_open() {
    unsafe { CoIncrementMTAUsage().unwrap() };
    for (how, name) in [
        ("invoke", "Ask"),
        ("message", "Ask"),
        ("object", "Ask"),
        ("pattern", "Ask"),
        ("invoke", "Empty"),
        ("pattern", "Empty"),
    ] {
        println!("### {how} {name}");
        let (mut child, main) = shop();
        let id = main.id;
        let pressed = thread::spawn(move || press(how, name, id));
        let began = Instant::now();
        let dialog = loop {
            let all = windows_of(&[child.id()]).unwrap();
            if let Some(window) = all.iter().find(|window| window.title == "Question") {
                break Some(window.id);
            }
            if began.elapsed() > Duration::from_secs(8) {
                println!("  no dialog");
                break None;
            }
            thread::sleep(Duration::from_millis(20));
        };
        if let Some(dialog) = dialog {
            println!("  dialog after {:?}", began.elapsed());
            thread::sleep(Duration::from_millis(500));
            println!("  has come back: {}", pressed.is_finished());
            ask("meanwhile", dialog, id);
            // "No" on the dialog.
            unsafe { PostMessageW(dialog.handle(), WM_COMMAND, 7, 0) };
            thread::sleep(Duration::from_millis(500));
            println!("  has come back: {}", pressed.is_finished());
            ask("afterwards", id, id);
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn what_a_picture_shows() {
    unsafe { CoIncrementMTAUsage().unwrap() };
    let (mut child, main) = shop();
    for how in super::picture::ways(main.id) {
        println!("{how}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
