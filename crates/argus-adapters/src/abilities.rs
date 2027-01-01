use argus_core::actions::{Action, Click, Kind};

use crate::AdapterError;

/// Whether an action names an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elements {
    /// It has to.
    Required,
    /// It can.
    Optional,
    /// It can't.
    Never,
}

/// Something that can be done with an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ability {
    /// Click on an element, or on a point if it knows points.
    Click {
        /// How it is clicked.
        click: Click,
        /// Whether it is an element.
        elements: Elements,
        /// Whether it can be a point.
        points: bool,
    },
    /// Type a text.
    Type(Elements),
    /// Press a key. Only these, unless the list is empty.
    Key(&'static [&'static str]),
    /// Turn the wheel.
    Scroll,
    /// Choose from a menu.
    Menu,
    /// Open an address.
    Navigate,
    /// Run a command.
    Run,
    /// Let some time pass.
    Wait {
        /// It can end when some text appears.
        for_text: bool,
    },
    /// Say that the step is finished.
    Done,
}

/// What can be done with an application, and what a model has to know about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Abilities {
    /// Nothing else can be done. A model sees them in this order.
    pub actions: Vec<Ability>,
    /// Whole sentences for the model.
    pub notes: Vec<String>,
}

impl Abilities {
    /// Whether this action is one of them.
    ///
    /// # Errors
    /// It isn't, or not in this form.
    pub fn allow(&self, adapter: &str, action: &Action) -> Result<(), AdapterError> {
        let name = action.document().get("action");
        let name = name.and_then(|name| name.as_str()).unwrap_or_default();
        let refuse = |what: String| {
            let message = format!("action blocked: adapter '{adapter}' {what}");
            Err(AdapterError::Refused(message))
        };
        let elements = |rule: Elements, element: Option<i64>| match (rule, element) {
            (Elements::Required, None) => refuse(format!("requires element_id for '{name}'")),
            (Elements::Never, Some(_)) => refuse(format!("forbids element_id for '{name}'")),
            _ => Ok(()),
        };
        let allowed = self.actions.iter().find_map(|ability| {
            Some(match (ability, action.kind()) {
                (
                    Ability::Click {
                        click,
                        elements: rule,
                        points,
                    },
                    Kind::Click(wanted, place),
                ) if click == wanted => elements(*rule, place.element).and_then(|()| {
                    if place.point.is_some() && !points {
                        return refuse(format!("forbids coordinates for '{name}'"));
                    }
                    Ok(())
                }),
                (Ability::Type(rule), Kind::Type { element, .. }) => elements(*rule, *element),
                (Ability::Key(_), Kind::Key(_))
                | (Ability::Scroll, Kind::Scroll { .. })
                | (Ability::Menu, Kind::Menu(_))
                | (Ability::Navigate, Kind::Navigate(_))
                | (Ability::Run, Kind::Run(_))
                | (Ability::Wait { .. }, Kind::Wait { .. })
                | (Ability::Done, Kind::Done { .. }) => Ok(()),
                _ => return None,
            })
        });
        allowed.unwrap_or_else(|| refuse(format!("does not declare capability '{name}'")))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_what_is_listed_is_allowed() {
        let click = |click, elements, points| Ability::Click {
            click,
            elements,
            points,
        };
        let abilities = Abilities {
            actions: vec![
                click(Click::Single, Elements::Required, false),
                click(Click::Double, Elements::Never, true),
                Ability::Type(Elements::Required),
                Ability::Wait { for_text: false },
            ],
            notes: Vec::new(),
        };
        let allow = |action: serde_json::Value| {
            let action = Action::from_model(&action).unwrap();
            let refused = abilities.allow("windows", &action).err()?;
            Some(refused.to_string().replace("action blocked: adapter ", ""))
        };
        let refused = |text: &str| Some(format!("'windows' {text}"));
        for (action, answer) in [
            (json!({"action": "wait"}), None),
            (json!({"action": "click", "element_id": 1}), None),
            (json!({"action": "double_click", "x": 1, "y": 2}), None),
            (
                json!({"action": "click", "x": 1, "y": 2}),
                refused("requires element_id for 'click'"),
            ),
            (
                json!({"action": "click", "element_id": 1, "x": 1, "y": 2}),
                refused("forbids coordinates for 'click'"),
            ),
            (
                json!({"action": "double_click", "element_id": 1}),
                refused("forbids element_id for 'double_click'"),
            ),
            (
                json!({"action": "type", "text": "a"}),
                refused("requires element_id for 'type'"),
            ),
            (
                json!({"action": "right_click", "element_id": 1}),
                refused("does not declare capability 'right_click'"),
            ),
            (
                json!({"action": "execute", "command": "ls"}),
                refused("does not declare capability 'execute'"),
            ),
        ] {
            assert_eq!(allow(action.clone()), answer, "{action}");
        }
    }
}
