//! Programs with windows, on Windows (ARG-08).
//!
//! Argus asks the controls themselves to do something and leaves mouse and keyboard alone, so
//! somebody can go on working at this computer. It looks only at windows of what it has started
//! itself, and it can prove that: everything of a test is in one job object.

mod near;

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use argus_core::actions::{Action, Click, Kind};
use argus_core::python::repr_str;
use argus_core::stop::Stop;
use argus_platform::desktop::{
    self as system, Control, Controls, Foreground, Picture, Problem, Use, Window, WindowId,
};
use argus_platform::process::{Console, Program};

use crate::cli::{find::find, split};
use crate::{Abilities, Ability, Adapter, AdapterError, Element, Elements, Observation};

/// How long a program may take to show a window.
const BEGINS: Duration = Duration::from_secs(30);
/// How long it gets to close by itself.
const ENDS: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_millis(50);
/// A window can come a moment after the click that opens it. So long Argus looks at once
/// whether it has taken the keyboard, and so long at the next look.
const TAKES_KEYBOARD: Duration = Duration::from_millis(250);
const STILL_TAKES_IT: Duration = Duration::from_secs(2);
/// Widths of a picture for people elsewhere, and the most bytes of one.
const LIVE_WIDTHS: [u32; 3] = [1280, 960, 640];
const LIVE_PICTURE: usize = 512 * 1024;
/// A program that needs more rights than Argus has.
const NEEDS_ELEVATION: i32 = 740;

/// A program with windows.
#[derive(Debug, Default)]
pub struct Desktop {
    directory: Option<PathBuf>,
    program: Option<Program>,
    /// The window that the test is about, while it is there.
    main: Option<WindowId>,
    /// What was seen at the last look. An action names one of these and no other (ACT-01).
    controls: Option<Controls>,
    /// Who had the keyboard before the last action, and when that was.
    keyboard: Option<(Foreground, Instant)>,
}

fn refused(message: impl Into<String>) -> AdapterError {
    AdapterError::Refused(message.into())
}

fn failed(message: impl Into<String>) -> AdapterError {
    AdapterError::Failed(message.into())
}

impl Desktop {
    /// Programs run in this folder, or in that of Argus.
    #[must_use]
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self {
            directory,
            ..Self::default()
        }
    }

    fn command(&self, target: &str) -> Result<(String, Command), AdapterError> {
        let directory = self.directory.as_deref();
        let whole = directory.unwrap_or(Path::new("")).join(target);
        // A path can have spaces without quotes around it (TGT-02).
        let words = if whole.is_file() {
            vec![target.to_owned()]
        } else {
            let words = split::session(target, true);
            words.map_err(|error| refused(format!("nobody can read the command: {error}")))?
        };
        let Some((name, arguments)) = words.split_first() else {
            return Err(refused("the test doesn't say which program to start"));
        };
        let mut command = Command::new(find(name, directory));
        command.args(arguments);
        command.stdin(Stdio::null());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(directory) = directory {
            command.current_dir(directory);
        }
        Ok((name.clone(), command))
    }

    fn processes(&self) -> Result<Vec<u32>, AdapterError> {
        let Some(program) = &self.program else {
            return Ok(Vec::new());
        };
        let problem = |error: io::Error| failed(format!("nobody can tell what runs: {error}"));
        program.processes().map_err(problem)
    }

    /// The windows of these processes. The one that the test is about comes first, and then the
    /// topmost one.
    fn windows(&mut self, processes: &[u32]) -> Result<Vec<Window>, AdapterError> {
        let all = system::windows_of(processes);
        let mut all = all.map_err(|error| failed(format!("there is no desktop: {error}")))?;
        // Windows puts one of its own over each program.
        all.retain(|window| !(window.class.starts_with("UAC") && window.title.trim().is_empty()));
        if all.iter().any(is_about_files) {
            self.controls = None;
            return Err(refused("stopped for privacy at a Windows file dialog"));
        }
        let old = self
            .main
            .and_then(|old| all.iter().position(|one| one.id == old));
        let best = || {
            let places = (0..all.len()).rev();
            places.max_by_key(|place| {
                let window = &all[*place];
                (window.owner.is_none(), !window.title.trim().is_empty())
            })
        };
        if let Some(place) = old.or_else(best) {
            let main = all.remove(place);
            self.main = Some(main.id);
            all.insert(0, main);
        }
        Ok(all)
    }

    /// Give the keyboard back to who had it, if the program has taken it since.
    fn give_back(&mut self, processes: &[u32]) {
        if let Some((before, when)) = self.keyboard {
            before.give_back(processes);
            if when.elapsed() > STILL_TAKES_IT {
                self.keyboard = None;
            }
        }
    }

    fn number(element: i64) -> Result<usize, AdapterError> {
        usize::try_from(element).map_err(|_| unknown(element))
    }

    /// Do something with a control. `act` gets it, and something that says when nobody has to
    /// wait any longer because a dialog has opened.
    fn with<T>(
        &mut self,
        element: i64,
        act: impl FnOnce(&Controls, usize, &mut dyn FnMut() -> bool) -> Result<T, Problem>,
    ) -> Result<Done<T>, AdapterError> {
        let processes = self.processes()?;
        let before = self.windows(&processes)?;
        let keyboard = system::foreground().filter(|now| !processes.contains(&now.process));
        let (Some(controls), Some(program)) = (&self.controls, &self.program) else {
            return Err(unknown(element));
        };
        let is_new = |window: &Window| before.iter().all(|old| old.id != window.id);
        let has_opened = || {
            let windows = program.processes().and_then(|all| system::windows_of(&all));
            windows.is_ok_and(|windows| windows.iter().any(is_new))
        };
        let result = act(controls, Self::number(element)?, &mut { has_opened });
        let result = match result {
            Ok(answer) => Ok(Done::Answered(answer)),
            Err(Problem::Vanished) => Ok(Done::Closed),
            Err(Problem::Waits) if has_opened() => Ok(Done::Opened),
            Err(problem) => Err(explain(element, problem)),
        };
        self.keyboard = keyboard.map(|keyboard| (keyboard, Instant::now()));
        let until = Instant::now() + TAKES_KEYBOARD;
        while self.keyboard.is_some() && Instant::now() < until {
            let processes = self.processes()?;
            self.give_back(&processes);
            thread::sleep(PAUSE / 2);
        }
        result
    }

    /// What the windows show now, or nothing if the program doesn't answer.
    fn look(&mut self, with_picture: bool) -> Result<Option<Observation>, AdapterError> {
        self.controls = None;
        let processes = self.processes()?;
        if processes.is_empty() {
            let code = self
                .program
                .as_mut()
                .and_then(|program| program.exit_code().ok()?);
            return Ok(Some(Observation {
                alive: false,
                error: Some("the application has ended".to_owned()),
                exit_code: code,
                ..Observation::new("(process exited)")
            }));
        }
        self.give_back(&processes);
        let windows = self.windows(&processes)?;
        let Some(main) = windows.first() else {
            return Ok(Some(Observation {
                error: Some("the application shows no window".to_owned()),
                ..Observation::new("(no window)")
            }));
        };
        let mut seen = Observation::new(main.title.clone());
        let titles = windows[1..].iter().map(|window| window.title.trim());
        let titles = titles.filter(|title| !title.is_empty());
        seen.dialogs = titles.map(str::to_owned).collect();
        let controls = match system::read(&windows, &processes) {
            Ok(controls) => controls,
            Err(Problem::Failed(why)) => {
                return Err(failed(format!("nobody can look into the window: {why}")));
            }
            Err(_) => return Ok(None),
        };
        // A dialog can have opened meanwhile.
        self.windows(&processes)?;
        seen.is_cut = controls.is_cut;
        let elements = controls.all.iter().zip(0..);
        seen.elements = elements.map(|(control, id)| element(id, control)).collect();
        near::describe(&mut seen.elements);
        self.controls = Some(controls);
        if with_picture {
            let shown: Vec<WindowId> = topmost_first(&processes);
            seen.picture = system::take(&shown, Picture::Exact);
            self.windows(&processes)?;
        }
        Ok(Some(seen))
    }

    fn fill(&mut self, element: i64, text: &str) -> Result<String, AdapterError> {
        let is_secret = self.controls.as_ref().is_some_and(|controls| {
            let control = usize::try_from(element).ok();
            let control = control.and_then(|number| controls.all.get(number));
            control.is_some_and(|control| control.is_password)
        });
        let label = if is_secret {
            format!("element {element} (password field)")
        } else {
            format!("element {element}")
        };
        let filled = if is_secret {
            format!("filled {label} with {} characters", text.chars().count())
        } else {
            format!("filled {label} with {}", repr_str(text))
        };
        let wanted = text.replace("\r\n", "\n");
        let holds = match self.with(element, |controls, number, has_opened| {
            controls.write(number, text, has_opened)
        })? {
            Done::Answered(Some(holds)) => holds,
            // Nobody asks what is in a field for a password.
            Done::Answered(None) if is_secret => return Ok(filled),
            Done::Answered(None) => {
                return Err(failed(format!("nobody can tell what {label} holds now")));
            }
            Done::Opened => return Ok(format!("{filled}, and a window has opened")),
            Done::Closed => return Ok(format!("{filled}, and it is gone now")),
        };
        // Some controls always end with a new line.
        if holds == wanted || holds.strip_suffix('\n') == Some(&wanted) {
            return Ok(filled);
        }
        let start = |text: &str| repr_str(&text.chars().take(80).collect::<String>());
        let (wanted, holds) = (start(&wanted), start(&holds));
        Err(failed(format!(
            "{label} did not take the text: typed {wanted}, and it holds {holds}"
        )))
    }
}

/// What became of an action.
enum Done<T> {
    Answered(T),
    /// It hasn't answered yet, because a dialog has to be answered first.
    Opened,
    /// The control is gone.
    Closed,
}

fn unknown(element: i64) -> AdapterError {
    refused(format!(
        "unknown element_id {element}: look again and use a listed id"
    ))
}

fn explain(element: i64, problem: Problem) -> AdapterError {
    let cannot = |why: &str| refused(format!("element {element} can't be used: {why}"));
    match problem {
        Problem::Unknown => unknown(element),
        Problem::Gone => cannot("it isn't there any more"),
        Problem::Changed => cannot("it is another one now"),
        Problem::Disabled => cannot("it is disabled, or a dialog has to be answered first"),
        Problem::Impossible => cannot("it offers no way to do that"),
        Problem::Silent => cannot("the application doesn't answer"),
        Problem::Vanished | Problem::Waits => failed("the application doesn't answer"),
        Problem::Failed(why) => failed(format!("element {element} didn't do that: {why}")),
    }
}

/// Whether this is a dialog of Windows in which somebody chooses a file. It shows what else is
/// on this computer.
fn is_about_files(window: &Window) -> bool {
    const PARTS: [&str; 4] = [
        "ComboBoxEx32",
        "DUIViewWndClassName",
        "SHBrowseForFolder ShellNameSpace Control",
        "SHELLDLL_DefView",
    ];
    let has_part = |class: &String| PARTS.contains(&class.as_str());
    window.class == "#32770" && system::classes_in(window.id).iter().any(has_part)
}

fn element(id: i64, control: &Control) -> Element {
    let mut state = Vec::new();
    if control.is_password {
        state.push("password".to_owned());
    }
    if control.checked == Some(true) {
        state.push("checked".to_owned());
    }
    if control.selected && control.checked.is_none() {
        state.push("selected".to_owned());
    }
    if let Some(is_open) = control.expanded {
        state.push(if is_open { "open" } else { "closed" }.to_owned());
    }
    match control.value.as_deref().map(str::trim) {
        Some("") | None => {}
        Some(value) if control.kind == "ComboBox" => {
            let value: String = value.chars().take(80).collect();
            state.push(format!("chosen: {value}"));
        }
        Some(_) if control.can_write => state.push("filled".to_owned()),
        Some(_) => {}
    }
    let can = [(control.can_press, "click"), (control.can_write, "type")];
    let can = can.into_iter().filter(|(can, _)| *can && control.enabled);
    Element {
        id,
        kind: control.kind.to_owned(),
        name: control.name.clone(),
        hint: control.hint.clone(),
        state: state.join(", "),
        edges: control.edges.map(i64::from),
        enabled: control.enabled,
        checked: control.checked,
        value: control.value.clone(),
        near: None,
        depth: control.depth,
        actions: Some(can.map(|(_, name)| name).collect()),
    }
}

impl Adapter for Desktop {
    fn name(&self) -> &'static str {
        "desktop-gui"
    }

    fn launch(&mut self, target: &str, stop: &Stop) -> Result<(), AdapterError> {
        self.close()?;
        let (name, command) = self.command(target)?;
        let program = Program::start(command, Console::Hidden).map_err(|error| {
            refused(match error.kind() {
                ErrorKind::NotFound => format!("there is no program {}", repr_str(&name)),
                _ if error.raw_os_error() == Some(NEEDS_ELEVATION) => format!(
                    "{} needs the rights of an administrator, which Argus doesn't have",
                    repr_str(&name)
                ),
                _ => format!("{} can't be started: {error}", repr_str(&name)),
            })
        })?;
        self.program = Some(program);
        let began = Instant::now();
        loop {
            let processes = self.processes()?;
            if processes.is_empty() {
                let code = self
                    .program
                    .take()
                    .and_then(|mut program| program.exit_code().ok()?);
                let code = code.map_or_else(String::new, |code| format!(" with code {code}"));
                // Some only tell another program to open a window, and then nobody knows which
                // one is for the test.
                return Err(failed(format!(
                    "{} ended{code} before it showed a window. If one has opened all the same, it \
                     belongs to a program that Argus didn't start, so Argus leaves it alone",
                    repr_str(&name)
                )));
            }
            if !self.windows(&processes)?.is_empty() {
                return Ok(());
            }
            if began.elapsed() > BEGINS {
                self.close()?;
                let (name, time) = (repr_str(&name), BEGINS.as_secs());
                return Err(failed(format!("{name} showed no window in {time} seconds")));
            }
            if stop.sleep(PAUSE) {
                self.close()?;
                return Err(AdapterError::Stopped);
            }
        }
    }

    fn observe(&mut self, with_picture: bool) -> Result<Observation, AdapterError> {
        // Somebody who closes its windows doesn't answer any more, and is there a little longer.
        let began = Instant::now();
        loop {
            if let Some(seen) = self.look(with_picture)? {
                return Ok(seen);
            }
            if began.elapsed() > ENDS {
                return Err(failed("the application doesn't answer"));
            }
            thread::sleep(PAUSE);
        }
    }

    fn live_picture(&mut self) -> Option<Vec<u8>> {
        let processes = self.processes().ok()?;
        self.windows(&processes).ok()?;
        let shown = topmost_first(&processes);
        let mut pictures = LIVE_WIDTHS
            .iter()
            .filter_map(|width| system::take(&shown, Picture::Small(*width)));
        let picture = pictures.find(|picture| picture.len() <= LIVE_PICTURE)?;
        // One that shows files must not leave this computer.
        self.windows(&processes).ok()?;
        Some(picture)
    }

    fn abilities(&mut self) -> Abilities {
        let notes = [
            "Each element lists what can be done with it. Use its element_id; there are no \
             coordinates, no keys and no mouse.",
            "click opens or closes a menu or a list and chooses in it. type replaces all that a \
             field holds.",
        ];
        Abilities {
            actions: vec![
                Ability::Click {
                    click: Click::Single,
                    elements: Elements::Required,
                    points: false,
                },
                Ability::Type(Elements::Required),
                Ability::Wait { for_text: false },
                Ability::Done,
            ],
            notes: notes.map(str::to_owned).to_vec(),
        }
    }

    fn reach(&mut self, action: &Action) -> Result<(), AdapterError> {
        let (element, to) = match action.kind() {
            Kind::Click(_, place) => (place.element, Use::Press),
            Kind::Type { element, .. } => (*element, Use::Write),
            _ => return Ok(()),
        };
        let Some(element) = element else {
            return Ok(());
        };
        let processes = self.processes()?;
        self.windows(&processes)?;
        let controls = self.controls.as_ref().ok_or_else(|| unknown(element))?;
        let ready = controls.ready(Self::number(element)?, to);
        ready.map_err(|problem| explain(element, problem))
    }

    fn act(&mut self, action: &Action, stop: &Stop) -> Result<String, AdapterError> {
        self.abilities().allow(self.name(), action)?;
        match action.kind() {
            Kind::Click(_, place) => {
                let element = place
                    .element
                    .ok_or_else(|| refused("click needs an element_id"))?;
                let done = self.with(element, |controls, number, has_opened| {
                    controls.press(number, has_opened)
                })?;
                let clicked = format!("clicked element {element}");
                Ok(match done {
                    Done::Answered(()) => clicked,
                    Done::Opened => format!("{clicked}, and a window has opened"),
                    Done::Closed => format!("{clicked}, and it is gone now"),
                })
            }
            Kind::Type { text, element } => {
                let element = element.ok_or_else(|| refused("type needs an element_id"))?;
                self.fill(element, text)
            }
            Kind::Wait { seconds } => {
                let time = Duration::try_from_secs_f64(*seconds).unwrap_or_default();
                if stop.sleep(time) {
                    return Err(AdapterError::Stopped);
                }
                Ok(format!("waited {}ms", time.as_millis()))
            }
            Kind::Done { .. } => Ok("done".to_owned()),
            _ => Err(refused("unknown action")),
        }
    }

    fn close(&mut self) -> Result<(), AdapterError> {
        self.controls = None;
        self.keyboard = None;
        self.main = None;
        let Some(mut program) = self.program.take() else {
            return Ok(());
        };
        // It gets a moment to close by itself, and to keep what it wants to keep.
        let processes = program.processes().unwrap_or_default();
        for window in system::windows_of(&processes).unwrap_or_default() {
            system::close(window.id);
        }
        let asked = Instant::now();
        while asked.elapsed() < ENDS && program.processes().is_ok_and(|all| !all.is_empty()) {
            thread::sleep(PAUSE);
        }
        program.stop(Duration::ZERO);
        Ok(())
    }
}

/// The windows that are shown now, the topmost one first.
fn topmost_first(processes: &[u32]) -> Vec<WindowId> {
    let windows = system::windows_of(processes).unwrap_or_default();
    let shown = windows.into_iter().filter(|window| !window.minimized);
    shown.map(|window| window.id).collect()
}
