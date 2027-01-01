//! `argus run`. So far it reads tests and shows their steps.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use argus_core::spec::{TestSpec, discover};

use crate::output::{PATH, QUIET, STRONG, failed, project_config, styled};

pub(crate) fn run(test: Option<&str>, dry_run: bool) -> ExitCode {
    let config = match project_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let paths = match test_files(test, &config.project_dir) {
        Ok(paths) => paths,
        Err(message) => return failed(message),
    };
    let provider = format!("{}:{}", config.provider.name, config.provider.model);
    anstream::println!(
        "{} {}",
        styled(
            QUIET,
            format_args!("Argus v{} · provider:", argus_core::PREVIEW_VERSION)
        ),
        styled(PATH, shown(&provider)),
    );

    let mut exit_code = ExitCode::SUCCESS;
    for path in paths {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let name = shown(&name.to_string_lossy());
        match TestSpec::load(&path) {
            Ok(spec) if dry_run => print_steps(&name, &spec),
            Ok(_) => {
                return failed(
                    "this preview can't run tests yet. `--dry-run` shows their steps, and \
                     `argus run` of the argus-app-testing package runs them.",
                );
            }
            Err(error) => exit_code = failed(shown(&format!("{name}: {error}"))),
        }
    }
    exit_code
}

/// The named test, looked for in the current folder and then in `.argus/`, or every test
/// of the project.
fn test_files(test: Option<&str>, project_dir: &Path) -> Result<Vec<PathBuf>, String> {
    if let Some(test) = test.filter(|test| !test.is_empty()) {
        return [PathBuf::from(test), project_dir.join(".argus").join(test)]
            .into_iter()
            .find(|path| path.exists())
            .map(|path| vec![path])
            .ok_or_else(|| format!("test file not found: {}", shown(test)));
    }
    let paths = discover(project_dir);
    if paths.is_empty() {
        return Err("no tests found. Start with `argus init`.".to_owned());
    }
    Ok(paths)
}

fn print_steps(name: &str, spec: &TestSpec) {
    anstream::println!(
        "\n{} ({} steps, adapter: {})",
        styled(STRONG, name),
        spec.steps.len(),
        shown(&spec.adapter),
    );
    for (index, step) in spec.steps.iter().enumerate() {
        let text = shown(&step.to_string());
        anstream::println!("  {}. [{}] {text}", index + 1, step.kind());
    }
}

/// Text from a file, without characters that could change the terminal.
fn shown(text: &str) -> String {
    text.replace(
        |ch: char| ch.is_control() && !matches!(ch, '\n' | '\t'),
        " ",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_cannot_send_commands_to_the_terminal() {
        assert_eq!(shown("a\n\tb\u{1b}[2Jc\r\u{9b}"), "a\n\tb [2Jc  ");
    }

    #[test]
    fn a_named_test_is_looked_for_in_the_project_too() {
        let folder = tempfile::tempdir().unwrap();
        let argus = folder.path().join(".argus");
        std::fs::create_dir(&argus).unwrap();
        let missing = test_files(None, folder.path()).unwrap_err();
        assert!(missing.contains("argus init"), "{missing}");

        let path = argus.join("only-here.test.yaml");
        std::fs::write(&path, "").unwrap();
        let found = test_files(Some("only-here.test.yaml"), folder.path());
        assert_eq!(found.unwrap(), std::slice::from_ref(&path));
        assert_eq!(test_files(None, folder.path()).unwrap(), [path]);
        let missing = test_files(Some("other.test.yaml"), folder.path()).unwrap_err();
        assert_eq!(missing, "test file not found: other.test.yaml");
    }
}
