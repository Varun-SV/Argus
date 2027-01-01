//! Actions: what a model wants to do next in the application.
//!
//! A model answers with JSON, and what it answers can be anything. Here it becomes an
//! [`Action`], which has only known parts with possible values, or it is refused. Nothing
//! else reaches an application. What an action may touch is a second question, which the
//! [`Scope`] of the test answers.

mod keys;
mod scope;

use std::fmt;

use serde_json::{Map, Value};

pub use keys::KeyChord;
pub use scope::{CommandRule, Commands, Origin, Scope};

use crate::python::strip;
use crate::yaml;

/// Why an action is not carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    /// It is no usable action.
    Invalid(String),
    /// Argus never does it, whatever the test says.
    Forbidden(String),
    /// It lies outside of what this test may do.
    OutOfScope(String),
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Invalid(message) | Self::Forbidden(message) | Self::OutOfScope(message)) = self;
        f.write_str(message)
    }
}

impl std::error::Error for ActionError {}

fn invalid(message: impl Into<String>) -> ActionError {
    ActionError::Invalid(message.into())
}

/// How often and with which button something is clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    /// Once with the main button.
    Single,
    /// Twice with the main button.
    Double,
    /// Once with the other button.
    Right,
}

/// Where something is clicked. An action can name both, and the element counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Number of an element in the last observation.
    pub element: Option<i64>,
    /// Distance from the left and from the top.
    pub point: Option<(i64, i64)>,
}

/// What to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// Click on something.
    Click(Click, Place),
    /// Type a text, into an element if one is named.
    Type {
        /// The text.
        text: String,
        /// Number of the element in the last observation.
        element: Option<i64>,
    },
    /// Press a key, with others held down.
    Key(KeyChord),
    /// Turn the wheel.
    Scroll {
        /// Up, and not down.
        up: bool,
        /// How far, from 1 to 100.
        amount: u8,
    },
    /// Choose from a menu, such as `File > Save`.
    Menu(String),
    /// Let some time pass.
    Wait {
        /// How much, from 0 to 30.
        seconds: f64,
    },
    /// Open an address.
    Navigate(String),
    /// Run a command.
    Run(String),
    /// Say that the step is finished.
    Done {
        /// Whether it worked, if the model says so.
        success: Option<bool>,
    },
    /// Say that something is wrong in the application.
    ReportBug,
}

/// An action that can be carried out.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    kind: Kind,
    document: Map<String, Value>,
}

const NAMES: [&str; 13] = [
    "click",
    "done",
    "double_click",
    "execute",
    "key",
    "menu",
    "navigate",
    "report_bug",
    "right_click",
    "run",
    "scroll",
    "type",
    "wait",
];

impl Action {
    /// Check what a model answered.
    ///
    /// # Errors
    /// It is no usable action, or one that Argus never does.
    pub fn from_model(answer: &Value) -> Result<Self, ActionError> {
        let Value::Object(answer) = answer else {
            return Err(invalid("action must be a JSON object"));
        };
        let mut fields = Fields(answer.clone());
        let name = fields.text("action");
        let name = name.ok_or_else(|| invalid("action field must be a non-empty string"))?;
        let name = name.to_lowercase();
        fields.set("action", name.as_str());
        let kind = Kind::read(&name, &mut fields)?;
        if let Kind::Key(chord) = &kind
            && chord.leaves_the_application()
        {
            return Err(ActionError::Forbidden(format!(
                "system-level key combination '{chord}' is blocked"
            )));
        }
        Ok(Self {
            kind,
            document: fields.0,
        })
    }

    /// What to do.
    #[must_use]
    pub fn kind(&self) -> &Kind {
        &self.kind
    }

    /// The whole answer, with every part that matters written in one way. It also has what
    /// the model said beside it, such as `why`.
    #[must_use]
    pub fn document(&self) -> &Map<String, Value> {
        &self.document
    }
}

impl Kind {
    fn read(name: &str, fields: &mut Fields) -> Result<Self, ActionError> {
        Ok(match name {
            "click" => Self::Click(Click::Single, fields.place(name)?),
            "double_click" => Self::Click(Click::Double, fields.place(name)?),
            "right_click" => Self::Click(Click::Right, fields.place(name)?),
            "type" => {
                let text = fields.0.get("text");
                let text = text.ok_or_else(|| invalid("type requires text"))?;
                let text = yaml::Value::from(text).to_text();
                fields.set("text", text.as_str());
                let element = fields.element()?;
                Self::Type { text, element }
            }
            "key" => {
                let keys = fields
                    .0
                    .get("keys")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let chord = KeyChord::parse(keys)?;
                fields.set("keys", chord.to_string());
                Self::Key(chord)
            }
            "scroll" => {
                let direction = match fields.0.get("direction") {
                    Some(direction) => yaml::Value::from(direction).to_text(),
                    None => "down".to_owned(),
                };
                let direction = strip(&direction).to_lowercase();
                let up = match direction.as_str() {
                    "up" => true,
                    "down" => false,
                    _ => return Err(invalid("scroll direction must be 'up' or 'down'")),
                };
                let amount = match fields.0.get("amount") {
                    Some(amount) => yaml::Value::from(amount)
                        .to_integer()
                        .ok_or_else(|| invalid("scroll amount must be an integer"))?
                        .as_i64(),
                    None => Some(3),
                };
                let amount = amount
                    .and_then(|amount| u8::try_from(amount).ok())
                    .filter(|amount| (1..=100).contains(amount))
                    .ok_or_else(|| invalid("scroll amount must be between 1 and 100"))?;
                fields.set("direction", direction);
                fields.set("amount", amount);
                Self::Scroll { up, amount }
            }
            "wait" => {
                let seconds = match fields.0.get("seconds") {
                    Some(seconds) => yaml::Value::from(seconds).to_f64(),
                    None => Some(1.0),
                };
                let seconds = seconds.ok_or_else(|| invalid("wait seconds must be numeric"))?;
                if !(0.0..=30.0).contains(&seconds) {
                    return Err(invalid("wait seconds must be between 0 and 30"));
                }
                fields.set("seconds", seconds);
                Self::Wait { seconds }
            }
            "menu" => Self::Menu(fields.required(name, "path", "path")?),
            "navigate" => Self::Navigate(fields.required(name, "url", "url")?),
            "run" | "execute" => Self::Run(fields.required(name, "command", "command")?),
            "done" => Self::Done {
                success: match fields.0.get("success") {
                    None => None,
                    Some(Value::Bool(success)) => Some(*success),
                    Some(_) => return Err(invalid("done.success must be true or false")),
                },
            },
            "report_bug" => Self::ReportBug,
            _ => {
                return Err(invalid(format!(
                    "unknown action '{name}' — supported: {}",
                    NAMES.join(", ")
                )));
            }
        })
    }
}

/// The parts of an answer, as they are checked and written again.
struct Fields(Map<String, Value>);

impl Fields {
    fn set(&mut self, name: &str, value: impl Into<Value>) {
        self.0.insert(name.to_owned(), value.into());
    }

    /// Text without space around it. `None` if there is none.
    fn text(&self, name: &str) -> Option<String> {
        let text = strip(self.0.get(name)?.as_str()?);
        (!text.is_empty()).then(|| text.to_owned())
    }

    fn required(&mut self, kind: &str, name: &str, what: &str) -> Result<String, ActionError> {
        let text = self.text(name);
        let text = text.ok_or_else(|| invalid(format!("{kind} requires a non-empty {what}")))?;
        self.set(name, text.as_str());
        Ok(text)
    }

    fn whole(&mut self, name: &str, problem: &str) -> Result<Option<i64>, ActionError> {
        let Some(value) = self.0.get(name) else {
            return Ok(None);
        };
        let number = yaml::Value::from(value).to_i64();
        let number = number.ok_or_else(|| invalid(problem))?;
        self.set(name, number);
        Ok(Some(number))
    }

    fn element(&mut self) -> Result<Option<i64>, ActionError> {
        self.whole("element_id", "element_id must be an integer")
    }

    fn place(&mut self, kind: &str) -> Result<Place, ActionError> {
        let given = |name: &str| self.0.contains_key(name);
        let (has_x, has_y) = (given("x"), given("y"));
        if !given("element_id") && !has_x && !has_y {
            return Err(invalid(format!(
                "{kind} requires element_id or x/y coordinates"
            )));
        }
        let element = self.element()?;
        if has_x != has_y {
            return Err(invalid("coordinate actions require both x and y"));
        }
        let problem = "x and y must be integers";
        let point = self.whole("x", problem)?.zip(self.whole("y", problem)?);
        Ok(Place { element, point })
    }
}
