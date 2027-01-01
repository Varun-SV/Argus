//! Web pages, in an installed Chrome, Chromium or Edge (ARG-06, ARG-13, ARG-32, ARG-33).
//!
//! Each run gets a browser of its own, without a window and with a fresh profile. Argus talks
//! to it over two private pipes, so no other program can use it meanwhile.

mod find;
mod keys;
mod line;
mod session;

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use argus_core::actions::{Action, Click, Kind};
use argus_core::python::{is_space, repr_str};
use argus_core::stop::Stop;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::{Value, json};

use crate::{Abilities, Ability, Adapter, AdapterError, Element, Elements, Observation};
use line::Trouble;
use session::{HEIGHT, Session, WIDTH};

/// So many characters of a page are read.
const TEXT: usize = 1_000_000;
/// So many elements are listed. A model sees only the first ones, but a check looks at all.
const ELEMENTS: usize = 5000;
/// How far the wheel turns for one step.
const WHEEL: i64 = 100;
/// So often a page is looked at again that changes while Argus looks at it.
const LOOKS: usize = 5;
/// Most bytes of a picture for people elsewhere.
const LIVE_PICTURE: usize = 512 * 1024;
/// So often Argus looks whether the frames of a page have an address, and how long it waits
/// each time.
const FRAME_LOOKS: usize = 50;
const FRAME_PAUSE: Duration = Duration::from_millis(100);
const CHANGES: &str = "the page changes all the time, so nobody can read it";

/// A browser with one page.
#[derive(Debug)]
pub struct Browser {
    program: Option<PathBuf>,
    sandbox: bool,
    session: Option<Session>,
    /// The elements of the last observation, which are still in the page. An action names one
    /// of these and no other (ACT-01).
    nodes: Option<String>,
    /// Where the last click was. The wheel turns there.
    pointer: (f64, f64),
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            program: None,
            sandbox: true,
            session: None,
            nodes: None,
            pointer: centre(),
        }
    }
}

#[allow(clippy::cast_precision_loss)] // The page isn't that large.
fn picture(session: &mut Session, how: &Value) -> Option<Vec<u8>> {
    let picture = session.tell("Page.captureScreenshot", how.clone()).ok()?;
    BASE64_STANDARD.decode(picture["data"].as_str()?).ok()
}

fn centre() -> (f64, f64) {
    (WIDTH as f64 / 2.0, HEIGHT as f64 / 2.0)
}

fn refused(message: impl Into<String>) -> AdapterError {
    AdapterError::Refused(message.into())
}

fn failed(message: impl Into<String>) -> AdapterError {
    AdapterError::Failed(message.into())
}

impl From<Trouble> for AdapterError {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Refused(why) => Self::Failed(format!("the browser says: {why}")),
            Trouble::TimedOut => Self::Failed("the page doesn't answer".to_owned()),
            Trouble::Gone => Self::Failed("the page or the browser has crashed".to_owned()),
            Trouble::Stopped => Self::Stopped,
        }
    }
}

impl Browser {
    /// Use this browser, and not the first one that is installed.
    #[must_use]
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = Some(program.into());
        self
    }

    /// Let pages run without the walls that a browser builds around them. Only for computers
    /// where these can't be built, such as some containers. A run that does this has to be
    /// recorded as one, and evidence can't do that yet (specification C-03), so only tests of
    /// Argus itself use it.
    #[must_use]
    pub fn without_sandbox(mut self) -> Self {
        self.sandbox = false;
        self
    }

    /// The browser that is used if none is named. `None` if none is installed.
    #[must_use]
    pub fn installed() -> Option<PathBuf> {
        let found = find::installed(|name| std::env::var_os(name));
        found
            .into_iter()
            .find(|program| !find::is_confined(program))
    }

    fn program(&self) -> Result<PathBuf, AdapterError> {
        if let Some(program) = &self.program {
            if !program.is_file() {
                let message = format!("there is no browser at {}", program.display());
                return Err(refused(message));
            }
            return Ok(program.clone());
        }
        Self::installed().ok_or_else(|| {
            let confined = find::installed(|name| std::env::var_os(name));
            let snap = if confined.is_empty() {
                ""
            } else {
                " The Chromium here comes as a Snap or Flatpak, which Argus can't use."
            };
            refused(format!(
                "no browser was found for this test. Install Google Chrome or Microsoft Edge.{snap}"
            ))
        })
    }

    fn session(&mut self) -> Result<&mut Session, AdapterError> {
        let session = self.session.as_mut();
        session.ok_or_else(|| refused("no page is open"))
    }

    /// Look once. `None` if the page changed meanwhile.
    fn look(session: &mut Session) -> Result<Option<(Value, String)>, Trouble> {
        let limits = vec![json!({"value": TEXT}), json!({"value": ELEMENTS})];
        let parts = |session: &mut Session| {
            let found = session.call("look", limits, true)?;
            let found = found.as_str().unwrap_or_default().to_owned();
            let part = |name: &str| format!("function () {{ return this.{name}; }}");
            let seen = session.of_object(&found, &part("seen"), Vec::new(), false)?;
            let nodes = session.of_object(&found, &part("nodes"), Vec::new(), true)?;
            session.forget(&found)?;
            Ok((seen, nodes.as_str().unwrap_or_default().to_owned()))
        };
        match parts(session) {
            Ok(found) => Ok(Some(found)),
            // The functions or their result went away with the page that they were in.
            Err(Trouble::Refused(_)) => {
                session.start_anew();
                Ok(None)
            }
            Err(trouble) => Err(trouble),
        }
    }

    /// Whether an element can be used, and what the page says about it.
    fn ready(&mut self, element: i64, typing: bool) -> Result<Value, AdapterError> {
        let what = if typing { "type" } else { "click" };
        let again = "Look again and use a number from the list.";
        let nodes = self.nodes.clone();
        let session = self.session()?;
        let stale = || {
            refused(format!(
                "element {element} is stale, because the page has changed. {again}"
            ))
        };
        let nodes = nodes.ok_or_else(stale)?;
        let arguments = vec![
            json!({"objectId": nodes}),
            json!({"value": element}),
            json!({"value": typing}),
        ];
        let ready = match session.call("ready", arguments, false) {
            Err(Trouble::Refused(_)) => return Err(stale()),
            ready => ready?,
        };
        let Some(problem) = ready["problem"].as_str() else {
            return Ok(ready);
        };
        let tag = ready["tag"].as_str().unwrap_or_default();
        Err(match problem {
            "unknown" => refused(format!(
                "element {element} is not in the current observation. {again}"
            )),
            "stale" => stale(),
            "hidden" => refused(format!(
                "element {element} cannot {what}: it is not visible"
            )),
            "disabled" => refused(format!("element {element} cannot {what}: it is disabled")),
            "not editable" => {
                let kind = match ready["type"].as_str() {
                    Some(kind) if tag == "input" => format!("input[type={kind}]"),
                    _ => tag.to_owned(),
                };
                refused(format!(
                    "element {element} ({kind}) is not editable, so nothing can be typed into it"
                ))
            }
            "covered" => {
                let by = ready["by"].as_str().unwrap_or("something");
                refused(format!("element {element} cannot {what}: a {by} covers it"))
            }
            other => refused(format!("element {element} cannot {what}: it is {other}")),
        })
    }

    fn click(&mut self, x: f64, y: f64) -> Result<(), AdapterError> {
        self.pointer = (x, y);
        let session = self.session()?;
        let is_frame = session.is_frame_at(x, y)?;
        for (kind, held) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
            // The page can show something else as soon as the pointer is there.
            if kind == "mousePressed" && session.is_frame_at(x, y)? != is_frame {
                let message = "something else came under the pointer, so it didn't click";
                return Err(failed(message));
            }
            let button = if kind == "mouseMoved" { "none" } else { "left" };
            let count = i32::from(kind != "mouseMoved");
            let event = json!({
                "type": kind, "x": x, "y": y, "button": button, "buttons": held,
                "clickCount": count,
            });
            session.tell("Input.dispatchMouseEvent", event)?;
        }
        Ok(())
    }

    fn press(&mut self, events: impl IntoIterator<Item = Value>) -> Result<(), AdapterError> {
        let session = self.session()?;
        session.be_drawn()?;
        for event in events {
            session.tell("Input.dispatchKeyEvent", event)?;
        }
        Ok(())
    }

    /// Type a text wherever the keyboard goes. A line end can send a form, and the page after it
    /// may be one where nothing is allowed. So the rest isn't typed then. Nor is it if the page
    /// gives the keyboard to a frame meanwhile.
    fn write(&mut self, text: &str) -> Result<String, AdapterError> {
        let mut typed = String::new();
        let page = self.session()?.be_drawn()?;
        let frames = self.session()?.frames_with_keyboard()?;
        for ch in text.chars() {
            let stays = match &page {
                Some(page) if typed.ends_with('\n') => self.session()?.stays(page)?,
                Some(page) => self.session()?.be_drawn()?.as_ref() == Some(page),
                None => false,
            };
            if !stays {
                return Ok(format!(
                    "typed only {}, because the page changed then",
                    repr_str(&typed)
                ));
            }
            if !typed.is_empty() && self.session()?.frames_with_keyboard()? != frames {
                return Ok(format!(
                    "typed only {}, because the page gave the keyboard to something else then",
                    repr_str(&typed)
                ));
            }
            if let Some(events) = keys::of_sign(ch) {
                self.press(events)?;
            } else {
                let text = json!({"text": ch.to_string()});
                self.session()?.tell("Input.insertText", text)?;
            }
            typed.push(ch);
        }
        Ok(format!("typed {}", repr_str(text)))
    }

    /// Put a text in place of what an element holds, and look whether it has it (ACT-06).
    fn fill(&mut self, element: i64, text: &str) -> Result<String, AdapterError> {
        let about = self.ready(element, true)?;
        let secret = about["type"] == "password";
        let label = if secret {
            format!("element {element} (password field)")
        } else {
            format!("element {element}")
        };
        let node =
            |nodes: &Option<String>| vec![json!({"objectId": nodes}), json!({"value": element})];
        let mut arguments = node(&self.nodes);
        arguments.push(json!({"value": text}));
        let filled = self.session()?.call("fill", arguments, false)?;
        if let Some(problem) = filled["problem"].as_str() {
            if problem == "no such option" {
                let options = filled["options"].as_array().into_iter().flatten();
                let options: Vec<String> = options
                    .filter_map(Value::as_str)
                    .map(|option| repr_str(option.trim()))
                    .collect();
                let message = format!("{label} has no option {}", repr_str(text));
                return Err(failed(format!("{message}. It has: {}", options.join(", "))));
            }
            return Err(failed(format!("{label} doesn't take the keyboard")));
        }
        let chosen = filled["chosen"].as_str();
        if filled["done"] != true {
            if text.is_empty() {
                let delete = argus_core::actions::KeyChord::parse("delete");
                self.press(delete.iter().flat_map(keys::of_chord))?;
            } else {
                let session = self.session()?;
                if session.is_frame_focused()? {
                    return Err(failed(format!("{label} doesn't keep the keyboard")));
                }
                session.tell("Input.insertText", json!({"text": text}))?;
            }
        }
        let arguments = node(&self.nodes);
        let holds = self.session()?.call("value", arguments, false);
        let Ok(Value::String(holds)) = holds else {
            return Err(failed(format!("nobody can tell what {label} holds now")));
        };
        let start = |text: &str| repr_str(&text.chars().take(80).collect::<String>());
        if let Some(chosen) = chosen {
            // The page may not like it, and go back to what was chosen before.
            return if holds == chosen {
                Ok(format!("chose {} in {label}", repr_str(chosen.trim())))
            } else {
                let (wanted, holds) = (start(chosen.trim()), start(holds.trim()));
                Err(failed(format!(
                    "{label} did not keep {wanted}: {holds} is chosen now"
                )))
            };
        }
        if same(&holds, &about) == same(text, &about) {
            return Ok(if secret {
                format!("filled {label} with {} characters", text.chars().count())
            } else {
                format!("filled {label} with {}", repr_str(text))
            });
        }
        Err(failed(if secret {
            format!("{label} did not take the text as it was typed (it isn't shown)")
        } else {
            let (wanted, holds) = (start(text), start(&holds));
            format!("{label} did not take the text: typed {wanted}, and it holds {holds}")
        }))
    }
}

impl Adapter for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn launch(&mut self, target: &str, stop: &Stop) -> Result<(), AdapterError> {
        self.close()?;
        let program = self.program()?;
        let session = Session::start(&program, self.sandbox, stop);
        let wrong = |what: String| {
            if stop.is_stopped() {
                return AdapterError::Stopped;
            }
            failed(what)
        };
        let mut session =
            session.map_err(|why| wrong(format!("{} can't be used: {why}", program.display())))?;
        let opened = session.open(target);
        opened.map_err(|why| wrong(format!("{} can't be opened: {why}", repr_str(target))))?;
        self.session = Some(session);
        self.pointer = centre();
        Ok(())
    }

    fn observe(&mut self, with_picture: bool) -> Result<Observation, AdapterError> {
        let old = self.nodes.take();
        let gone = || Observation {
            alive: false,
            ..Observation::new("(no page)")
        };
        let Some(session) = &mut self.session else {
            return Ok(gone());
        };
        if let Some(old) = old {
            // It may have gone away with its page.
            let _ = session.forget(&old);
        }
        let mut found = None;
        for _ in 0..LOOKS {
            found = match Self::look(session) {
                Ok(found) => found,
                Err(Trouble::Gone) => None,
                Err(trouble) => return Err(trouble.into()),
            };
            if found.is_some() || !session.is_alive() {
                break;
            }
        }
        let Some((seen, nodes)) = found else {
            if session.is_alive() {
                return Err(failed(CHANGES));
            }
            return Ok(Observation {
                error: Some("the page or the browser has crashed".to_owned()),
                ..gone()
            });
        };
        let text = |name: &str| seen[name].as_str().unwrap_or_default();
        let mut observation = Observation::new(text("title"));
        observation.address = Some(text("address").to_owned());
        observation.page_text = Some(plain_text(text("text")));
        observation.elements = elements(&seen["elements"]);
        observation.is_cut = seen["cut"] == true;
        observation.dialogs = session.dialogs();
        if with_picture {
            // Without one, the texts and elements still say a lot.
            observation.picture = picture(session, &json!({"format": "png"}));
        }
        self.nodes = Some(nodes);
        Ok(observation)
    }

    fn live_picture(&mut self) -> Option<Vec<u8>> {
        let session = self.session.as_mut()?;
        // The window is small enough. A page full of photos needs more than one try.
        [70, 45, 25]
            .iter()
            .filter_map(|quality| picture(session, &json!({"format": "jpeg", "quality": quality})))
            .find(|picture| picture.len() <= LIVE_PICTURE)
    }

    fn address(&mut self) -> Result<Option<String>, AdapterError> {
        let session = self.session()?;
        for _ in 0..LOOKS {
            match session.call("address", Vec::new(), false) {
                // The page went away.
                Err(Trouble::Refused(_)) => session.start_anew(),
                address => return Ok(address?.as_str().map(str::to_owned)),
            }
        }
        Err(failed(CHANGES))
    }

    fn abilities(&mut self) -> Abilities {
        let optional = Elements::Optional;
        let notes = [
            "Prefer element_id values from the UI tree over coordinates.",
            "Key actions use Argus canonical syntax such as ctrl+s; Playwright-specific syntax \
             is not accepted.",
        ];
        Abilities {
            actions: vec![
                Ability::Click {
                    click: Click::Single,
                    elements: optional,
                    points: true,
                },
                Ability::Type(optional),
                Ability::Key(&[]),
                Ability::Navigate,
                Ability::Scroll,
                Ability::Wait { for_text: false },
                Ability::Done,
            ],
            notes: notes.map(str::to_owned).to_vec(),
        }
    }

    fn check(&mut self, action: &Action) -> Result<(), AdapterError> {
        self.abilities().allow(self.name(), action)?;
        // Whether it reaches its element is another question.
        if let Kind::Click(_, place) = action.kind()
            && place.element.is_none()
            && let Some((x, y)) = place.point
            && !((0..WIDTH).contains(&x) && (0..HEIGHT).contains(&y))
        {
            return Err(refused(format!(
                "({x},{y}) is outside of the page, which is {WIDTH} wide and {HEIGHT} high"
            )));
        }
        Ok(())
    }

    fn reach(&mut self, action: &Action) -> Result<(), AdapterError> {
        match action.kind() {
            Kind::Click(_, place) => place.element.map(|element| (element, false)),
            Kind::Type { element, .. } => element.map(|element| (element, true)),
            _ => None,
        }
        .map_or(Ok(()), |(element, typing)| {
            self.ready(element, typing).map(|_| ())
        })
    }

    fn frames(&mut self, action: &Action) -> Result<Vec<String>, AdapterError> {
        #[allow(clippy::cast_precision_loss)] // It lies inside of the page.
        let point = match action.kind() {
            Kind::Click(_, place) => match (place.element, place.point) {
                (Some(element), _) => {
                    // An element can have a frame in its middle.
                    let ready = self.ready(element, false)?;
                    let at = |name: &str| ready[name].as_f64().unwrap_or_default();
                    Some((at("x"), at("y")))
                }
                (None, point) => point.map(|(x, y)| (x as f64, y as f64)),
            },
            Kind::Scroll { .. } => Some(self.pointer),
            Kind::Key(_) | Kind::Type { element: None, .. } => None,
            _ => return Ok(Vec::new()),
        };
        let session = self.session()?;
        let gets_there = match point {
            Some((x, y)) => session.is_frame_at(x, y)?,
            None => session.is_frame_focused()?,
        };
        if !gets_there {
            return Ok(Vec::new());
        }
        let mut frames = session.frames()?;
        for _ in 0..FRAME_LOOKS {
            // One that has just begun to load has no address yet.
            if !frames.iter().any(String::is_empty) {
                break;
            }
            thread::sleep(FRAME_PAUSE);
            frames = session.frames()?;
        }
        if frames.is_empty() || frames.iter().any(String::is_empty) {
            return Err(refused(
                "it would get to a part of the page that Argus can't tell the address of",
            ));
        }
        Ok(frames)
    }

    fn act(&mut self, action: &Action, stop: &Stop) -> Result<String, AdapterError> {
        self.session()?;
        self.abilities().allow(self.name(), action)?;
        match action.kind() {
            Kind::Click(_, place) => match (place.element, place.point) {
                (Some(element), _) => {
                    let ready = self.ready(element, false)?;
                    let at = |name: &str| ready[name].as_f64().unwrap_or_default();
                    self.click(at("x"), at("y"))?;
                    Ok(format!("clicked element {element}"))
                }
                (None, Some((x, y))) => {
                    #[allow(clippy::cast_precision_loss)] // It lies inside of the page.
                    self.click(x as f64, y as f64)?;
                    Ok(format!("clicked ({x},{y})"))
                }
                (None, None) => Err(refused("a click needs an element or a point")),
            },
            Kind::Type {
                text,
                element: Some(element),
            } => self.fill(*element, text),
            Kind::Type {
                text,
                element: None,
            } => self.write(&text.replace("\r\n", "\n")),
            Kind::Key(chord) => {
                self.press(keys::of_chord(chord))?;
                Ok(format!("pressed {chord}"))
            }
            Kind::Navigate(address) => {
                self.nodes = None;
                let opened = self.session()?.open(address);
                opened.map_err(|why| {
                    if stop.is_stopped() {
                        return AdapterError::Stopped;
                    }
                    failed(format!("{} can't be opened: {why}", repr_str(address)))
                })?;
                Ok(format!("navigated to {address}"))
            }
            Kind::Scroll { up, amount } => {
                let distance = i64::from(*amount) * WHEEL;
                let (x, y) = self.pointer;
                let wheel = json!({
                    "type": "mouseWheel", "x": x, "y": y, "deltaX": 0,
                    "deltaY": if *up { -distance } else { distance },
                });
                self.session()?.tell("Input.dispatchMouseEvent", wheel)?;
                Ok(format!("scrolled {}", if *up { "up" } else { "down" }))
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
        self.nodes = None;
        let Some(mut session) = self.session.take() else {
            return Ok(());
        };
        session.end().map_err(failed)
    }
}

fn elements(seen: &Value) -> Vec<Element> {
    let elements = seen.as_array().into_iter().flatten().zip(0..);
    let elements = elements.map(|(element, id)| {
        let text = |name: &str| element[name].as_str().unwrap_or_default().to_owned();
        let edge = |index: usize| element["edges"][index].as_i64().unwrap_or_default();
        Element {
            id,
            kind: text("kind"),
            name: text("name"),
            hint: text("label"),
            state: text("state"),
            edges: [edge(0), edge(1), edge(2), edge(3)],
            enabled: element["enabled"] == true,
            checked: element["checked"].as_bool(),
            value: element["value"]
                .as_str()
                .map(|value| value.replace("\r\n", "\n")),
            near: element["near"].as_str().map(str::to_owned),
            depth: 0,
            actions: None,
        }
    });
    elements.collect()
}

/// A text as it reads: one space between words, and no empty lines.
fn plain_text(text: &str) -> String {
    let is_break = |ch: char| matches!(ch, '\n'..='\r' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}');
    let lines = text.split(is_break).map(|line| {
        let words = line.split(is_space).filter(|word| !word.is_empty());
        words.collect::<Vec<_>>().join(" ")
    });
    let lines = lines.filter(|line| !line.is_empty());
    lines.collect::<Vec<_>>().join("\n")
}

/// What an element holds, without what its kind changes on the way.
fn same(text: &str, about: &Value) -> String {
    let text = text.replace("\r\n", "\n");
    let is_field = about["tag"] == "input" || about["tag"] == "textarea";
    if !is_field {
        // An editor shows its text with spaces of its own, and without the last line break.
        return text
            .replace('\u{a0}', " ")
            .trim_end_matches('\n')
            .to_owned();
    }
    if about["type"] == "color" {
        return text.to_lowercase();
    }
    text
}
