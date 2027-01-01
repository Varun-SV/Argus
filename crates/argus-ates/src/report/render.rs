//! A report in its four forms. A program can read `report.json`, people read `report.md` and
//! `report.html`, and `junit.xml` is for build servers.

use serde_json::{Map, Value};

use super::model::Model;
use super::verdicts::Verdicts;
use crate::json;

/// The names of the files and what is in them, in the order of the manifest.
pub(super) fn files(model: &Model) -> [(&'static str, Vec<u8>); 4] {
    let document = Value::Object(model.document.clone());
    [
        ("junit.xml", junit(model).into_bytes()),
        ("report.html", html(model).into_bytes()),
        ("report.json", (json::pretty(&document) + "\n").into_bytes()),
        ("report.md", markdown(model).into_bytes()),
    ]
}

/// The parts of a report with their titles.
fn sections(model: &Model) -> Vec<(&'static str, &Value)> {
    let all = [
        ("Execution / source", "run"),
        ("Outcome", "outcome"),
        ("Logical steps", "steps"),
        ("Plain-language step results", "step_verdicts"),
        ("Attempt history", "attempts"),
        ("Assertions", "assertions"),
        ("Observations", "observations"),
        ("Artifacts (inert references only)", "artifacts"),
        ("Findings", "findings"),
        ("Failures / ambiguous outcomes", "failures_and_ambiguities"),
        ("Requirement traceability", "traceability"),
        ("Approvals", "approvals"),
        ("Audit", "audit"),
        ("Timeline", "timeline"),
        ("Integrity / source binding", "source"),
    ];
    let has_steps = model.verdicts.as_ref().is_some_and(Verdicts::has_steps);
    let shown = all
        .into_iter()
        .filter(|(_, name)| *name != "step_verdicts" || has_steps);
    let parts = shown.filter_map(|(title, name)| Some((title, model.document.get(name)?)));
    parts.collect()
}

/// How many steps of each kind there are, and what to know about them. Empty without any.
fn verdicts(model: &Model) -> (String, Vec<&'static str>) {
    match &model.verdicts {
        Some(verdicts) if verdicts.has_steps() => (verdicts.summary(), verdicts.notes()),
        _ => (String::new(), Vec::new()),
    }
}

fn text<'a>(document: &'a Map<String, Value>, part: &str, name: &str) -> &'a str {
    let part = document.get(part);
    part.and_then(|part| part[name].as_str()).unwrap_or("None")
}

fn trust<'a>(model: &'a Model, name: &str) -> &'a str {
    let trust = model.document.get(name).and_then(Value::as_str);
    trust.unwrap_or("None")
}

fn markdown(model: &Model) -> String {
    let quoted = |text: &str| text.replace('`', "\\`");
    let run = quoted(text(&model.document, "source", "run_id"));
    let status = quoted(text(&model.document, "outcome", "effective_status"));
    let mut lines = vec![
        "# Argus ATES Test Execution Report".to_owned(),
        String::new(),
        format!("**Run:** `{run}`"),
        format!("**Canonical status:** `{status}`"),
        format!(
            "**Evidence trust:** `{}`",
            trust(model, "evidence_trust_state")
        ),
        format!("**Report trust:** `{}`", trust(model, "report_trust_state")),
    ];
    let (counts, notes) = verdicts(model);
    if !counts.is_empty() {
        lines.push(format!("**Plain-language steps:** {counts}"));
    }
    let derived = "Derived view only; canonical ATES evidence remains authoritative.";
    for note in notes.into_iter().chain([derived]) {
        lines.extend([String::new(), format!("> {note}")]);
    }
    lines.push(String::new());
    for (title, part) in sections(model) {
        lines.extend([format!("## {title}"), String::new()]);
        lines.extend(lines_of(&json::pretty(part)).map(|line| format!("    {line}")));
        lines.push(String::new());
    }
    lines.join("\n").trim_end().to_owned() + "\n"
}

/// The lines of a text, as Python counts them. Some signs outside of ASCII end a line too, and
/// JSON has them as they are.
fn lines_of(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\u{85}', '\u{2028}', '\u{2029}'])
}

fn html(model: &Model) -> String {
    let (counts, notes) = verdicts(model);
    let mut steps = String::new();
    if !counts.is_empty() {
        let counts = in_html(&counts);
        steps = format!("<p><strong>Plain-language steps:</strong> {counts}</p>");
        for note in notes {
            steps += &format!("<p>{}</p>", in_html(note));
        }
    }
    let parts = sections(model).into_iter().map(|(title, part)| {
        let (title, part) = (in_html(title), in_html(&json::pretty(part)));
        format!("<section><h2>{title}</h2><pre>{part}</pre></section>")
    });
    let parts: String = parts.collect();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         img-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; \
         base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'\">\
         <meta name=\"referrer\" content=\"no-referrer\"><title>Argus ATES report</title>\
         <style>body{{font-family:system-ui,sans-serif;max-width:1100px;margin:2rem auto;\
         padding:0 1rem}}pre{{white-space:pre-wrap;overflow-wrap:anywhere;background:#f5f5f5;\
         padding:1rem}}</style></head><body><h1>Argus ATES Test Execution Report</h1>\
         <p><strong>Run:</strong> <code>{run}</code></p>\
         <p><strong>Canonical status:</strong> <code>{status}</code></p>\
         <p><strong>Evidence trust:</strong> {evidence} &middot; \
         <strong>Report trust:</strong> {report}</p>{steps}\
         <p>Evidence-controlled URLs and artifact paths are inert text; no active links or \
         embeds are generated.</p>{parts}</body></html>\n",
        run = in_html(text(&model.document, "source", "run_id")),
        status = in_html(text(&model.document, "outcome", "effective_status")),
        evidence = in_html(trust(model, "evidence_trust_state")),
        report = in_html(trust(model, "report_trust_state")),
    )
}

fn in_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

/// One test case for the whole run. The rules of the project decided how it ended, and not
/// this report: a pass with unproven steps stays one here, and says so.
fn junit(model: &Model) -> String {
    let run = text(&model.document, "source", "run_id");
    let status = text(&model.document, "outcome", "effective_status");
    let count = |name: &str| u8::from(status == name);
    let attempts = model.document.get("attempts").and_then(Value::as_array);
    let mut properties = vec![
        (
            "ates.evidence_trust".to_owned(),
            trust(model, "evidence_trust_state").to_owned(),
        ),
        (
            "ates.report_trust".to_owned(),
            trust(model, "report_trust_state").to_owned(),
        ),
        ("ates.run_status".to_owned(), status.to_owned()),
        (
            "ates.run_terminal_status_known".to_owned(),
            "true".to_owned(),
        ),
        (
            "ates.historical_attempt_count".to_owned(),
            attempts.map_or(0, Vec::len).to_string(),
        ),
    ];
    let mut case = match status {
        "failed" => "<failure message=\"canonical ATES run outcome is failed\" />",
        "error" => "<error message=\"canonical ATES run outcome is error\" />",
        "cancelled" => "<skipped message=\"canonical ATES run outcome is cancelled\" />",
        _ => "",
    }
    .to_owned();
    if let Some(verdicts) = model.verdicts.as_ref().filter(|v| v.has_steps()) {
        let counts = verdicts.counts();
        properties
            .extend(counts.map(|(name, count)| (format!("ates.steps.{name}"), count.to_string())));
        let mut words = vec![format!("Plain-language steps: {}.", verdicts.summary())];
        words.extend(verdicts.notes().into_iter().map(str::to_owned));
        case += &format!("<system-out>{}</system-out>", in_xml(&words.join(" ")));
    }
    let properties = properties
        .into_iter()
        .map(|(name, value)| format!("<property name=\"{name}\" value=\"{}\" />", quoted(&value)));
    let properties: String = properties.collect();
    let name = quoted(&format!("canonical outcome for {run}"));
    let case = if case.is_empty() {
        format!("<testcase classname=\"argus.ates.canonical\" name=\"{name}\" />")
    } else {
        format!("<testcase classname=\"argus.ates.canonical\" name=\"{name}\">{case}</testcase>")
    };
    format!(
        "<?xml version='1.0' encoding='utf-8'?>\n<testsuite name=\"{}\" tests=\"1\" \
         failures=\"{}\" errors=\"{}\" skipped=\"{}\"><properties>{properties}</properties>\
         {case}</testsuite>\n",
        quoted(&format!("Argus ATES {run}")),
        count("failed"),
        count("error"),
        count("cancelled"),
    )
}

fn in_xml(text: &str) -> String {
    let text = text.replace('&', "&amp;");
    text.replace('<', "&lt;").replace('>', "&gt;")
}

fn quoted(text: &str) -> String {
    in_xml(text).replace('"', "&quot;")
}
