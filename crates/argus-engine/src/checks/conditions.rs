//! The newer kinds of checks (CHK-02 in `docs/trusted-verdicts.md`).
//!
//! Most say something about what isn't there, or about all that is there. An application that
//! has crashed shows nothing at all, so each of them fails then. Where Argus sees only a part,
//! it says that it can't tell.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _};
use std::ops::Range;
use std::path::{Path, PathBuf};

use argus_adapters::{Element, End, Observation};
use argus_core::python::{repr_str, strip};
use argus_core::spec::{Assertion, Condition, GuestPath, Wanted, Which};
use regex::Regex;

use super::Answer;

/// Most bytes of a file that are read for a check.
const LARGEST_FILE: u64 = 32 * 1024 * 1024;

/// Where a condition is looked for.
pub(super) struct Place<'a> {
    pub(super) seen: &'a Observation,
    pub(super) assertion: Assertion,
    pub(super) is_cli: bool,
    pub(super) project: &'a Path,
}

/// Whether the condition holds, and what is there.
pub(super) fn evaluate(condition: &Condition, place: &Place<'_>) -> (Answer, String) {
    let problem = place.shows_nothing();
    match (condition, problem) {
        (Condition::File(path, text), _) => file(place.project, path, text.as_deref()),
        (_, Some(problem)) => (Answer::Fails, problem),
        (Condition::NoText(text), None) => place.no_text(text),
        (Condition::Elements(which, wanted), None) => elements(which, wanted, place.seen),
        (Condition::Pattern(pattern), None) => place.pattern(pattern),
    }
}

/// A text that the application shows.
struct Text<'a> {
    text: &'a str,
    /// Something is missing before it.
    is_cut_before: bool,
    /// Something may be missing after it.
    is_cut_after: bool,
}

impl Text<'_> {
    /// Where the pattern is found. What is missing could change where a text, a line or a word
    /// begins or ends, so the pattern has to be found whatever is there.
    fn find(&self, pattern: &Regex) -> Option<Range<usize>> {
        if !self.is_cut_before && !self.is_cut_after {
            return Some(pattern.find(self.text)?.range());
        }
        // A pattern sees no more of it than whether it is a letter, in the sense of ASCII or of
        // Unicode, or the end of a line.
        let unknown: &[&str] = &["x", "é", " ", "\n", "\r"];
        let beside = |is_cut: bool| if is_cut { unknown } else { &[""] };
        let mut all = None;
        for before in beside(self.is_cut_before) {
            for after in beside(self.is_cut_after) {
                let whole = [before, self.text, after].concat();
                let found = pattern.find_at(&whole, before.len())?;
                let (start, end) = (found.start() - before.len(), found.end() - before.len());
                let end = end.min(self.text.len());
                // It may go on into what is missing, but must neither begin there nor need it.
                self.text.get(start..)?;
                let own = pattern.find_at(self.text, start)?.range();
                if own != (start..end) {
                    return None;
                }
                all = Some(own);
            }
        }
        all
    }
}

impl<'a> Place<'a> {
    /// Why nothing is there that could be looked at.
    fn shows_nothing(&self) -> Option<String> {
        let seen = self.seen;
        if !seen.alive {
            let problem = seen.error.as_deref().or(seen.stderr.as_deref());
            let problem: String = strip(problem.unwrap_or_default())
                .chars()
                .take(120)
                .collect();
            let what = if self.is_cli {
                "the command did not finish"
            } else {
                "the application is gone"
            };
            return Some(format!("{what}: {problem}"));
        }
        // What it printed until then still counts, but not what it didn't print.
        if let Some(End::Crashed(code)) = seen.end
            && self.assertion == Assertion::TextAbsent
        {
            return Some(format!("the command crashed (exit code {code})"));
        }
        // The browser shows a page of its own about a page that it can't get.
        let address = seen.address.as_deref().unwrap_or_default();
        let is_problem = address.starts_with("chrome-error:");
        is_problem.then(|| "the browser could not open the page".to_owned())
    }

    /// Every text in which a pattern can be found.
    fn texts(&self) -> Vec<Text<'a>> {
        let seen = self.seen;
        let printed = |text: &'a Option<String>, dropped: u64| Text {
            text: text.as_deref().unwrap_or_default(),
            is_cut_before: dropped > 0,
            is_cut_after: false,
        };
        // A program that printed nothing has an empty text. Anything else empty is no text.
        let stdout = printed(&seen.stdout, seen.dropped[0]);
        let stderr = printed(&seen.stderr, seen.dropped[1]);
        let mut texts = match self.assertion {
            Assertion::StdoutMatches => return vec![stdout],
            Assertion::StderrMatches => return vec![stderr],
            _ => vec![stdout, stderr],
        };
        let shown = |text: &'a str, is_cut_after: bool| Text {
            text,
            is_cut_before: false,
            is_cut_after,
        };
        // On the command line the title repeats the command, so the program didn't say it.
        if !self.is_cli {
            texts.push(shown(&seen.title, false));
            let names = seen.elements.iter().map(|element| element.name.as_str());
            let parts = seen.page_text.as_deref().into_iter().chain(names);
            texts.extend(parts.map(|text| shown(text, seen.is_cut)));
        }
        texts.retain(|text| !text.text.is_empty());
        texts
    }

    fn pattern(&self, pattern: &Regex) -> (Answer, String) {
        let texts = self.texts();
        let mut found = texts.iter().filter_map(|text| {
            let found = text.find(pattern)?;
            text.text.get(found)
        });
        if let Some(found) = found.next() {
            return (Answer::Holds, format!("text found: {}", begin(found)));
        }
        let missing = self.missing();
        if let Some(what) = &missing
            && texts.iter().any(|text| pattern.is_match(text.text))
        {
            let why = format!("whether a text fits the pattern depends on more: {what}");
            return (Answer::CannotTell, why);
        }
        let missing = missing.map(|what| format!(" ({what})")).unwrap_or_default();
        (Answer::Fails, format!("no text fits the pattern{missing}"))
    }

    /// The opposite of `text_visible`. A dialog counts too, because the browser closes it at
    /// once.
    fn no_text(&self, text: &str) -> (Answer, String) {
        let seen = self.seen;
        if self.is_cli {
            let text = text.to_lowercase();
            if self
                .texts()
                .iter()
                .any(|output| output.text.to_lowercase().contains(&text))
            {
                return (Answer::Fails, "text found in the program output".to_owned());
            }
        } else if seen.has_text(text) {
            let place = format!("text found in window \"{}\"", seen.title);
            return (Answer::Fails, place);
        } else if let Some(dialog) = seen.dialogs.iter().find(|dialog| is_in(text, dialog)) {
            let place = format!("text found in a dialog: {}", begin(dialog));
            return (Answer::Fails, place);
        }
        match self.missing() {
            Some(what) => (Answer::CannotTell, format!("text not found, but {what}")),
            None => (Answer::Holds, "text not found".to_owned()),
        }
    }

    /// What Argus doesn't see, in words.
    fn missing(&self) -> Option<String> {
        let [stdout, stderr] = self.seen.dropped;
        let dropped = match self.assertion {
            Assertion::StdoutMatches => stdout,
            Assertion::StderrMatches => stderr,
            _ => stdout + stderr,
        };
        if dropped > 0 {
            let what = format!("the program printed {dropped} bytes more than Argus keeps");
            return Some(what);
        }
        self.seen.is_cut.then(|| MORE.to_owned())
    }
}

const MORE: &str = "the application shows more than Argus reads";

/// A text with one space between its words, in which upper and lower case are the same.
fn plain(text: &str) -> String {
    let text = text.to_lowercase();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_in(part: &str, text: &str) -> bool {
    plain(text).contains(&plain(part))
}

fn begin(text: &str) -> String {
    let begin: String = text.chars().take(120).collect();
    repr_str(&begin)
}

fn elements(which: &Which, wanted: &Wanted, seen: &Observation) -> (Answer, String) {
    let (name, kind) = (plain(&which.name), which.kind.to_lowercase());
    let fits = |text: &String| {
        if which.is_whole {
            plain(text) == name
        } else {
            plain(text).contains(&name)
        }
    };
    let elements = seen.elements.iter().filter(|element| {
        (kind.is_empty() || element.kind.to_lowercase() == kind)
            && (fits(&element.name) || fits(&element.hint))
    });
    let found: Vec<&Element> = elements.collect();
    match wanted {
        Wanted::Count(least, most) => {
            let count = found.len() as u64;
            let actual = match found.as_slice() {
                [] => "no matching element".to_owned(),
                [one] => format!("1 matching element, {}", called(one)),
                all => format!("{} matching elements", all.len()),
            };
            let is_enough = count >= *least;
            match most {
                Some(most) if count > *most => (Answer::Fails, actual),
                None if is_enough => (Answer::Holds, actual),
                _ if seen.is_cut => (Answer::CannotTell, format!("{actual}, but {MORE}")),
                _ => (is_enough.into(), actual),
            }
        }
        Wanted::State {
            enabled,
            checked,
            value,
        } => {
            if found.is_empty() {
                let none = "no matching element";
                return if seen.is_cut {
                    (Answer::CannotTell, format!("{none}, but {MORE}"))
                } else {
                    (Answer::Fails, none.to_owned())
                };
            }
            let states = found.iter().map(|element| {
                let parts = [
                    enabled.map(|wanted| is_enabled(element, wanted)),
                    checked.map(|wanted| is_checked(element, wanted)),
                    value.as_deref().map(|wanted| holds(element, wanted)),
                ];
                let parts: Vec<_> = parts.into_iter().flatten().collect();
                if let Some(bad) = worst(&parts) {
                    return parts[bad].clone();
                }
                let parts: Vec<String> = parts.into_iter().map(|(_, what)| what).collect();
                (Answer::Holds, parts.join(" and "))
            });
            let states: Vec<_> = states.collect();
            let bad = worst(&states);
            let (answer, what) = &states[bad.unwrap_or(0)];
            let mut actual = format!("{} {what}", called(found[bad.unwrap_or(0)]));
            if bad.is_some() {
                return (*answer, actual);
            }
            if found.len() > 1 {
                actual += &format!(", and {} more as they should be", found.len() - 1);
            }
            // Another one could be among those that aren't in the list.
            if seen.is_cut {
                return (Answer::CannotTell, format!("{actual}, but {MORE}"));
            }
            (Answer::Holds, actual)
        }
    }
}

/// The first one that says no, or else the first one that can't tell.
fn worst(answers: &[(Answer, String)]) -> Option<usize> {
    let first = |bad: Answer| answers.iter().position(|(answer, _)| *answer == bad);
    first(Answer::Fails).or_else(|| first(Answer::CannotTell))
}

/// An element in a few words.
fn called(element: &Element) -> String {
    let name = [&element.name, &element.hint];
    let name = name.into_iter().find(|name| !name.is_empty());
    let name = name.map_or("(unnamed)", String::as_str);
    let name: String = name.chars().take(60).collect();
    format!("{} \"{name}\"", element.kind)
}

fn is_enabled(element: &Element, wanted: bool) -> (Answer, String) {
    let what = if element.enabled {
        "is enabled"
    } else {
        "is disabled"
    };
    ((element.enabled == wanted).into(), what.to_owned())
}

fn is_checked(element: &Element, wanted: bool) -> (Answer, String) {
    let what = match element.checked {
        Some(true) => "is checked",
        Some(false) => "is not checked",
        None => {
            return (
                Answer::CannotTell,
                "says nothing about being checked".to_owned(),
            );
        }
    };
    ((element.checked == Some(wanted)).into(), what.to_owned())
}

fn holds(element: &Element, wanted: &str) -> (Answer, String) {
    let Some(value) = &element.value else {
        let what = "holds nothing that Argus reads".to_owned();
        return (Answer::CannotTell, what);
    };
    let what = format!("holds {}", begin(value));
    ((*value == wanted.replace("\r\n", "\n")).into(), what)
}

/// What stands at a path of the project.
enum Found {
    Nothing,
    Other(&'static str),
    File(PathBuf),
}

fn find(project: &Path, path: &GuestPath) -> io::Result<Found> {
    let is_missing =
        |error: &io::Error| matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
    let found = match fs::canonicalize(project.join(path.as_str())) {
        Err(error) if is_missing(&error) => return Ok(Found::Nothing),
        found => found?,
    };
    // A link may lead anywhere.
    if !found.starts_with(fs::canonicalize(project)?) {
        return Ok(Found::Other("leads out of the project"));
    }
    let about = match fs::metadata(&found) {
        Err(error) if is_missing(&error) => return Ok(Found::Nothing),
        about => about?,
    };
    // Something else, such as a pipe, could be read forever.
    Ok(if about.is_file() {
        Found::File(found)
    } else if about.is_dir() {
        Found::Other("is a folder")
    } else {
        Found::Other("is no regular file")
    })
}

fn file(project: &Path, path: &GuestPath, text: Option<&str>) -> (Answer, String) {
    let unreadable =
        |error: io::Error| (Answer::CannotTell, format!("{path} can't be read: {error}"));
    let found = match find(project, path) {
        Ok(Found::Nothing) => return (Answer::Fails, format!("there is no {path}")),
        Ok(Found::Other(what)) => return (Answer::Fails, format!("{path} {what}")),
        Ok(Found::File(found)) => found,
        Err(error) => return unreadable(error),
    };
    let Some(text) = text else {
        return (Answer::Holds, format!("{path} is there"));
    };
    let mut bytes = Vec::new();
    let read = File::open(found).map(|file| file.take(LARGEST_FILE + 1));
    match read.and_then(|mut file| file.read_to_end(&mut bytes)) {
        Ok(_) if contains(&bytes, text) => (Answer::Holds, format!("text found in {path}")),
        Ok(count) if count as u64 > LARGEST_FILE => {
            let what = format!("text not found, but {path} is larger than what Argus reads");
            (Answer::CannotTell, what)
        }
        Ok(count) => (
            Answer::Fails,
            format!("text not found in {path} ({count} bytes)"),
        ),
        Err(error) => unreadable(error),
    }
}

/// Whether a file contains a text. `>` in Windows PowerShell writes UTF-16.
fn contains(bytes: &[u8], text: &str) -> bool {
    let units = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units = bytes.as_chunks().0.iter().copied().map(unit);
        String::from_utf16_lossy(&units.collect::<Vec<_>>())
    };
    let content = match bytes {
        [0xff, 0xfe, rest @ ..] => units(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => units(rest, u16::from_be_bytes),
        bytes => String::from_utf8_lossy(bytes).into_owned(),
    };
    let same = |text: &str| text.replace("\r\n", "\n").to_lowercase();
    same(&content).contains(&same(text))
}
