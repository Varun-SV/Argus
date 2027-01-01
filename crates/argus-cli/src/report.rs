//! `argus report`.

use std::process::ExitCode;

use argus_core::history::{self, Run};

use crate::output::{ERROR, FAILED, OK, QUIET, project_config, styled};
use crate::table::{Align, Cell, draw};

pub(crate) fn run(limit: i64) -> ExitCode {
    let config = match project_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let runs = history::load(&config.project_dir, usize::try_from(limit).unwrap_or(0));
    if runs.is_empty() {
        let hint = "No runs yet. Start with `argus run`.";
        anstream::println!("{}", styled(QUIET, hint));
    } else {
        anstream::print!("{}", table(&runs));
    }
    ExitCode::SUCCESS
}

fn table(runs: &[Run]) -> String {
    let columns = [
        ("test", Align::Left),
        ("status", Align::Left),
        ("steps", Align::Right),
        ("duration", Align::Right),
        ("tokens", Align::Right),
        ("provider", Align::Left),
    ];
    let rows: Vec<Vec<Cell>> = runs
        .iter()
        .map(|run| {
            let steps = run.steps();
            let mut passed = format!("{}/{}", steps.passed, steps.total);
            if steps.unproven > 0 {
                passed += &format!(" ({} unproven)", steps.unproven);
            }
            let color = match run.status() {
                "pass" => OK,
                "fail" => FAILED,
                "error" => ERROR,
                _ => QUIET,
            };
            vec![
                Cell::new(run.test_file()),
                Cell::styled(run.status(), color),
                Cell::new(passed),
                Cell::new(format!("{:.1}s", run.duration_s())),
                Cell::new(run.total_tokens().to_string()),
                Cell::new(run.provider()),
            ]
        })
        .collect();
    draw(&columns, &rows)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::Value;

    use super::*;

    #[test]
    fn the_table_is_the_same_as_in_python() {
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/state/history");
        let expected = std::fs::read(golden.join("expected/report_command.json")).unwrap();
        let expected: Value = serde_json::from_slice(&expected).unwrap();
        for (case, limit) in [("default_limit_10", 10), ("limit_3", 3)] {
            let runs = history::load(&golden.join("project"), limit);
            let text = anstream::adapter::strip_str(&table(&runs)).to_string();
            assert_eq!(text, expected["value"][case]["stdout"].as_str().unwrap());
        }
    }

    #[test]
    fn wide_characters_and_line_breaks_keep_the_frame() {
        let text = r#"{"test_file": "ログイン\n.yaml", "status": "pass",
            "steps": [{"verdict": "unproven", "status": "pass"}]}"#;
        let run = Run::from_json("x", text).unwrap();
        let text = anstream::adapter::strip_str(&table(&[run])).to_string();
        assert!(text.contains("│ ログイン .yaml │ pass"), "{text}");
        assert!(text.contains("1/1 (1 unproven)"), "{text}");
        let widths: Vec<usize> = text
            .lines()
            .map(unicode_width::UnicodeWidthStr::width)
            .collect();
        assert!(widths.iter().all(|width| *width == widths[0]), "{text}");
    }
}
