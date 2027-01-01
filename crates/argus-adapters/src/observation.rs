use std::fmt;

use argus_core::python::is_space;

/// How a program ended (CLI-07).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// By itself, with this code. What the code means is up to the test.
    Exited(i64),
    /// It crashed, or something outside of Argus ended it.
    Crashed(i64),
    /// There is no such program.
    NotFound,
    /// It took too long, so Argus stopped it.
    TimedOut,
    /// Somebody stopped the run.
    Stopped,
    /// An action interrupted it, and it ended.
    Interrupted(i64),
}

/// So many characters of a name are shown to a model.
const NAME: usize = 80;

/// A part of the application that can be named in an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    /// Its number. It only counts in the observation that it is from.
    pub id: i64,
    /// What it is, such as `Button`.
    pub kind: String,
    /// What it says. A model sees only its beginning.
    pub name: String,
    /// What describes it if it says nothing, such as the text beside a field. It can be
    /// something that nobody sees, so it doesn't prove that there is such a text.
    pub hint: String,
    /// More for a model, such as `checkbox, checked`.
    pub state: String,
    /// Its left, top, right and bottom edge.
    pub edges: [i64; 4],
    /// It can be used.
    pub enabled: bool,
    /// It is ticked or switched on. `None` if it can't be, or if nobody knows.
    pub checked: Option<bool>,
    /// What a field holds. It is for checks, and no model sees it. `None` if it is no field,
    /// or if it is for a password.
    pub value: Option<String>,
    /// What is written around it, if others say the same as it does, such as the rest of its
    /// line in a list. It is for recordings. `None` if nobody knows.
    pub near: Option<String>,
    /// How deep it lies in others.
    pub depth: usize,
    /// What can be done with it, if the adapter knows.
    pub actions: Option<Vec<&'static str>>,
}

impl fmt::Display for Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [&self.name, &self.hint].map(|name| name.trim_matches(is_space));
        let name = names.into_iter().find(|name| !name.is_empty());
        let name = name.unwrap_or("(unnamed)");
        let name: String = name.chars().take(NAME).collect();
        let indent = "  ".repeat(self.depth);
        write!(f, "{indent}[{}] {} \"{name}\"", self.id, self.kind)?;
        if !self.state.is_empty() {
            write!(f, " ({})", self.state)?;
        }
        if !self.enabled {
            f.write_str(" [disabled]")?;
        }
        if let Some(actions) = &self.actions {
            let actions = match actions.as_slice() {
                [] => "none".to_owned(),
                actions => actions.join(", "),
            };
            write!(f, " [actions: {actions}]")?;
        }
        let [left, top, right, bottom] = self.edges;
        write!(f, " @({left},{top},{right},{bottom})")
    }
}

/// What a terminal shows, without what has gone out at its top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// Its lines.
    pub text: String,
    /// The program draws on all of the screen, as an editor or a menu does. Others write one line
    /// after the other, as a shell does.
    pub is_drawn: bool,
}

/// What the application looks like at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// Title of its window or page. On the command line it is the command.
    pub title: String,
    /// What can be used in it.
    pub elements: Vec<Element>,
    /// A picture of it, as PNG.
    pub picture: Option<Vec<u8>>,
    /// The application can be used. A command that has ended can, because others follow it.
    pub alive: bool,
    /// Titles of the dialogs that are open.
    pub dialogs: Vec<String>,
    /// What went wrong, if something did.
    pub error: Option<String>,
    /// What the program printed.
    pub stdout: Option<String>,
    /// What its terminal shows now, if it has one. All of that is in `stdout` too.
    pub terminal: Option<Shown>,
    /// What it printed as errors.
    pub stderr: Option<String>,
    /// How much is missing at the beginning of each of the two, in bytes, because it printed
    /// too much.
    pub dropped: [u64; 2],
    /// The code that it ended with.
    pub exit_code: Option<i64>,
    /// How it ended.
    pub end: Option<End>,
    /// Address of the page.
    pub address: Option<String>,
    /// All the text that a page shows. Its elements leave some out.
    pub page_text: Option<String>,
    /// There are more elements or texts than Argus reads.
    pub is_cut: bool,
}

impl Observation {
    /// An application that runs, and shows nothing yet.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            elements: Vec::new(),
            picture: None,
            alive: true,
            dialogs: Vec::new(),
            error: None,
            stdout: None,
            terminal: None,
            stderr: None,
            dropped: [0, 0],
            exit_code: None,
            end: None,
            address: None,
            page_text: None,
            is_cut: false,
        }
    }

    /// Whether this text is anywhere in it. Upper and lower case count as the same.
    #[must_use]
    pub fn has_text(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        let has = |place: &str| place.to_lowercase().contains(&text);
        // On a page every space is a single one. Those at the ends of the text count, so that
        // " 0 errors" isn't found in "10 errors".
        let on_page = |page: &String| page.to_lowercase().contains(&single_spaces(&text));
        has(&self.title)
            || self.stdout.as_deref().is_some_and(has)
            || self.stderr.as_deref().is_some_and(has)
            || self.page_text.as_ref().is_some_and(on_page)
            || self.elements.iter().any(|element| has(&element.name))
    }
}

/// Every run of spaces in a line as one.
fn single_spaces(text: &str) -> String {
    let mut single = String::with_capacity(text.len());
    let mut after_space = false;
    for ch in text.chars() {
        let space = is_space(ch) && ch != '\n';
        if !space {
            single.push(ch);
        } else if !after_space {
            single.push(' ');
        }
        after_space = space;
    }
    single
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_read_as_in_python() {
        let mut element = Element {
            id: 7,
            kind: "Button".to_owned(),
            name: " Save ".to_owned(),
            hint: String::new(),
            state: String::new(),
            edges: [1, 2, 30, 40],
            enabled: true,
            checked: None,
            value: None,
            near: None,
            depth: 1,
            actions: None,
        };
        assert_eq!(element.to_string(), "  [7] Button \"Save\" @(1,2,30,40)");
        element.name.clear();
        element.enabled = false;
        element.actions = Some(Vec::new());
        let text = "  [7] Button \"(unnamed)\" [disabled] [actions: none] @(1,2,30,40)";
        assert_eq!(element.to_string(), text);
        element.actions = Some(vec!["click", "type"]);
        assert!(element.to_string().contains(" [actions: click, type] "));
        element.hint = "I agree".to_owned();
        element.state = "checkbox, checked".to_owned();
        assert!(
            element
                .to_string()
                .starts_with("  [7] Button \"I agree\" (checkbox, checked) ")
        );
    }

    #[test]
    fn text_is_found_everywhere() {
        let mut seen = Observation::new("Notepad");
        seen.stdout = Some("10 Errors\n".to_owned());
        seen.page_text = Some("Total 10 errors\nNext".to_owned());
        for text in ["notePAD", "10 errors", "total \t 10", "errors\nnext"] {
            assert!(seen.has_text(text), "{text}");
        }
        for text in [" 0 errors", "errors next"] {
            assert!(!seen.has_text(text), "{text}");
        }
    }
}
