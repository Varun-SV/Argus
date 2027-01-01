//! `argus tokens`.

use std::process::ExitCode;

use argus_core::tokens::Usage;

use crate::output::{STRONG, project_config, styled};

pub(crate) fn run() -> ExitCode {
    let config = match project_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let usage = Usage::of_project(&config.project_dir);
    for (name, number) in [
        ("prompt tokens", usage.prompt_tokens),
        ("completion tokens", usage.completion_tokens),
        ("total tokens", usage.total_tokens()),
        ("LLM calls", usage.calls),
    ] {
        anstream::println!("{name:<17}  {}", styled(STRONG, with_commas(number)));
    }
    ExitCode::SUCCESS
}

/// 1234567 as 1,234,567.
fn with_commas(number: u64) -> String {
    let digits = number.to_string();
    let groups: Vec<&str> = digits
        .as_bytes()
        .rchunks(3)
        .rev()
        .filter_map(|group| std::str::from_utf8(group).ok())
        .collect();
    groups.join(",")
}

#[cfg(test)]
mod tests {
    use super::with_commas;

    #[test]
    fn thousands_are_grouped() {
        for (number, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (12_345_678, "12,345,678"),
        ] {
            assert_eq!(with_commas(number), text);
        }
    }
}
