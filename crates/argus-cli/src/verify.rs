//! `argus verify`: whether a result is what its maker says (SIG-03).
//!
//! It needs no project, no network and no model. The result is checked where somebody else
//! made it, so it says what each part shows and never more.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use argus_ates::{
    EventKind, EvidenceError, PublicKey, RunStatus, Sealed, Signature, signature, step_counts,
    verify, verify_reports,
};

use crate::keys::signing_key;
use crate::output::{ERROR, FAILED, OK, QUIET, STRONG, WARNING, failed, styled};
use crate::run::shown;

/// What `argus verify` can be told.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// The folder of a run, such as .argus/runs/RUN-1234.
    path: PathBuf,
    /// The public key of somebody whose results you trust. Can be given more than once.
    #[arg(long, value_name = "KEY")]
    key: Vec<PublicKey>,
    /// A file with one trusted key in each line. A name can follow the key, and a line that
    /// begins with # is skipped.
    #[arg(long, value_name = "FILE")]
    trust: Option<PathBuf>,
}

/// A key and why it is trusted.
struct Trusted {
    key: PublicKey,
    whose: String,
}

pub(crate) fn run(options: &Options) -> ExitCode {
    let mut trusted: Vec<Trusted> = options
        .key
        .iter()
        .map(|key| Trusted {
            key: key.clone(),
            whose: "the one that you gave".to_owned(),
        })
        .collect();
    if let Some(file) = &options.trust {
        match keys_in(file) {
            Ok(keys) => trusted.extend(keys),
            Err(message) => return failed(message),
        }
    }
    // Somebody who checks a result may have no key and no place for one.
    if let Ok(Some(own)) = signing_key() {
        trusted.push(Trusted {
            key: own.public(),
            whose: "your own".to_owned(),
        });
    }
    // The folder can be given as `.`, and its name counts.
    let folder = match fs::canonicalize(&options.path) {
        Ok(folder) if folder.is_dir() => folder,
        Ok(_) => return failed("give the folder of a run, not a file in it."),
        Err(error) => {
            let path = shown(&options.path.display().to_string());
            return failed(format!("{path} can't be read: {error}"));
        }
    };
    if !folder.join("run.json").exists() && !folder.join("evidence.jsonl").exists() {
        return failed(format!(
            "{} is not the folder of a run.",
            shown(&options.path.display().to_string())
        ));
    }
    if check(&folder, &trusted) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn keys_in(file: &Path) -> Result<Vec<Trusted>, String> {
    let name = shown(&file.display().to_string());
    let text =
        fs::read_to_string(file).map_err(|error| format!("{name} can't be read: {error}"))?;
    let lines = text.lines().enumerate();
    let lines = lines.map(|(index, line)| (index + 1, line.trim()));
    lines
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
        .map(|(number, line)| {
            let (key, whose) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let key = key.parse();
            Ok(Trusted {
                key: key.map_err(|error| format!("line {number} of {name}: {error}"))?,
                whose: match shown(whose.trim()) {
                    whose if whose.is_empty() => format!("in line {number} of {name}"),
                    whose => whose,
                },
            })
        })
        .collect()
}

/// Check everything and say what came out. The answer is whether all of it holds.
fn check(folder: &Path, trusted: &[Trusted]) -> bool {
    let sealed = verify(folder);
    let files = match &sealed {
        Ok(_) => reports(folder),
        Err(error) => Err(reason(error)),
    };
    line("Files", files.as_ref().copied().map_err(String::as_str));

    let signed = signature(folder);
    let keys = match signed {
        Ok(Signature::By(keys)) => Ok(keys),
        Ok(Signature::None) => Err("this run isn't signed".to_owned()),
        Ok(Signature::Invalid(why)) => Err(why.to_owned()),
        Err(error) => Err(reason(&error)),
    };
    line(
        "Signature",
        keys.as_ref().map(|_| "valid").map_err(String::as_str),
    );

    let known = keys.as_ref().ok().and_then(|keys| {
        let is_known = |trusted: &&Trusted| keys.contains(&trusted.key);
        trusted.iter().find(is_known)
    });
    match (&keys, known) {
        (Ok(_), Some(known)) => line("Key", Ok(&format!("trusted, {}", known.whose))),
        (Ok(keys), None) => {
            let keys: Vec<String> = keys.iter().map(ToString::to_string).collect();
            line(
                "Key",
                Err(&format!(
                    "not trusted here: {}. Ask the person who ran the test for their key, and \
                     give it with --key if it's the same one.",
                    keys.join(", ")
                )),
            );
        }
        (Err(_), _) => {}
    }

    if let Ok(sealed) = &sealed {
        verdict(sealed);
    }
    let holds = files.is_ok() && known.is_some();
    if holds {
        anstream::println!(
            "\n{}",
            styled(
                QUIET,
                "This shows who made the result and that nobody changed it since. Whether the \
                 test was a good one is another question."
            )
        );
    }
    holds
}

/// A run without reports is complete. One with a wrong report isn't.
fn reports(folder: &Path) -> Result<&'static str, String> {
    if !folder.join("reports").exists() {
        return Ok("unchanged since the run ended. There are no reports");
    }
    match verify_reports(folder) {
        Ok(_) => Ok("unchanged since the run ended, and the reports match them"),
        Err(error) => Err(format!(
            "the reports can't be relied on: {}",
            reason(&error)
        )),
    }
}

/// Why something isn't right, for somebody who only got a folder.
fn reason(error: &EvidenceError) -> String {
    let text = error.to_string();
    if text == "run binding resolves to another run directory" {
        return "the folder has another name than the run. Give it the name that it had.".into();
    }
    shown(&text)
}

/// One line of the answer, with whether it is good.
fn line(name: &str, result: Result<&str, &str>) {
    let (style, mark, text) = match result {
        Ok(text) => (OK, "✓", text),
        Err(text) => (FAILED, "✗", text),
    };
    let name = format!("{name}:");
    anstream::println!("{} {name:<10} {text}", styled(style, mark));
}

/// What the run found, and how sure that is.
fn verdict(sealed: &Sealed) {
    let Sealed { outcome, events } = sealed;
    let (style, word) = match outcome.status {
        RunStatus::Passed => (OK, "passed"),
        RunStatus::Failed => (FAILED, "failed"),
        RunStatus::Error => (ERROR, "ended with an error"),
        RunStatus::Cancelled => (WARNING, "was stopped"),
    };
    let start = events
        .iter()
        .find(|event| event.kind == EventKind::RunStarted);
    let kind = start.and_then(|start| start.payload.get("run"));
    let is_roam = kind.is_some_and(|run| run["execution_kind"] == "roam");
    let what = if is_roam { "The roam" } else { "The test" };
    let time = outcome.finalized_at.strftime("%Y-%m-%d %H:%M UTC");
    anstream::println!(
        "\n{}",
        styled(
            STRONG,
            format_args!("{what} {} on {time}.", styled(style, word))
        )
    );
    if is_roam {
        let findings = events
            .iter()
            .filter(|event| event.kind == EventKind::FindingRecorded);
        anstream::println!(
            "It looked for bugs and noted {}. That is the opinion of a model.",
            findings.count()
        );
        return;
    }
    let checks = |result: &str| {
        let about = events
            .iter()
            .filter_map(|event| event.payload.get("assertion"));
        about.filter(|check| check["result"] == result).count()
    };
    let all: usize = ["passed", "failed", "error"].map(checks).iter().sum();
    anstream::println!("{} of {all} checks held.", checks("passed"));
    let found = step_counts(sealed);
    let steps = found.counts.into_iter();
    let steps = steps
        .filter(|(_, count)| *count > 0)
        .filter_map(|(name, count)| {
            let how = match name {
                "proven" => "confirmed by a check",
                "unproven" => "confirmed only by the model that did it",
                "failed" => "failed",
                "error" => "ended with an error",
                "not_run" => "not done",
                _ => return None,
            };
            Some(format!("{count} {how}"))
        });
    let steps: Vec<String> = steps.collect();
    if !steps.is_empty() {
        anstream::println!("Steps in plain language: {}.", steps.join(", "));
    }
    if all > 0 && !found.is_reliable {
        anstream::println!(
            "{}",
            styled(
                WARNING,
                "An old version of Argus made this run, or an unknown one. Its checks could hold \
                 whatever the application did, so they confirm little."
            )
        );
    }
}
