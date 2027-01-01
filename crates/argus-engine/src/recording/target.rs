//! What an action was done to, in words that are still right in the next run.

use std::collections::HashSet;
use std::fmt;

use argus_adapters::{Element, Observation};
use argus_core::actions::{Action, Kind};
use argus_core::python::repr_str;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Recorded, State, secret};

/// Most characters of what an element is called, or of what is around it. A part of it could
/// be right for another one too.
const LONGEST: usize = 2000;

/// What a model may say about an action that the adapters know. The rest is talk.
const KNOWN: [&str; 13] = [
    "action",
    "amount",
    "command",
    "direction",
    "enter",
    "interactive",
    "keys",
    "path",
    "seconds",
    "terminal",
    "text",
    "until",
    "url",
];

/// An element.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    kind: String,
    /// What it says.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
    /// What describes it otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    label: String,
    /// What is written around it. It is only there if others said the same as it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    near: Option<String>,
    /// Whether it was ticked. A click on it would do the opposite now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked: Option<bool>,
}

fn near(element: &Element) -> Option<&str> {
    let near = element.near.as_deref().map(str::trim);
    near.filter(|near| !near.is_empty())
}

impl Target {
    fn new(element: &Element) -> Self {
        Self {
            kind: element.kind.clone(),
            name: element.name.trim().to_owned(),
            label: element.hint.trim().to_owned(),
            near: None,
            checked: element.checked,
        }
    }

    /// Those that are called like this.
    fn namesakes<'a>(&self, seen: &'a Observation) -> Vec<&'a Element> {
        let elements = seen.elements.iter().filter(|element| {
            element.kind == self.kind
                && element.name.trim() == self.name
                && element.hint.trim() == self.label
        });
        elements.collect()
    }

    /// Describe an element, so that it is found again and no other one is.
    fn of(id: i64, seen: &Observation) -> Result<Self, String> {
        let element = seen.elements.iter().find(|element| element.id == id);
        let element = element.ok_or_else(|| "its element isn't known".to_owned())?;
        let mut target = Self::new(element);
        if target.name.is_empty() && target.label.is_empty() {
            return Err(format!("the {} that it uses has no name", target.kind));
        }
        let namesakes = target.namesakes(seen);
        if seen.is_cut {
            return Err(format!(
                "there is too much to tell whether {target} is the only one"
            ));
        }
        if namesakes.len() > 1 {
            target.near = near(element).map(str::to_owned);
            let same = namesakes
                .iter()
                .filter(|other| near(other) == target.near.as_deref());
            if target.near.is_none() || same.count() > 1 {
                return Err(format!("nothing tells {target} apart from others like it"));
            }
        }
        if target.texts().any(|text| text.chars().count() > LONGEST) {
            return Err(format!("what {target} is called is too long"));
        }
        Ok(target)
    }

    /// The one element that this is now (REC-02).
    ///
    /// # Errors
    /// There is none, or nobody can tell which one it is.
    pub(crate) fn find<'a>(&self, seen: &'a Observation) -> Result<&'a Element, String> {
        // Another one could be in the part that nobody has read.
        if seen.is_cut {
            return Err(format!(
                "there is too much to tell whether {self} is the only one"
            ));
        }
        let mut found = self.namesakes(seen);
        if self.near.is_some() {
            found.retain(|element| near(element) == self.near.as_deref());
        }
        let element = match found.as_slice() {
            [] => return Err(format!("there is no {self}")),
            [one] => *one,
            all => return Err(format!("there are {} of {self}", all.len())),
        };
        if !element.enabled {
            return Err(format!("{self} can't be used"));
        }
        if element.checked != self.checked {
            return Err(format!("{self} is ticked already, or no longer"));
        }
        Ok(element)
    }

    pub(super) fn texts(&mut self) -> impl Iterator<Item = &mut String> {
        [&mut self.name, &mut self.label]
            .into_iter()
            .chain(&mut self.near)
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = [&self.name, &self.label].into_iter();
        let name = name.clone().find(|name| !name.is_empty());
        let short = |text: &str| text.chars().take(80).collect::<String>();
        write!(
            f,
            "{} \"{}\"",
            self.kind,
            short(name.map_or("", |name| name))
        )?;
        match &self.near {
            Some(near) => write!(f, " in {}", repr_str(&short(near))),
            None => Ok(()),
        }
    }
}

/// What was done in a step so far.
#[derive(Debug, Default)]
pub(crate) struct Taken {
    actions: Vec<Recorded>,
    /// Why it can't be recorded.
    problem: Option<String>,
    /// Where a text goes that is typed without an element.
    keyboard: Keyboard,
    /// The page where somebody could tell.
    page: Option<String>,
    /// All that the test itself says.
    given: String,
}

/// What has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Keyboard {
    /// Nobody can tell. A key such as Tab can lead anywhere.
    #[default]
    Unknown,
    /// A field that shows what it holds.
    Plain,
    /// A field for a secret.
    Secret,
}

impl Taken {
    /// Nothing yet. `given` is all that the test itself says.
    pub(crate) fn new(given: String) -> Self {
        Self {
            given,
            ..Self::default()
        }
    }

    /// It can't be recorded.
    pub(crate) fn spoil(&mut self, why: &str) {
        self.problem.get_or_insert_with(|| why.to_owned());
    }

    pub(super) fn actions(self) -> Result<Vec<Recorded>, String> {
        match self.problem {
            Some(problem) => Err(problem),
            None => Ok(self.actions),
        }
    }

    /// An action of the recording was done again.
    pub(crate) fn again(&mut self, action: &Recorded) {
        self.keyboard = if action.secrets.is_empty() {
            Keyboard::Unknown
        } else {
            Keyboard::Secret
        };
        self.actions.push(action.clone());
    }

    /// The model did something. `seen` is what there was before.
    pub(crate) fn add(&mut self, answer: &Value, seen: &Observation) {
        if self.problem.is_some() {
            return;
        }
        match self.describe(answer, seen) {
            Ok(action) => self.actions.push(action),
            Err(problem) => self.problem = Some(problem),
        }
    }

    fn describe(&mut self, answer: &Value, seen: &Observation) -> Result<Recorded, String> {
        let action = Action::from_model(answer).map_err(|error| error.to_string())?;
        let given = action.document().iter();
        let given =
            given.filter(|(name, value)| KNOWN.contains(&name.as_str()) && !value.is_null());
        let what: Map<String, Value> = given
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let element = match action.kind() {
            Kind::Click(_, place) => Some(
                place
                    .element
                    .ok_or("it clicks on a point, and not on an element")?,
            ),
            Kind::Type { element, .. } => *element,
            _ => None,
        };
        let on = element.map(|id| Target::of(id, seen)).transpose()?;
        if let Some(id) = element {
            let element = seen.elements.iter().find(|element| element.id == id);
            self.keyboard = match element {
                Some(element) if is_for_secret(element) => Keyboard::Secret,
                Some(element) if element.value.is_some() => Keyboard::Plain,
                _ => Keyboard::Unknown,
            };
            self.page.clone_from(&seen.address);
        } else if seen.address.is_none() {
            self.keyboard = if asks_for_secret(seen) {
                Keyboard::Secret
            } else {
                Keyboard::Plain
            };
        } else if self.keyboard == Keyboard::Plain && self.page != seen.address {
            // Another page can have given it to a field for a password.
            self.keyboard = Keyboard::Unknown;
        }
        let mut secrets = Vec::new();
        let writes = match action.kind() {
            Kind::Type { text, .. } => !text.is_empty(),
            Kind::Key(key) => key.writes(),
            _ => false,
        };
        if writes && self.keyboard == Keyboard::Unknown && on.is_none() {
            return Err("it types without saying where, and that could be a secret".to_owned());
        }
        match action.kind() {
            Kind::Type { text, .. } if writes && self.keyboard == Keyboard::Secret => {
                secrets.push(text.clone());
            }
            Kind::Key(_) if writes && self.keyboard == Keyboard::Secret => {
                return Err("it types a secret key by key".to_owned());
            }
            Kind::Key(_) => self.keyboard = Keyboard::Unknown,
            Kind::Type { text, .. } | Kind::Run(text) | Kind::Navigate(text) => {
                secrets = secret::given_in(text)?;
                let is_choice = on.as_ref().is_some_and(|on| on.kind == "select");
                if !is_choice && let Some(word) = copied(text, seen, &self.given) {
                    return Err(format!(
                        "it uses {}, which the application showed and could change",
                        repr_str(word)
                    ));
                }
            }
            _ => {}
        }
        let can_lead_on = match action.kind() {
            Kind::Navigate(_) | Kind::Menu(_) => true,
            // A new line can send a form.
            Kind::Type { text, .. } => text.contains(['\n', '\r']),
            _ => false,
        };
        if can_lead_on {
            self.keyboard = Keyboard::Unknown;
        }
        Ok(Recorded {
            what,
            on,
            from: State::of(seen),
            secrets,
        })
    }
}

/// Whether a field is for a secret. A page tells what its other fields hold.
fn is_for_secret(element: &Element) -> bool {
    let hides = matches!(element.kind.as_str(), "input" | "textarea") && element.value.is_none();
    let is_ticked = element.checked.is_some();
    (hides && !is_ticked)
        || [&element.name, &element.hint]
            .into_iter()
            .any(|name| secret::is_asked_for(name))
}

/// Whether a program of the command line asks for a secret.
fn asks_for_secret(seen: &Observation) -> bool {
    if let Some(screen) = &seen.terminal {
        // A program can ask anywhere on its screen, and have its buttons below that. If the line
        // is only an old one, a text is taken for a secret that is none, and that does no harm.
        return screen.text.lines().any(secret::is_asked_for);
    }
    let texts = [&seen.stdout, &seen.stderr].into_iter().flatten();
    let mut last = texts.filter_map(|text| text.lines().rfind(|line| !line.trim().is_empty()));
    last.any(secret::is_asked_for)
}

/// A word with a number in it that comes from the application, such as the number of an order
/// or a code. The next run can have another one. It can be a part of an argument, as in
/// `--id=48213`. A number that is only there by chance is taken for one too: then the model is
/// asked again, while a wrong one could prove the wrong thing.
fn copied<'a>(text: &'a str, seen: &Observation, given: &str) -> Option<&'a str> {
    let printed = [&seen.stdout, &seen.stderr, &seen.page_text];
    let printed = printed.into_iter().flatten().map(String::as_str);
    let names = seen.elements.iter().map(|element| element.name.as_str());
    let mut shown: Option<HashSet<&str>> = None;
    let has_digit = |word: &&str| word.contains(|ch: char| ch.is_ascii_digit());
    let given: HashSet<&str> = words(given).collect();
    words(text)
        .filter(has_digit)
        .filter(|word| !given.contains(word))
        .find(|word| {
            let shown = shown.get_or_insert_with(|| {
                let texts = printed.clone().chain(names.clone());
                texts.flat_map(words).filter(has_digit).collect()
            });
            shown.contains(word)
        })
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    let words = text.split(|ch: char| !ch.is_alphanumeric());
    words.filter(|word| !word.is_empty())
}

#[cfg(test)]
mod tests {
    use argus_adapters::Shown;
    use serde_json::json;

    use super::*;

    fn element(id: i64, name: &str, near: Option<&str>) -> Element {
        Element {
            id,
            kind: "button".to_owned(),
            name: name.to_owned(),
            hint: String::new(),
            state: String::new(),
            edges: [0; 4],
            enabled: true,
            checked: None,
            value: None,
            near: near.map(str::to_owned),
            depth: 0,
            actions: None,
        }
    }

    fn page(elements: Vec<Element>) -> Observation {
        Observation {
            elements,
            address: Some("https://a.test/".to_owned()),
            ..Observation::new("")
        }
    }

    #[test]
    fn only_one_element_fits() {
        let list = page(vec![
            element(0, "Delete", Some("Milk Delete")),
            element(1, "Delete", Some("Bread Delete")),
            element(2, "Add", None),
        ]);
        let bread = Target::of(1, &list).unwrap();
        assert_eq!(bread.to_string(), "button \"Delete\" in 'Bread Delete'");
        assert_eq!(bread.find(&list).unwrap().id, 1);
        assert_eq!(Target::of(2, &list).unwrap().find(&list).unwrap().id, 2);
        // The only one that is left is another one.
        let milk = page(vec![element(0, "Delete", None)]);
        assert!(bread.find(&milk).is_err());

        // R04: nobody can tell these apart, and one of them would be a guess.
        let same = page(vec![
            element(0, "Delete", Some("Delete")),
            element(1, "Delete", Some("Delete")),
        ]);
        assert!(
            Target::of(1, &same)
                .unwrap_err()
                .starts_with("nothing tells")
        );
        let only = Target::of(0, &milk).unwrap();
        assert!(only.find(&same).unwrap_err().starts_with("there are 2 of"));
        assert!(only.find(&list).is_err());
        assert!(Target::of(0, &page(vec![element(0, " ", None)])).is_err());

        // There is more, and nobody has read it.
        let mut part = milk.clone();
        part.is_cut = true;
        for problem in [Target::of(0, &part).err(), only.find(&part).err()] {
            assert!(problem.unwrap().starts_with("there is too much"));
        }
    }

    #[test]
    fn a_box_must_be_as_it_was() {
        let ticked = |checked, enabled| {
            page(vec![Element {
                checked: Some(checked),
                enabled,
                ..element(3, "I agree", None)
            }])
        };
        let agree = Target::of(3, &ticked(false, true)).unwrap();
        assert!(agree.find(&ticked(false, true)).is_ok());
        assert!(agree.find(&ticked(true, true)).is_err());
        assert!(agree.find(&ticked(false, false)).is_err());
    }

    #[test]
    fn a_long_name_counts_to_its_end() {
        let long = |end: &str| element(0, &format!("{}{end}", "word ".repeat(100)), None);
        let target = Target::of(0, &page(vec![long("one")])).unwrap();
        assert!(target.find(&page(vec![long("one")])).is_ok());
        assert!(target.find(&page(vec![long("two")])).is_err());
        let too_long = page(vec![element(0, &"word ".repeat(1000), None)]);
        let why = Target::of(0, &too_long).unwrap_err();
        assert!(why.ends_with("is called is too long"), "{why}");
    }

    #[test]
    fn what_the_application_made_up_is_not_recorded() {
        let mut seen = page(vec![Element {
            kind: "input".to_owned(),
            value: Some(String::new()),
            ..element(0, "Order", None)
        }]);
        seen.page_text = Some("Your order is 48213. Say help.".to_owned());
        for (text, step, is_recorded) in [
            ("48213", "Look up the order that was just made", false),
            ("48213", "Look up order 48213", true),
            ("help", "Ask what there is", true),
            ("99999", "Look up an order that isn't there", true),
            ("id=48213", "Look it up", false),
            ("order 48213/a", "Look it up", false),
            ("4821", "Look up an order that isn't there", true),
        ] {
            let mut taken = Taken::new(step.to_owned());
            let answer = json!({"action": "type", "text": text, "element_id": 0, "why": "x"});
            taken.add(&answer, &seen);
            let actions = taken.actions();
            assert_eq!(actions.is_ok(), is_recorded, "{text}: {actions:?}");
            if let Ok([action]) = actions.as_deref() {
                assert_eq!(
                    action.describe(),
                    format!("type \"{text}\" into input \"Order\"")
                );
                assert_eq!(action.what.len(), 2);
            }
        }
    }

    #[test]
    fn a_field_for_a_secret_is_known() {
        let field = |name: &str, value: Option<&str>| Element {
            kind: "input".to_owned(),
            value: value.map(str::to_owned),
            ..element(0, name, None)
        };
        let secret = |field: Element| {
            let mut taken = Taken::default();
            let answer = json!({"action": "click", "element_id": 0});
            taken.add(&answer, &page(vec![field.clone()]));
            taken.add(
                &json!({"action": "type", "text": "abc"}),
                &page(vec![field]),
            );
            taken.actions().unwrap()[1].secrets.clone()
        };
        assert_eq!(secret(field("Word", None)), ["abc"]);
        assert_eq!(secret(field("Your PIN", Some(""))), ["abc"]);
        assert!(secret(field("Name", Some(""))).is_empty());

        let mut program = Observation::new("cli");
        program.stderr = Some("Hello\nPassword: ".to_owned());
        let mut taken = Taken::default();
        taken.add(&json!({"action": "type", "text": "abc"}), &program);
        assert_eq!(taken.actions().unwrap()[0].secrets, ["abc"]);

        // In a terminal the question can be above something else.
        for (text, secrets) in [
            (
                "Sign in\n\nPassword: [      ]\n\n <OK>  <Cancel>",
                &["abc"][..],
            ),
            ("Your name: [      ]\n\n <OK>  <Cancel>", &[]),
        ] {
            let mut program = Observation::new("cli session");
            program.stdout = Some(text.to_owned());
            let text = text.to_owned();
            program.terminal = Some(Shown {
                text,
                is_drawn: true,
            });
            let mut taken = Taken::default();
            taken.add(&json!({"action": "type", "text": "abc"}), &program);
            assert_eq!(taken.actions().unwrap()[0].secrets, secrets);
        }
    }

    #[test]
    fn nobody_guesses_where_a_text_goes() {
        let field = |id, name: &str, value: Option<&str>| Element {
            kind: "input".to_owned(),
            value: value.map(str::to_owned),
            ..element(id, name, None)
        };
        let fields = vec![field(0, "User", Some("")), field(1, "Word", None)];
        let seen = page(fields);
        let done = |actions: &[Value]| {
            let mut taken = Taken::new(String::new());
            for action in actions {
                taken.add(action, &seen);
            }
            taken
                .actions()
                .map(|actions| actions.last().unwrap().secrets.clone())
        };
        let click = |id: i64| json!({"action": "click", "element_id": id});
        let user = json!({"action": "type", "element_id": 0, "text": "maria"});
        let tab = json!({"action": "key", "keys": "tab"});
        let typed = json!({"action": "type", "text": "abc"});
        let letter = json!({"action": "key", "keys": "a"});
        let sign = json!({"action": "key", "keys": "shift+minus"});
        assert_eq!(done(&[click(0), typed.clone()]), Ok(Vec::new()));
        assert_eq!(done(&[click(1), typed.clone()]), Ok(vec!["abc".to_owned()]));
        assert!(done(&[user.clone(), tab.clone()]).is_ok());
        let away = json!({"action": "navigate", "url": "https://a.test/"});
        let sent = json!({"action": "type", "element_id": 0, "text": "maria\n"});
        for last in [&typed, &letter, &sign] {
            assert!(done(&[user.clone(), tab.clone(), last.clone()]).is_err());
            assert!(done(&[user.clone(), away.clone(), last.clone()]).is_err());
            assert!(done(&[sent.clone(), last.clone()]).is_err());
            assert!(done(std::slice::from_ref(last)).is_err());
        }
        // Nobody knows which of its keys are those of the secret.
        for key in [&letter, &sign] {
            assert!(done(&[click(1), key.clone()]).is_err());
            assert!(done(&[click(0), key.clone()]).is_ok());
        }
        assert!(done(&[click(1), json!({"action": "key", "keys": "ctrl+a"})]).is_ok());
        // The page has led somewhere else by itself.
        let mut elsewhere = seen.clone();
        elsewhere.address = Some("https://a.test/password".to_owned());
        let mut taken = Taken::new(String::new());
        taken.add(&user, &seen);
        taken.add(&typed, &elsewhere);
        assert!(taken.actions().is_err());
    }
}
