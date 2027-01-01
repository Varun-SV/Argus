//! What an action was done to, in words that are still right in the next run.

use std::fmt;

use argus_adapters::{Element, Observation};
use argus_core::actions::{Action, Kind};
use argus_core::python::repr_str;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Recorded, State, secret};

/// The first characters of a text tell enough.
const LONGEST: usize = 200;

/// What a model may say about an action that the adapters know. The rest is talk.
const KNOWN: [&str; 12] = [
    "action",
    "amount",
    "command",
    "direction",
    "enter",
    "interactive",
    "keys",
    "path",
    "seconds",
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

fn begin(text: &str) -> String {
    text.trim().chars().take(LONGEST).collect()
}

fn near(element: &Element) -> Option<String> {
    let near = element.near.as_deref().map(begin);
    near.filter(|near| !near.is_empty())
}

impl Target {
    fn new(element: &Element) -> Self {
        Self {
            kind: element.kind.clone(),
            name: begin(&element.name),
            label: begin(&element.hint),
            near: None,
            checked: element.checked,
        }
    }

    /// Those that are called like this.
    fn namesakes<'a>(&self, seen: &'a Observation) -> Vec<&'a Element> {
        let elements = seen.elements.iter().filter(|element| {
            element.kind == self.kind
                && begin(&element.name) == self.name
                && begin(&element.hint) == self.label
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
        if namesakes.len() > 1 {
            target.near = near(element);
            let same = namesakes.iter().filter(|other| near(other) == target.near);
            if target.near.is_none() || same.count() > 1 {
                return Err(format!("nothing tells {target} apart from others like it"));
            }
        }
        Ok(target)
    }

    /// The one element that this is now (REC-02).
    ///
    /// # Errors
    /// There is none, or nobody can tell which one it is.
    pub(crate) fn find<'a>(&self, seen: &'a Observation) -> Result<&'a Element, String> {
        let mut found = self.namesakes(seen);
        if self.near.is_some() {
            found.retain(|element| near(element) == self.near);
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
    /// What is typed next goes into a field for a secret.
    is_in_secret: bool,
}

impl Taken {
    /// It can't be recorded.
    pub(crate) fn spoil(&mut self, why: &str) {
        self.problem.get_or_insert_with(|| why.to_owned());
    }

    pub(super) fn actions(self) -> Result<Vec<Recorded>, String> {
        match self.problem {
            Some(problem) => Err(problem),
            None if self.actions.is_empty() => Err("nothing was done".to_owned()),
            None => Ok(self.actions),
        }
    }

    /// An action of the recording was done again.
    pub(crate) fn again(&mut self, action: &Recorded) {
        if action.on.is_some() {
            self.is_in_secret = action.secret.is_some();
        }
        self.actions.push(action.clone());
    }

    /// The model did something. `step` is the sentence, and `seen` is what there was before.
    pub(crate) fn add(&mut self, answer: &Value, seen: &Observation, step: &str) {
        if self.problem.is_some() {
            return;
        }
        match self.describe(answer, seen, step) {
            Ok(action) => self.actions.push(action),
            Err(problem) => self.problem = Some(problem),
        }
    }

    fn describe(
        &mut self,
        answer: &Value,
        seen: &Observation,
        step: &str,
    ) -> Result<Recorded, String> {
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
            self.is_in_secret = element.is_some_and(is_for_secret);
        } else if seen.address.is_none() {
            self.is_in_secret = asks_for_secret(seen);
        }
        let mut secret = None;
        match action.kind() {
            Kind::Type { text, .. } if self.is_in_secret && !text.is_empty() => {
                secret = Some(text.clone());
            }
            Kind::Key(key) if self.is_in_secret && key.key().chars().count() == 1 => {
                if !key.ctrl() && !key.alt() {
                    return Err("it types a secret key by key".to_owned());
                }
            }
            Kind::Type { text, .. } | Kind::Run(text) | Kind::Navigate(text) => {
                secret = secret::given_in(text);
                let is_choice = on.as_ref().is_some_and(|on| on.kind == "select");
                if !is_choice && let Some(word) = copied(text, seen, step) {
                    return Err(format!(
                        "it uses {}, which the application showed and could change",
                        repr_str(word)
                    ));
                }
            }
            _ => {}
        }
        Ok(Recorded {
            what,
            on,
            from: State::of(seen),
            secret,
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
    let texts = [&seen.stdout, &seen.stderr].into_iter().flatten();
    let mut last = texts.filter_map(|text| text.lines().rfind(|line| !line.trim().is_empty()));
    last.any(secret::is_asked_for)
}

/// A word with a number in it that comes from the application, such as the number of an order
/// or a code. The next run will have another one.
fn copied<'a>(text: &'a str, seen: &Observation, step: &str) -> Option<&'a str> {
    let printed = [&seen.stdout, &seen.stderr, &seen.page_text];
    let shows = |word: &str| {
        let mut texts = printed.into_iter().flatten();
        texts.any(|text| text.contains(word))
            || seen
                .elements
                .iter()
                .any(|element| element.name.contains(word))
    };
    text.split_whitespace().find(|word| {
        let digits = word.chars().filter(char::is_ascii_digit).count();
        digits > 2 && !step.contains(*word) && shows(word)
    })
}

#[cfg(test)]
mod tests {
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
        ] {
            let mut taken = Taken::default();
            let answer = json!({"action": "type", "text": text, "element_id": 0, "why": "x"});
            taken.add(&answer, &seen, step);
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
            taken.add(&answer, &page(vec![field.clone()]), "Log in with abc");
            taken.add(
                &json!({"action": "type", "text": "abc"}),
                &page(vec![field]),
                "",
            );
            taken.actions().unwrap()[1].secret.clone()
        };
        assert_eq!(secret(field("Word", None)).as_deref(), Some("abc"));
        assert_eq!(secret(field("Your PIN", Some(""))).as_deref(), Some("abc"));
        assert_eq!(secret(field("Name", Some(""))), None);

        let mut program = Observation::new("cli");
        program.stderr = Some("Hello\nPassword: ".to_owned());
        let mut taken = Taken::default();
        taken.add(&json!({"action": "type", "text": "abc"}), &program, "");
        assert_eq!(taken.actions().unwrap()[0].secret.as_deref(), Some("abc"));
    }
}
