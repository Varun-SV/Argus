//! What is in a window, over UI Automation: each control, what it says and what it can do.

use std::ffi::c_void;
use std::fmt;
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, ExpandCollapseState_Expanded, ExpandCollapseState_LeafNode, IAccessible,
    IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
    IUIAutomationLegacyIAccessiblePattern, IUIAutomationSelectionItemPattern,
    IUIAutomationSelectionPattern, IUIAutomationTextPattern, IUIAutomationTogglePattern,
    IUIAutomationTreeWalker, IUIAutomationValuePattern, ObjectFromLresult, ToggleState_Off,
    ToggleState_On, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
    UIA_ControlTypePropertyId, UIA_E_ELEMENTNOTAVAILABLE, UIA_E_TIMEOUT,
    UIA_ExpandCollapseExpandCollapseStatePropertyId, UIA_ExpandCollapsePatternId,
    UIA_HelpTextPropertyId, UIA_InvokePatternId, UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId,
    UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId, UIA_NativeWindowHandlePropertyId,
    UIA_PATTERN_ID, UIA_ProcessIdPropertyId, UIA_SelectionItemIsSelectedPropertyId,
    UIA_SelectionItemPatternId, UIA_SelectionPatternId, UIA_TextPatternId, UIA_TogglePatternId,
    UIA_ToggleToggleStatePropertyId, UIA_ValueIsReadOnlyPropertyId, UIA_ValuePatternId,
};
use windows::core::{BOOL, BSTR, Interface};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{OBJID_CLIENT, WM_GETOBJECT};

use super::menu::Item;
use super::windows::{press_button, press_in_title_bar, press_part, send};
use super::{Window, WindowId, within};

/// So many controls are read, and no deeper than this.
const MOST: usize = 2000;
const DEEPEST: usize = 60;
/// So many characters of names and values are read.
const TEXT: usize = 1_000_000;
/// How long it may take to look at all of them, and at one.
const LOOK: Duration = Duration::from_secs(15);
const ONE_LOOK: Duration = Duration::from_secs(4);
/// How long a control gets to do something.
const ACTS: Duration = Duration::from_secs(20);

/// Something in a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    /// What kind of control it is, such as `Button`.
    pub kind: &'static str,
    /// What it is called.
    pub name: String,
    /// What describes it otherwise.
    pub hint: String,
    /// Left, top, right and bottom on the screen. All are 0 if it isn't there now.
    pub edges: [i32; 4],
    /// It can be used, and so can its window.
    pub enabled: bool,
    /// It is ticked, switched on or chosen from a group.
    pub checked: Option<bool>,
    /// It is chosen in a list.
    pub selected: bool,
    /// It shows what is in it, as an open menu does. `None` if it has nothing in it.
    pub expanded: Option<bool>,
    /// What it holds. `None` if it holds no text, or a password.
    pub value: Option<String>,
    /// It is for a password.
    pub is_password: bool,
    /// How deep it lies in others.
    pub depth: usize,
    /// It can be clicked.
    pub can_press: bool,
    /// A text can be put into it.
    pub can_write: bool,
}

/// The controls of some windows as they were at one moment.
#[derive(Debug)]
pub struct Controls {
    /// All of them, each before those inside of it.
    pub all: Vec<Control>,
    /// There are more, or some couldn't be read.
    pub is_cut: bool,
    objects: Vec<Object<IUIAutomationElement>>,
}

/// Why a control can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Nobody has seen one with this number.
    Unknown,
    /// It isn't there any more.
    Gone,
    /// Another one is in its place, or it is called something else now.
    Changed,
    /// It is disabled, or a dialog has to be answered first.
    Disabled,
    /// It has no way to do that.
    Impossible,
    /// It doesn't say whether it is still there. Nothing was done.
    Silent,
    /// It was asked, and is gone since, as a button that closes its window.
    Vanished,
    /// It was asked, and Windows says that it went wrong.
    Failed(String),
    /// It was asked, and hasn't answered yet.
    Waits,
}

/// What somebody wants to do with a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Click on it.
    Press,
    /// Put a text into it.
    Write,
}

/// An object of UI Automation.
struct Object<T>(T);

// SAFETY: all threads that use these are in the one multi-threaded apartment of the process (see
// `within`), and there any thread may use an object.
#[allow(unsafe_code)]
unsafe impl<T: Interface> Send for Object<T> {}
// SAFETY: as above.
#[allow(unsafe_code)]
unsafe impl<T: Interface> Sync for Object<T> {}

impl<T: Interface + Clone> Object<T> {
    /// It for another thread. A closure that takes only the field would take it without this.
    fn get(&self) -> T {
        self.0.clone()
    }
}

impl<T> fmt::Debug for Object<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Object")
    }
}

/// Call a method of an object.
///
/// Every method of the `windows` crate is unsafe, because Rust can't see what is behind it.
/// SAFETY for all uses here: an object is there as long as its value is, and what the methods
/// get are values, or pointers of the crate's own safe types.
macro_rules! ask {
    ($call:expr) => {{
        #[allow(unsafe_code)]
        let answer = unsafe { $call };
        answer
    }};
}

type Answer<T> = windows::core::Result<T>;

/// The way to all controls. `patience` is how long one may take to answer.
fn automation(patience: Duration) -> Answer<IUIAutomation2> {
    let automation: IUIAutomation2 = ask!(CoCreateInstance(
        &CUIAutomation8,
        None,
        CLSCTX_INPROC_SERVER
    ))?;
    let patience = u32::try_from(patience.as_millis()).unwrap_or(u32::MAX);
    ask!(automation.SetConnectionTimeout(patience))?;
    ask!(automation.SetTransactionTimeout(patience))?;
    // Otherwise each click would take the keyboard from whoever has it, with a key that Windows
    // presses for that.
    ask!(automation.SetAutoSetFocus(false))?;
    Ok(automation)
}

/// One for looks, and one that waits longer for what a control does.
fn for_looks() -> Answer<IUIAutomation2> {
    static ONE: OnceLock<Object<IUIAutomation2>> = OnceLock::new();
    if let Some(one) = ONE.get() {
        return Ok(one.get());
    }
    let new = automation(ONE_LOOK)?;
    Ok(ONE.get_or_init(|| Object(new)).get())
}

/// What is asked about each control, all at once.
fn questions(automation: &IUIAutomation2) -> Answer<IUIAutomationCacheRequest> {
    let questions = ask!(automation.CreateCacheRequest())?;
    for property in [
        UIA_AutomationIdPropertyId,
        UIA_BoundingRectanglePropertyId,
        UIA_ControlTypePropertyId,
        UIA_ExpandCollapseExpandCollapseStatePropertyId,
        UIA_HelpTextPropertyId,
        UIA_IsEnabledPropertyId,
        UIA_IsPasswordPropertyId,
        UIA_NamePropertyId,
        UIA_NativeWindowHandlePropertyId,
        UIA_ProcessIdPropertyId,
        UIA_SelectionItemIsSelectedPropertyId,
        UIA_ToggleToggleStatePropertyId,
        UIA_ValueIsReadOnlyPropertyId,
    ] {
        ask!(questions.AddProperty(property))?;
    }
    for pattern in [
        UIA_ExpandCollapsePatternId,
        UIA_InvokePatternId,
        UIA_LegacyIAccessiblePatternId,
        UIA_SelectionItemPatternId,
        UIA_SelectionPatternId,
        UIA_TextPatternId,
        UIA_TogglePatternId,
        UIA_ValuePatternId,
    ] {
        ask!(questions.AddPattern(pattern))?;
    }
    Ok(questions)
}

/// Look at these windows. `processes` are those that they may belong to.
///
/// # Errors
/// UI Automation isn't there, or a window takes too long to answer.
pub fn read(windows: &[Window], processes: &[u32]) -> Result<Controls, Problem> {
    let (windows, processes) = (windows.to_vec(), processes.to_vec());
    let look = move || -> Answer<Controls> {
        let automation = for_looks()?;
        let mut look = Look {
            walker: ask!(automation.ControlViewWalker())?,
            questions: questions(&automation)?,
            windows: &windows,
            processes: &processes,
            seen: Vec::new(),
            room: TEXT,
            until: Instant::now() + LOOK,
            found: Controls {
                all: Vec::new(),
                is_cut: false,
                objects: Vec::new(),
            },
        };
        for window in &windows {
            // A dialog is often a part of the window that it belongs to.
            if window.minimized || look.seen.contains(&window.id) {
                continue;
            }
            let handle = windows::Win32::Foundation::HWND(window.id.handle());
            let questions = look.questions.clone();
            match ask!(automation.ElementFromHandleBuildCache(handle, &questions)) {
                Ok(element) => look.at(element, 0, window.enabled),
                Err(_) => look.found.is_cut = true,
            }
        }
        Ok(look.found)
    };
    match within(LOOK + ONE_LOOK, look, || false) {
        None => Err(Problem::Waits),
        Some(found) => found.map_err(|error| Problem::Failed(error.message())),
    }
}

struct Look<'a> {
    walker: IUIAutomationTreeWalker,
    questions: IUIAutomationCacheRequest,
    windows: &'a [Window],
    processes: &'a [u32],
    /// The windows that were met so far.
    seen: Vec<WindowId>,
    /// So many characters can still be kept.
    room: usize,
    until: Instant,
    found: Controls,
}

impl Look<'_> {
    /// Whether a text can be kept.
    fn fits(&mut self, text: &str) -> bool {
        let rest = self.room.checked_sub(text.len());
        self.found.is_cut |= rest.is_none();
        self.room = rest.unwrap_or(self.room);
        rest.is_some()
    }

    /// Read a control and all that is in it.
    fn at(&mut self, element: IUIAutomationElement, depth: usize, is_usable: bool) {
        let is_full = self.found.all.len() >= MOST || depth > DEEPEST;
        if is_full || Instant::now() > self.until {
            self.found.is_cut = true;
            return;
        }
        // Each window has a menu of Windows itself, and nobody tests that.
        if text(ask!(element.CachedAutomationId())) == "SystemMenuBar" {
            return;
        }
        // Something of another program can be inside, and that isn't under test.
        let process = ask!(element.CachedProcessId()).unwrap_or_default();
        if !self.processes.contains(&process.cast_unsigned()) {
            self.found.is_cut = true;
            return;
        }
        let handle = ask!(element.CachedNativeWindowHandle()).unwrap_or_default();
        let window = WindowId::of(handle.0);
        let window = self.windows.iter().find(|one| one.id == window);
        // A dialog can be used, even where it is a part of a window that can't.
        let is_usable = window.map_or(is_usable, |window| window.enabled);
        self.seen.extend(window.map(|window| window.id));

        let mut control = describe(&element, depth, is_usable);
        let [left, top, right, bottom] = control.edges;
        // A closed menu can have all in it that it would show. Nobody at a screen sees it.
        let is_shown = left < right && top < bottom;
        if is_shown {
            // A part of a text would look like all of it.
            for text in [&mut control.name, &mut control.hint] {
                if !self.fits(text) {
                    text.clear();
                }
            }
            control.value = control.value.filter(|value| self.fits(value));
            self.found.all.push(control);
            self.found.objects.push(Object(element.clone()));
        }
        let inside = depth + usize::from(is_shown);

        let mut next = ask!(
            self.walker
                .GetFirstChildElementBuildCache(&element, &self.questions)
        );
        loop {
            let child = match next {
                Ok(child) => child,
                // There is none, or the program couldn't say.
                Err(error) => {
                    self.found.is_cut |= error.code().is_err();
                    return;
                }
            };
            if self.found.all.len() >= MOST || Instant::now() > self.until {
                self.found.is_cut = true;
                return;
            }
            self.at(child.clone(), inside, is_usable);
            next = ask!(
                self.walker
                    .GetNextSiblingElementBuildCache(&child, &self.questions)
            );
        }
    }
}

/// How a control can be clicked.
enum Way {
    /// Open or close it.
    Open(IUIAutomationExpandCollapsePattern, bool),
    Invoke(IUIAutomationInvokePattern),
    Select(IUIAutomationSelectionItemPattern),
    Toggle(IUIAutomationTogglePattern),
}

impl Way {
    fn of(element: &IUIAutomationElement, kind: &str) -> Option<Self> {
        let opens = pattern::<IUIAutomationExpandCollapsePattern>(element).and_then(|pattern| {
            let state = ask!(pattern.CachedExpandCollapseState()).ok()?;
            (state != ExpandCollapseState_LeafNode)
                .then(|| Self::Open(pattern, state == ExpandCollapseState_Expanded))
        });
        let choice = pattern::<IUIAutomationSelectionItemPattern>(element);
        let is_chosen = choice.as_ref().is_some_and(is_selected);
        // What a menu or a list has in it is only there after it was opened. A click on a branch
        // of a tree chooses it first, and a second one opens it.
        let opens_first = matches!(kind, "MenuItem" | "ComboBox" | "SplitButton")
            || (kind == "TreeItem" && is_chosen);
        match opens {
            Some(way) if opens_first => return Some(way),
            _ => {}
        }
        pattern(element)
            .map(Self::Invoke)
            .or_else(|| choice.map(Self::Select))
            .or_else(|| pattern(element).map(Self::Toggle))
            .or(opens)
    }

    /// Do it. What a click leads to can open a dialog, and then this doesn't come back until
    /// somebody has answered that.
    fn go(&self, element: &IUIAutomationElement, kind: &str) -> Answer<()> {
        let can_wait = matches!(
            kind,
            "Button"
                | "CheckBox"
                | "Hyperlink"
                | "MenuItem"
                | "RadioButton"
                | "SplitButton"
                | "TabItem"
        );
        if can_wait
            && !matches!(self, Self::Open(..))
            && window_of(element).is_some_and(has_own_object)
            && let Some(done) = press_directly(element)
        {
            return done;
        }
        match self {
            Self::Open(pattern, false) => ask!(pattern.Expand()),
            Self::Open(pattern, true) => ask!(pattern.Collapse()),
            Self::Invoke(pattern) => ask!(pattern.Invoke()),
            Self::Select(pattern) => ask!(pattern.Select()),
            Self::Toggle(pattern) => ask!(pattern.Toggle()),
        }
    }
}

/// Click on what Windows itself has made, in the way that it is made for. UI Automation would
/// press keys for some of it. `None` means that nothing was done.
fn press_natively(
    element: &IUIAutomationElement,
    kind: &str,
    name: &str,
) -> Option<Result<(), Problem>> {
    if !matches!(
        kind,
        "Button" | "CheckBox" | "MenuItem" | "RadioButton" | "SplitButton" | "TabItem"
    ) {
        return None;
    }
    let own = ask!(element.CachedNativeWindowHandle()).ok()?.0;
    if !own.is_null() {
        let is_plain = !has_own_object(own);
        return (is_plain && press_button(own)).then_some(Ok(()));
    }
    let window = window_of(element)?;
    let place = ask!(element.CachedBoundingRectangle()).ok()?;
    let edges = [place.left, place.top, place.right, place.bottom];
    if kind == "MenuItem" {
        let failed = |why: &str| Problem::Failed(why.to_owned());
        return Some(Item::find(window, edges, name)?.press().map_err(failed));
    }
    let id = text(ask!(element.CachedAutomationId()));
    let is_in_title = kind == "Button" && is_in(element, "TitleBar");
    let is_done = is_in_title && press_in_title_bar(window, &id) || press_part(window, edges);
    is_done.then_some(Ok(()))
}

/// Whether a window speaks this older interface itself. Otherwise Windows does it for it, and
/// uses the mouse for some of it.
fn has_own_object(window: HWND) -> bool {
    let all = OBJID_CLIENT as isize;
    let Some(answer) = send(window, WM_GETOBJECT, 0, all).filter(|answer| *answer != 0) else {
        return false;
    };
    // The answer stands for an object, and somebody has to take that.
    let mut object: *mut c_void = null_mut();
    let taken = ask!(ObjectFromLresult(
        windows::Win32::Foundation::LRESULT(answer.cast_signed()),
        &IAccessible::IID,
        windows::Win32::Foundation::WPARAM(0),
        &raw mut object
    ));
    if taken.is_err() || object.is_null() {
        return false;
    }
    // SAFETY: Windows has just put an object of this kind there, and it is ours to release.
    #[allow(unsafe_code)]
    drop(unsafe { IAccessible::from_raw(object) });
    true
}

/// The nearest window around an element.
fn window_of(element: &IUIAutomationElement) -> Option<HWND> {
    let walker = ask!(for_looks().ok()?.ControlViewWalker()).ok()?;
    let mut element = element.clone();
    for _ in 0..DEEPEST {
        let window = ask!(element.CurrentNativeWindowHandle()).ok()?.0;
        if !window.is_null() {
            return Some(window);
        }
        element = ask!(walker.GetParentElement(&element)).ok()?;
    }
    None
}

/// Whether an element lies directly in one of this kind.
fn is_in(element: &IUIAutomationElement, kind: &str) -> bool {
    let parent = || {
        let walker = ask!(for_looks()?.ControlViewWalker())?;
        let parent = ask!(walker.GetParentElement(element))?;
        ask!(parent.CurrentControlType())
    };
    parent().is_ok_and(|parent| kind_of(parent.0) == kind)
}

/// Click over the older interface of a control (MSAA), if it has that. A program has only one
/// thread for all questions of UI Automation, and a click over UI Automation keeps it until the
/// click is over. While a dialog waits for its answer, nobody could look at it. This interface
/// goes straight to the window. `None` means that nothing was done.
fn press_directly(element: &IUIAutomationElement) -> Option<Answer<()>> {
    const E_NOTIMPL: u32 = 0x8000_4001;
    const DISP_E_MEMBERNOTFOUND: u32 = 0x8002_0003;
    let pattern = pattern::<IUIAutomationLegacyIAccessiblePattern>(element)?;
    let object: IAccessible = ask!(pattern.GetIAccessible()).ok()?;
    let part = VARIANT::from(ask!(pattern.CurrentChildId()).ok()?);
    let name = ask!(object.get_accDefaultAction(&part)).ok()?;
    if name.is_empty() {
        return None;
    }
    match ask!(object.accDoDefaultAction(&part)) {
        Err(error) if [E_NOTIMPL, DISP_E_MEMBERNOTFOUND].contains(&code(&error)) => None,
        done => Some(done),
    }
}

/// A way to use a control, with the number that UI Automation has for it.
trait Pattern: Interface {
    const ID: UIA_PATTERN_ID;
}

macro_rules! patterns {
    ($($pattern:ty => $id:expr,)*) => {
        $(impl Pattern for $pattern {
            const ID: UIA_PATTERN_ID = $id;
        })*
    };
}

patterns! {
    IUIAutomationExpandCollapsePattern => UIA_ExpandCollapsePatternId,
    IUIAutomationInvokePattern => UIA_InvokePatternId,
    IUIAutomationLegacyIAccessiblePattern => UIA_LegacyIAccessiblePatternId,
    IUIAutomationSelectionItemPattern => UIA_SelectionItemPatternId,
    IUIAutomationSelectionPattern => UIA_SelectionPatternId,
    IUIAutomationTextPattern => UIA_TextPatternId,
    IUIAutomationTogglePattern => UIA_TogglePatternId,
    IUIAutomationValuePattern => UIA_ValuePatternId,
}

fn pattern<T: Pattern>(element: &IUIAutomationElement) -> Option<T> {
    ask!(element.GetCachedPattern(T::ID)).ok()?.cast().ok()
}

fn is_selected(pattern: &IUIAutomationSelectionItemPattern) -> bool {
    ask!(pattern.CachedIsSelected()).is_ok_and(BOOL::as_bool)
}

fn is_password(element: &IUIAutomationElement) -> bool {
    // If nobody knows, it could be one.
    ask!(element.CachedIsPassword()).map_or(true, BOOL::as_bool)
}

fn text(text: Answer<BSTR>) -> String {
    text.unwrap_or_default().to_string()
}

/// What a control says about itself. Of a text that is too long, [`Look::at`] leaves all out.
fn describe(element: &IUIAutomationElement, depth: usize, is_usable: bool) -> Control {
    let kind = ask!(element.CachedControlType()).map_or("Unknown", |kind| kind_of(kind.0));
    let name = text(ask!(element.CachedName()));
    let help = text(ask!(element.CachedHelpText()));
    let hint = if help.trim().is_empty() {
        // What a programmer calls it. Dialogs of Windows have only numbers.
        let id = text(ask!(element.CachedAutomationId()));
        let is_word = id.chars().any(char::is_alphabetic) && id != name;
        if is_word { id } else { String::new() }
    } else {
        help
    };
    let choice = pattern::<IUIAutomationSelectionItemPattern>(element);
    let selected = choice.as_ref().is_some_and(is_selected);
    let checked = match pattern::<IUIAutomationTogglePattern>(element) {
        Some(toggle) => match ask!(toggle.CachedToggleState()) {
            Ok(state) if state == ToggleState_On => Some(true),
            Ok(state) if state == ToggleState_Off => Some(false),
            _ => None,
        },
        None => (kind == "RadioButton" && choice.is_some()).then_some(selected),
    };
    let expanded = pattern::<IUIAutomationExpandCollapsePattern>(element)
        .and_then(|pattern| ask!(pattern.CachedExpandCollapseState()).ok())
        .filter(|state| *state != ExpandCollapseState_LeafNode)
        .map(|state| state == ExpandCollapseState_Expanded);
    let RECT {
        left,
        top,
        right,
        bottom,
    } = ask!(element.CachedBoundingRectangle()).map_or_else(
        |_| RECT::default(),
        |place| RECT {
            left: place.left,
            top: place.top,
            right: place.right,
            bottom: place.bottom,
        },
    );
    let is_enabled = ask!(element.CachedIsEnabled()).is_ok_and(BOOL::as_bool);
    Control {
        kind,
        name,
        hint,
        edges: [left, top, right, bottom],
        enabled: is_enabled && is_usable,
        checked,
        selected,
        expanded,
        value: holds(element),
        is_password: is_password(element),
        depth,
        can_press: Way::of(element, kind).is_some(),
        can_write: writable(element).is_some(),
    }
}

fn writable(element: &IUIAutomationElement) -> Option<IUIAutomationValuePattern> {
    // It says that it takes a text, and nobody at a screen could give it one.
    let kind = ask!(element.CachedControlType()).map_or("", |kind| kind_of(kind.0));
    if kind == "TitleBar" {
        return None;
    }
    let value = pattern::<IUIAutomationValuePattern>(element)?;
    let is_closed = ask!(value.CachedIsReadOnly()).map_or(true, BOOL::as_bool);
    (!is_closed).then_some(value)
}

/// What a control holds now. Nobody asks for a password.
fn holds(element: &IUIAutomationElement) -> Option<String> {
    if is_password(element) {
        return None;
    }
    let held = if let Some(value) = pattern::<IUIAutomationValuePattern>(element) {
        ask!(value.CurrentValue())
    } else {
        let kind = ask!(element.CachedControlType()).map_or("", |kind| kind_of(kind.0));
        if kind == "ComboBox" {
            return chosen(element);
        }
        // Only what can be edited, as every label has a text too.
        if !matches!(kind, "Edit" | "Document") {
            return None;
        }
        let all = pattern::<IUIAutomationTextPattern>(element)?;
        let most = i32::try_from(TEXT + 1).unwrap_or(i32::MAX);
        ask!(all.DocumentRange()).and_then(|all| ask!(all.GetText(most)))
    };
    Some(
        held.ok()?
            .to_string()
            .replace("\r\n", "\n")
            .replace('\r', "\n"),
    )
}

/// What is chosen in a list that says nothing else about it.
fn chosen(element: &IUIAutomationElement) -> Option<String> {
    let choice = pattern::<IUIAutomationSelectionPattern>(element)?;
    let all = ask!(choice.GetCurrentSelection()).ok()?;
    let count = ask!(all.Length()).ok()?;
    let names = (0..count.min(20)).map(|place| {
        let one = ask!(all.GetElement(place))?;
        ask!(one.CurrentName())
    });
    let names: Vec<String> = names.map(text).collect();
    Some(names.join(", "))
}

impl Controls {
    /// Click on a control. `is_enough` can say that nobody has to wait for the end of it, because
    /// it has opened a dialog, for example. Then the answer is [`Problem::Waits`].
    ///
    /// # Errors
    /// It can't be clicked, or nobody knows what came of it.
    pub fn press(&self, number: usize, is_enough: impl FnMut() -> bool) -> Result<(), Problem> {
        self.act(number, is_enough, |element, kind| {
            let way = Way::of(element, kind).ok_or(Problem::Impossible)?;
            let name = text(ask!(element.CachedName()));
            if let Some(done) = press_natively(element, kind, &name) {
                return done;
            }
            way.go(element, kind).map_err(|error| problem(&error))
        })
    }

    /// Put a text in place of what a control holds. The answer is what it holds then, or `None`
    /// if nobody can tell, as with a password.
    ///
    /// # Errors
    /// It doesn't take a text, or nobody knows what came of it.
    pub fn write(
        &self,
        number: usize,
        text: &str,
        is_enough: impl FnMut() -> bool,
    ) -> Result<Option<String>, Problem> {
        let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        self.act(number, is_enough, move |element, _| {
            let value = writable(element).ok_or(Problem::Impossible)?;
            ask!(value.SetValue(&BSTR::from(text))).map_err(|error| problem(&error))?;
            Ok(holds(element))
        })
    }

    /// Whether a control is still there and can be used.
    ///
    /// # Errors
    /// It can't. Nothing was done.
    pub fn ready(&self, number: usize, to: Use) -> Result<(), Problem> {
        self.act(
            number,
            || false,
            move |element, kind| {
                let is_possible = match to {
                    Use::Press => Way::of(element, kind).is_some(),
                    Use::Write => writable(element).is_some(),
                };
                is_possible.then_some(()).ok_or(Problem::Impossible)
            },
        )
    }

    fn act<T: Send + 'static>(
        &self,
        number: usize,
        is_enough: impl FnMut() -> bool,
        act: impl FnOnce(&IUIAutomationElement, &str) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let (Some(object), Some(control)) = (self.objects.get(number), self.all.get(number)) else {
            return Err(Problem::Unknown);
        };
        if !control.enabled {
            return Err(Problem::Disabled);
        }
        let (object, control) = (Object(object.get()), control.clone());
        let work = move || {
            let before = |error: windows::core::Error| match code(&error) {
                UIA_E_ELEMENTNOTAVAILABLE => Problem::Gone,
                _ => Problem::Silent,
            };
            let automation = automation(ACTS).map_err(before)?;
            let questions = questions(&automation).map_err(before)?;
            let old = object.get();
            let now = ask!(old.BuildUpdatedCache(&questions)).map_err(before)?;
            let about = describe(&now, control.depth, true);
            // Windows can have put another one in its place.
            if (about.kind, &about.name, &about.hint)
                != (control.kind, &control.name, &control.hint)
            {
                return Err(Problem::Changed);
            }
            if !about.enabled {
                return Err(Problem::Disabled);
            }
            act(&now, about.kind)
        };
        within(ACTS + ONE_LOOK, work, is_enough).unwrap_or(Err(Problem::Waits))
    }
}

fn code(error: &windows::core::Error) -> u32 {
    error.code().0.cast_unsigned()
}

/// What went wrong after a control was asked to do something.
fn problem(error: &windows::core::Error) -> Problem {
    // The program, or only the window, has ended meanwhile: RPC_E_SERVER_DIED,
    // RPC_E_SERVER_DIED_DNE, RPC_E_DISCONNECTED, RPC_S_SERVER_UNAVAILABLE and RPC_S_CALL_FAILED.
    const GONE: [u32; 5] = [
        0x8001_0007,
        0x8001_0012,
        0x8001_0108,
        0x8007_06BA,
        0x8007_06BE,
    ];
    match code(error) {
        UIA_E_TIMEOUT => Problem::Waits,
        UIA_E_ELEMENTNOTAVAILABLE => Problem::Vanished,
        code if GONE.contains(&code) => Problem::Vanished,
        code => Problem::Failed(format!("{} ({code:#010x})", error.message())),
    }
}

/// The name of a kind of control, as UI Automation and the Python version have it.
fn kind_of(number: i32) -> &'static str {
    const KINDS: [&str; 41] = [
        "Button",
        "Calendar",
        "CheckBox",
        "ComboBox",
        "Edit",
        "Hyperlink",
        "Image",
        "ListItem",
        "List",
        "Menu",
        "MenuBar",
        "MenuItem",
        "ProgressBar",
        "RadioButton",
        "ScrollBar",
        "Slider",
        "Spinner",
        "StatusBar",
        "Tab",
        "TabItem",
        "Text",
        "ToolBar",
        "ToolTip",
        "Tree",
        "TreeItem",
        "Custom",
        "Group",
        "Thumb",
        "DataGrid",
        "DataItem",
        "Document",
        "SplitButton",
        "Window",
        "Pane",
        "Header",
        "HeaderItem",
        "Table",
        "TitleBar",
        "Separator",
        "SemanticZoom",
        "AppBar",
    ];
    let place = usize::try_from(number - 50000).ok();
    let kind = place.and_then(|place| KINDS.get(place));
    kind.copied().unwrap_or("Unknown")
}
