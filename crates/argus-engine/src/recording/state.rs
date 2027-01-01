//! What an application looked like before an action, in a form that small changes leave as it is.

use argus_adapters::Observation;
use argus_core::paths;
use serde::{Deserialize, Serialize};

/// A longer part of an address with digits in it is a name that a program made up.
const MADE_UP: usize = 16;

/// What it looked like.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct State {
    /// The page that was open, if the application has pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) page: Option<String>,
    /// A digest of its headings, of the titles of its windows, or of the line where a program
    /// waited for an answer.
    pub(crate) looks: String,
}

impl State {
    pub(crate) fn of(seen: &Observation) -> Self {
        let last_line = |text: &Option<String>| {
            let text = text.as_deref().unwrap_or_default();
            let last = text.lines().rfind(|line| !line.trim().is_empty());
            last.unwrap_or_default().trim().to_owned()
        };
        let mut looks = vec![last_line(&seen.stdout), last_line(&seen.stderr)];
        if seen.exit_code.is_some() {
            looks.push("ended".to_owned());
        }
        let headings = seen.elements.iter().filter(|element| {
            let kind = element.kind.as_str();
            matches!(kind, "h1" | "h2" | "h3")
        });
        looks.extend(headings.map(|heading| heading.name.clone()));
        if seen.address.is_none() && !seen.elements.is_empty() {
            // On the command line the title is the command, and here it is that of a window.
            looks.push(seen.title.trim().to_owned());
            looks.extend(seen.dialogs.iter().cloned());
        }
        let looks = looks.join("\n");
        // A number of messages or a time changes without the rest.
        let looks = looks.replace(|ch: char| ch.is_ascii_digit(), "#");
        Self {
            page: seen.address.as_deref().map(page),
            looks: paths::short_digest(&looks),
        }
    }
}

/// An address without what differs from one visit to the next, or could be a secret.
fn page(address: &str) -> String {
    let (address, route) = address.split_once('#').unwrap_or((address, ""));
    let address = address.split('?').next().unwrap_or_default();
    let Some((scheme, rest)) = address.split_once("://") else {
        // The rest of `data:` is the page itself.
        let scheme = address.split(':').next().unwrap_or_default();
        return format!("{scheme}:");
    };
    let (place, path) = rest.split_once('/').unwrap_or((rest, ""));
    let place = place.rsplit('@').next().unwrap_or_default();
    // Some applications keep the name of their page here.
    let route = route.split('?').next().unwrap_or_default();
    let is_route = route.starts_with('/') || route.starts_with("!/");
    let route = if is_route {
        format!("#{}", steady(route))
    } else {
        String::new()
    };
    format!("{scheme}://{place}/{}{route}", steady(path))
}

/// A path with a `*` for each part that is a number or was made up.
fn steady(path: &str) -> String {
    let parts = path.split('/').map(|part| {
        let has_digit = part.contains(|ch: char| ch.is_ascii_digit());
        let is_number = has_digit && part.chars().all(|ch| ch.is_ascii_digit());
        let is_made_up = has_digit && part.chars().count() >= MADE_UP && !part.contains('.');
        if is_number || is_made_up { "*" } else { part }
    });
    parts.collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use argus_adapters::{Element, Observation};

    use super::*;

    #[test]
    fn an_address_keeps_what_stays() {
        for (address, kept) in [
            ("https://shop.test", "https://shop.test/"),
            ("https://shop.test/a/?q=1#top", "https://shop.test/a/"),
            ("https://me:pw@shop.test/a", "https://shop.test/a"),
            (
                "http://[::1]:80/v2/orders/812/",
                "http://[::1]:80/v2/orders/*/",
            ),
            (
                "https://shop.test/reset/0d4f2c6e-8a5b-4a57-9df0-2a4f8f1f7c11",
                "https://shop.test/reset/*",
            ),
            ("https://a.test/#/orders/8?x=1", "https://a.test/#/orders/*"),
            ("https://a.test/#!/b", "https://a.test/#!/b"),
            ("file:///home/me/index.html", "file:///home/me/index.html"),
            ("data:text/html,<p>a", "data:"),
            ("about:blank", "about:"),
        ] {
            assert_eq!(page(address), kept, "{address}");
        }
    }

    #[test]
    fn numbers_and_earlier_lines_dont_count() {
        let looks = |text: &str| {
            let mut seen = Observation::new("");
            seen.stdout = Some(text.to_owned());
            State::of(&seen).looks
        };
        assert_eq!(looks("a\n3 left? [y/n] \n\n"), looks("b\n7 left? [y/n]"));
        assert_ne!(looks("Save? [y/n]"), looks("Delete? [y/n]"));
    }

    #[test]
    fn a_window_is_known_by_its_title() {
        let element = Element {
            id: 0,
            kind: "Window".to_owned(),
            name: String::new(),
            hint: String::new(),
            state: String::new(),
            edges: [0; 4],
            enabled: true,
            checked: None,
            value: None,
            near: None,
            depth: 0,
            actions: None,
        };
        let looks = |title: &str, dialogs: &[&str]| {
            let mut seen = Observation::new(title);
            seen.elements = vec![element.clone()];
            seen.dialogs = dialogs.iter().map(|title| (*title).to_owned()).collect();
            State::of(&seen).looks
        };
        assert_eq!(looks("Shop (3)", &[]), looks("Shop (4)", &[]));
        assert_ne!(looks("Shop", &[]), looks("Basket", &[]));
        assert_ne!(looks("Shop", &[]), looks("Shop", &["Delete all?"]));
    }
}
