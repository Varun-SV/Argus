//! The report of a run, as Markdown.

use crate::result::{RunResult, Status};

/// What is said beside a proof that the step may have had nothing to do with.
const WAS_TRUE: &str = ", already true before the step";

fn sign(status: Status) -> &'static str {
    match status {
        Status::Pass => "✅",
        Status::Fail => "❌",
        Status::Error => "💥",
        Status::Skipped => "⏭",
    }
}

/// Write the report. It reads as in the Python version.
pub(crate) fn of(result: &RunResult) -> String {
    let yes_or_no = if result.environment.isolated {
        "yes"
    } else {
        "no"
    };
    let mut lines = vec![
        "# Argus Test Report".to_owned(),
        String::new(),
        format!("- **Test:** `{}`", result.test_name),
        format!("- **Adapter:** `{}`", result.adapter),
        format!("- **Environment:** `{}`", result.environment.kind),
        format!("- **Isolated:** {yes_or_no}"),
        format!("- **Location:** `{}`", result.environment.location),
        format!("- **Provider:** `{}`", result.provider),
        format!("- **Status:** {}", result.status.name().to_uppercase()),
        format!("- **Duration:** {:.1}s", result.duration_s),
        format!(
            "- **Tokens:** {} ({} LLM calls)",
            result.usage.total_tokens(),
            result.usage.calls
        ),
        "- **Staged files:** 0".to_owned(),
        "- **Collected artifacts:** 0".to_owned(),
    ];
    if let Some(counts) = result.verdicts() {
        lines.push(format!("- **Plain-language steps:** {counts}"));
    }
    if let Some(warning) = result.pass_warning() {
        lines.extend([String::new(), format!("> {warning}")]);
    }
    lines.extend(
        [
            "",
            "| # | Step | Kind | Status | Duration |",
            "|---|------|------|--------|----------|",
        ]
        .map(str::to_owned),
    );
    for step in &result.steps {
        let verdict = step.verdict.map_or_else(String::new, |verdict| {
            let mark = if step.was_true { WAS_TRUE } else { "" };
            format!(" ({}{mark})", verdict.name())
        });
        lines.push(format!(
            "| {} | {} | {} | {} {}{verdict} | {:.1}s |",
            step.index + 1,
            step.text.chars().take(60).collect::<String>(),
            step.kind,
            sign(step.status),
            step.status.name(),
            step.duration_s
        ));
    }
    lines.push(String::new());
    if let Some(error) = &result.error {
        lines.extend([format!("**Error:** {error}"), String::new()]);
    }
    lines.extend(["## Steps".to_owned(), String::new()]);
    for step in &result.steps {
        let (sign, status) = (sign(step.status), step.status.name());
        lines.extend([
            format!("### Step {}: {}", step.index + 1, step.text),
            String::new(),
            format!("**Status:** {sign} `{status}`  "),
            format!("**Kind:** {}  ", step.kind),
        ]);
        if let Some(verdict) = step.verdict {
            let mark = if step.was_true { WAS_TRUE } else { "" };
            lines.push(format!("**Confirmed:** {}{mark}  ", verdict.name()));
        }
        if let Some(replay) = step.replay {
            lines.push(format!("**Recording:** {replay}  "));
        }
        lines.push(format!("**Duration:** {:.1}s", step.duration_s));
        for (name, text) in [
            ("Expected", &step.expected),
            ("Actual", &step.actual),
            ("Note", &step.note),
        ] {
            if let Some(text) = text.as_ref().filter(|text| !text.is_empty()) {
                lines.push(format!("  \n**{name}:** {text}"));
            }
        }
        if !step.actions.is_empty() {
            lines.push("  \n**Actions taken:**".to_owned());
            lines.extend(step.actions.iter().map(|action| format!("  - {action}")));
        }
        lines.push(String::new());
    }
    lines.join("\n")
}
