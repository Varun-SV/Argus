//! Secrets in recordings (REC-05). One that is typed is part of the sentence, and the recording
//! says which part. It never says what it is.

use std::sync::LazyLock;

use argus_core::spec::Step;
use regex::Regex;
use serde_json::Value;

use super::{Recorded, RecordedStep, Target};

/// What stands for the first secret of a sentence is this and a 1.
const PLACE: &str = "secret://step/";

#[allow(clippy::unwrap_used)] // The patterns are fixed, and the tests use them.
static PLACES: LazyLock<Regex> = LazyLock::new(|| Regex::new("secret://step/([0-9]+)").unwrap());

/// How something is called that holds a secret, in some languages.
#[allow(clippy::unwrap_used)]
static NAMES: LazyLock<Regex> = LazyLock::new(|| {
    let names = "password|passwd|passphrase|passcode|passwort|kennwort|mot de passe|contraseña|\
                 senha|пароль|密码|密碼|パスワード|비밀번호|secret|token|api[-_ ]?key|\
                 one[-_ ]time|verification code|security code|\\b(pin|pwd|otp|cvc|cvv)\\b";
    Regex::new(&format!("(?i){names}")).unwrap()
});

/// What stands before a secret in a command or in an address, as in `--token=abc`.
#[allow(clippy::unwrap_used)]
static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    let names = "password|passwd|passphrase|pwd|secret|token|credentials?|bearer|basic\
                 |(?:api|access|private)[-_]?key";
    Regex::new(&format!(r#"(?i)(?:{names})(?:[-_]\w+)*["']?[=:\s]+"#)).unwrap()
});

/// What stands before a name and a secret, as in `-u me:abc`.
#[allow(clippy::unwrap_used)]
static BEFORE_BOTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|\s)(?:-u|--user)[=\s]+").unwrap());

/// A secret in an address, as in `https://me:abc@a.test`.
#[allow(clippy::unwrap_used)]
static IN_ADDRESS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"://[^\s/:@"']*:([^\s/"']+)@"#).unwrap());

/// Whether what goes in here is a secret, as far as its name tells.
pub(super) fn is_asked_for(name: &str) -> bool {
    NAMES.is_match(name)
}

/// The secrets that a command or an address holds.
///
/// # Errors
/// Nobody can tell where one of them ends.
pub(super) fn given_in(text: &str) -> Result<Vec<String>, String> {
    let word = |at: usize| {
        let unclear = "it uses a secret, and nobody can tell where that ends";
        word_at(&text[at..]).ok_or_else(|| unclear.to_owned())
    };
    let mut secrets = Vec::new();
    for before in BEFORE.find_iter(text) {
        secrets.push(word(before.end())?);
    }
    for before in BEFORE_BOTH.find_iter(text) {
        secrets.extend(
            word(before.end())?
                .split_once(':')
                .map(|(_, secret)| secret),
        );
    }
    for found in IN_ADDRESS.captures_iter(text) {
        secrets.extend(found.get(1).map(|secret| secret.as_str()));
    }
    secrets.retain(|secret| !secret.is_empty());
    Ok(secrets.into_iter().map(str::to_owned).collect())
}

/// What a text begins with, up to the end of the word or of the quotes around it. `None` if it
/// goes on after that in a way that only a shell knows, as in `a\ b` or `a'b c'`.
fn word_at(text: &str) -> Option<&str> {
    let quote = text.chars().next().filter(|ch| "\"'".contains(*ch));
    let (word, rest) = if let Some(quote) = quote {
        text[1..].split_once(quote)?
    } else {
        let ends = |ch: char| ch.is_whitespace() || "\"'&".contains(ch);
        let (word, rest) = text.split_at(text.find(ends).unwrap_or(text.len()));
        // Quotes that were open before it end with it.
        (word, rest.strip_prefix(['"', '\'']).unwrap_or(rest))
    };
    let goes_on = |ch: char| ch.is_alphanumeric() || "\"'\\$`".contains(ch);
    let is_plain = !["\\", "`", "$("].iter().any(|part| word.contains(part));
    (is_plain && !rest.starts_with(goes_on)).then_some(word)
}

/// The recording of a step, with a name in place of each secret.
pub(super) fn hide(step: &Step, mut actions: Vec<Recorded>) -> Result<RecordedStep, String> {
    let Step::Sentence { text, .. } = step else {
        return Err("it is a check".to_owned());
    };
    let mut secrets: Vec<String> = Vec::new();
    for secret in actions
        .iter_mut()
        .flat_map(|action| std::mem::take(&mut action.secrets))
    {
        if !secrets.contains(&secret) {
            secrets.push(secret);
        }
    }
    // One can be a part of another.
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    let mut hidden = text.clone();
    let mut is_named = true;
    let mut is_clean = true;
    let mut hide_in = |text: &mut String| {
        for (secret, number) in secrets.iter().zip(1..) {
            *text = without(text, secret, &format!("{PLACE}{number}"));
        }
        // What is left of it is a part of a longer word. Nobody could tell it from a secret.
        let rest = PLACES.replace_all(text, " ");
        is_clean &= !secrets.iter().any(|secret| rest.contains(secret));
    };
    let has_places = text.contains(PLACE);
    hide_in(&mut hidden);
    for number in 1..=secrets.len() {
        let place = format!("{PLACE}{number}");
        let mut places = PLACES.find_iter(&hidden);
        is_named &= places.any(|found| found.as_str() == place);
    }
    for action in &mut actions {
        action.texts().for_each(&mut hide_in);
    }
    if !is_named
        || secrets
            .iter()
            .any(|secret| secret.contains(char::is_whitespace))
    {
        return Err("it types a secret that isn't a word of the step".to_owned());
    }
    if has_places || !is_clean {
        return Err("the secret that it types can't be left out".to_owned());
    }
    Ok(RecordedStep {
        kind: step.kind().to_owned(),
        text: hidden,
        actions,
    })
}

/// Every occurrence that is a word of its own is replaced.
fn without(text: &str, secret: &str, place: &str) -> String {
    let mut new = String::with_capacity(text.len());
    let mut rest = 0;
    for (at, _) in text.match_indices(secret) {
        let end = at + secret.len();
        let before = text[..at].chars().next_back();
        let after = text[end..].chars().next();
        let is_word = |next: Option<char>| !next.is_some_and(char::is_alphanumeric);
        if at >= rest && is_word(before) && is_word(after) {
            new.push_str(&text[rest..at]);
            new.push_str(place);
            rest = end;
        }
    }
    new.push_str(&text[rest..]);
    new
}

/// The actions of a recording with its secrets, as the sentence has them now. `None` if it is a
/// recording of another sentence.
pub(super) fn fill(recorded: &str, now: &str, actions: &[Recorded]) -> Option<Vec<Recorded>> {
    let mut actions = actions.to_vec();
    if !recorded.contains(PLACE) {
        return (recorded == now).then_some(actions);
    }
    let mut pattern = "(?s)^".to_owned();
    let mut rest = 0;
    let mut places = Vec::new();
    for found in PLACES.find_iter(recorded) {
        pattern += &regex::escape(&recorded[rest..found.start()]);
        pattern += r"(\S+)";
        places.push(found.as_str());
        rest = found.end();
    }
    pattern += &regex::escape(&recorded[rest..]);
    pattern.push('$');
    let words = Regex::new(&pattern).ok()?.captures(now)?;
    let words = words.iter().skip(1).flatten().map(|word| word.as_str());
    let mut secrets: Vec<(&str, &str)> = Vec::new();
    for (place, word) in places.into_iter().zip(words) {
        match secrets.iter().find(|(known, _)| *known == place) {
            Some((_, known)) if *known != word => return None,
            Some(_) => {}
            None => secrets.push((place, word)),
        }
    }
    for action in &mut actions {
        let mut used = Vec::new();
        for text in action.texts() {
            let filled = PLACES.replace_all(text, |found: &regex::Captures<'_>| {
                let known = secrets.iter().find(|(place, _)| *place == &found[0]);
                known.map_or_else(
                    || found[0].to_owned(),
                    |(_, word)| {
                        used.push((*word).to_owned());
                        (*word).to_owned()
                    },
                )
            });
            *text = filled.into_owned();
        }
        action.secrets = used;
    }
    Some(actions)
}

impl Recorded {
    /// Every text in it that isn't from Argus.
    fn texts(&mut self) -> impl Iterator<Item = &mut String> {
        let given = self.what.iter_mut().filter(|(name, _)| *name != "action");
        let given = given.filter_map(|(_, value)| match value {
            Value::String(text) => Some(text),
            _ => None,
        });
        let on = self.on.iter_mut().flat_map(Target::texts);
        given.chain(on).chain(&mut self.from.page)
    }
}

#[cfg(test)]
mod tests {
    use argus_core::spec::Part;
    use serde_json::json;

    use super::*;
    use crate::recording::State;

    fn step(text: &str) -> Step {
        Step::Sentence {
            text: text.to_owned(),
            part: Part::Step,
        }
    }

    fn typed(text: &str, is_secret: bool) -> Recorded {
        let what = json!({"action": "type", "text": text});
        Recorded {
            what: what.as_object().unwrap().clone(),
            on: None,
            from: State::default(),
            secrets: is_secret.then(|| text.to_owned()).into_iter().collect(),
        }
    }

    #[test]
    fn a_secret_is_never_written_down() {
        let sentence = "Log in as maria with hunter2, and again with \"hunter2\".";
        let actions = vec![typed("maria", false), typed("hunter2", true)];
        let recorded = hide(&step(sentence), actions.clone()).unwrap();
        let text = serde_json::to_string(&recorded).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("secret://step/1"), "{text}");

        let filled = fill(&recorded.text, sentence, &recorded.actions);
        assert_eq!(filled.unwrap(), actions);
        // The password was changed.
        let now = sentence.replace("hunter2", "Tr0ub4dor&3");
        let filled = fill(&recorded.text, &now, &recorded.actions).unwrap();
        assert_eq!(filled[1], typed("Tr0ub4dor&3", true));
        for other in [
            "Log in as maria with hunter2, and again with \"hunter3\".",
            "Log in as maria with hunter2 or so, and again with \"hunter2\".",
            "Log in as anna with hunter2, and again with \"hunter2\".",
            "Log in",
        ] {
            assert_eq!(
                fill(&recorded.text, other, &recorded.actions),
                None,
                "{other}"
            );
        }
    }

    #[test]
    fn no_secret_of_a_command_is_written_down() {
        let sentence = "Run tool --password=alpha --token=bravo";
        let command = &sentence[4..];
        let what = json!({"action": "run", "command": command});
        let action = Recorded {
            what: what.as_object().unwrap().clone(),
            secrets: given_in(command).unwrap(),
            ..typed("", false)
        };
        let recorded = hide(&step(sentence), vec![action.clone()]).unwrap();
        let text = serde_json::to_string(&recorded).unwrap();
        assert!(!text.contains("alpha") && !text.contains("bravo"), "{text}");
        let filled = fill(&recorded.text, sentence, &recorded.actions);
        assert_eq!(filled.unwrap(), [action]);
    }

    #[test]
    fn a_secret_from_elsewhere_is_not_recorded() {
        for (sentence, secret) in [
            ("Log in as maria", "hunter2"),
            ("Log in with hunter22", "hunter2"),
            ("Log in with my dog", "my dog"),
            ("Log in to testshop with test", "test"),
            ("Log in with a and secret://step/1", "a"),
        ] {
            let recorded = hide(&step(sentence), vec![typed(secret, true)]);
            assert!(recorded.is_err(), "{sentence}: {recorded:?}");
        }
    }

    #[test]
    fn two_secrets_stay_apart() {
        let sentence = "Change the password from cat to cat-and-dog";
        let actions = vec![typed("cat", true), typed("cat-and-dog", true)];
        let recorded = hide(&step(sentence), actions.clone()).unwrap();
        assert!(!serde_json::to_string(&recorded).unwrap().contains("cat"));
        let filled = fill(&recorded.text, sentence, &recorded.actions);
        assert_eq!(filled.unwrap(), actions);
    }

    #[test]
    fn secrets_are_known_by_their_names() {
        for name in [
            "Your Password:",
            "API key",
            "PIN",
            "Enter passphrase for key",
        ] {
            assert!(is_asked_for(name), "{name}");
        }
        for name in ["Passport", "Spinning", "Name", "Shipping"] {
            assert!(!is_asked_for(name), "{name}");
        }
        for (text, secrets) in [
            ("tool login --token abc", &["abc"][..]),
            ("tool --password=alpha --token=bravo", &["alpha", "bravo"]),
            ("tool --password='x y' -v", &["x y"]),
            ("tool --password=\"x y\"", &["x y"]),
            ("tool --password= -v", &["-v"]),
            (r#"curl -d '{"password":"abc","b":1}'"#, &["abc"]),
            ("https://a.test/?api_key=k1&b=2&token=t2", &["k1", "t2"]),
            ("https://me:pw@a.test/", &["pw"]),
            ("https://a.test:8080/", &[]),
            ("AWS_SECRET_ACCESS_KEY=abc tool", &["abc"]),
            ("curl -u me:pw https://a.test", &["pw"]),
            ("curl --user 'me:p w' https://a.test", &["p w"]),
            ("curl -H 'Authorization: Bearer abc'", &["abc"]),
            ("tool tokens", &[]),
        ] {
            assert_eq!(given_in(text).unwrap(), secrets, "{text}");
        }
        for text in [
            "tool --password=alpha\\ bravo",
            "tool --password=al'pha bravo'",
            "tool --password='al'pha",
            "tool --password='alpha bravo",
            r#"tool --password="al\"pha bravo""#,
            "tool --password=al$(echo pha)",
        ] {
            assert!(given_in(text).is_err(), "{text}");
        }
    }
}
