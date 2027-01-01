//! `argus run`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use argus_adapters::Adapter;
use argus_adapters::browser::Browser;
use argus_adapters::cli::CommandLine;
use argus_ates::SigningKey;
use argus_core::actions::{Commands, Scope};
use argus_core::config::{BrowserConfig, Config, process_environment};
use argus_core::spec::{self, TestSpec, discover};
use argus_core::stop::Stop;
use argus_core::tokens::{Budget, Tracker};
use argus_engine::{
    BudgetLimit, Environment, LiveModel, RealClock, Recordings, Replay, Run, RunResult, Status,
    StepResult,
};

use crate::follow::Followed;
use crate::keys::signing_key;
use crate::output::{
    ERROR, FAILED, OK, PATH, QUIET, STRONG, WARNING, failed, project_config, styled,
};

/// What `argus run` can be told.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// A test file, also by its name in .argus/.
    test: Option<String>,
    /// Time budget in minutes.
    #[arg(long)]
    minutes: Option<f64>,
    /// Token budget (ignored for ollama, which is local and free).
    #[arg(long)]
    max_tokens: Option<i64>,
    /// Show the steps without running them.
    #[arg(long)]
    dry_run: bool,
    /// Let the model run every command that it wants on this computer, in this run only.
    /// Otherwise a test runs only the command that it starts, and those under `allow:` in its
    /// file.
    #[arg(long)]
    allow_any_command: bool,
    /// Do steps again as they were recorded in .argus/recordings/. `auto`: where that still
    /// works, and ask the model otherwise. `only`: never ask a model, for build servers and
    /// PCs without one. `off`: always ask it, and record nothing.
    #[arg(long, value_enum, default_value_t = Recorded::Auto)]
    replay: Recorded,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum Recorded {
    #[value(help = None)]
    Auto,
    #[value(help = None)]
    Only,
    #[value(help = None)]
    Off,
}

impl From<Recorded> for Replay {
    fn from(chosen: Recorded) -> Self {
        match chosen {
            Recorded::Auto => Self::Auto,
            Recorded::Only => Self::Only,
            Recorded::Off => Self::Off,
        }
    }
}

pub(crate) fn run(options: &Options) -> ExitCode {
    let config = match project_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let paths = match test_files(options.test.as_deref(), &config.project_dir) {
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
    if options.dry_run {
        let show = |name: &str, test: &TestSpec| {
            print_steps(name, test);
            0
        };
        return for_each(&paths, show);
    }
    if let Err(message) = runs_here(&config) {
        return failed(message);
    }

    // Whoever wants signed results should hear before the run that there won't be one.
    let signer = match signing_key() {
        Ok(signer) => signer,
        Err(message) => return failed(message),
    };
    let tracker = Arc::new(Tracker::default());
    let model = match LiveModel::new(&config.provider, Arc::clone(&tracker)) {
        Ok(model) => model,
        Err(error) => return failed(format!("Can't make web requests: {error}")),
    };
    let stop = Stop::default();
    stop_on_interrupt(&stop, "the test");
    let runner = Runner {
        options,
        config: &config,
        model,
        tracker,
        signer,
        stop,
    };
    let exit_code = for_each(&paths, |name, test| runner.run(name, test));
    let used = runner.tracker.usage();
    if used.calls > 0
        && let Err(error) = used.add_to_project(&config.project_dir)
    {
        warn(&format!("the token usage was not saved: {error}"));
    }
    exit_code
}

/// Do something with every test that can be read. The highest exit code counts.
fn for_each(paths: &[PathBuf], mut act: impl FnMut(&str, &TestSpec) -> u8) -> ExitCode {
    let mut exit_code = 0;
    for path in paths {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let name = shown(&name.to_string_lossy());
        let code = match TestSpec::load(path) {
            Ok(test) => act(&name, &test),
            Err(error) => {
                let _ = failed(shown(&format!("{name}: {error}")));
                2
            }
        };
        exit_code = exit_code.max(code);
    }
    ExitCode::from(exit_code)
}

/// Tests that belong in a Capsule must never run on the computer itself.
pub(crate) fn runs_here(config: &Config) -> Result<(), String> {
    let variable = process_environment("ARGUS_EXECUTION_ENVIRONMENT");
    let chosen = variable.filter(|name| !name.is_empty());
    let chosen = chosen.unwrap_or_else(|| config.execution.environment.clone());
    match chosen.trim().to_lowercase().as_str() {
        "" | "local" => Ok(()),
        "capsule" => Err(
            "this project runs its tests in a Capsule, and this preview has none \
                          yet. `argus run` of the argus-app-testing package has them."
                .to_owned(),
        ),
        _ => Err(format!(
            "unknown execution environment '{}' (available: local, capsule)",
            shown(&chosen)
        )),
    }
}

/// Let Ctrl+C end the test or the roam, so that its application is closed and its result is
/// kept. The second time it ends Argus at once.
pub(crate) fn stop_on_interrupt(stop: &Stop, what: &'static str) {
    let stop = stop.clone();
    let wait = move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let Ok(runtime) = runtime else {
            return;
        };
        runtime.block_on(async {
            if tokio::signal::ctrl_c().await.is_err() {
                return;
            }
            stop.stop();
            anstream::eprintln!("\nStopping {what}. Press Ctrl+C again to end at once.");
            if tokio::signal::ctrl_c().await.is_ok() {
                std::process::exit(130);
            }
        });
    };
    // Without it, Ctrl+C ends Argus as it ends every program.
    let _ = std::thread::Builder::new().spawn(wait);
}

/// Runs the tests of one call.
struct Runner<'a> {
    options: &'a Options,
    config: &'a Config,
    model: LiveModel,
    /// Counts the tokens of all its tests.
    tracker: Arc<Tracker>,
    signer: Option<SigningKey>,
    stop: Stop,
}

impl Runner<'_> {
    /// Run a test, print what happens and keep the result. The answer is an exit code.
    fn run(&self, name: &str, test: &TestSpec) -> u8 {
        if self.stop.is_stopped() {
            return 2;
        }
        if let Some(missing) = test.missing() {
            let _ = failed(format!(
                "{name}: this is a draft. Put what you mean in place of {} first.",
                shown(missing)
            ));
            return 2;
        }
        let mut adapter = match adapter(&test.adapter, self.config) {
            Ok(adapter) => adapter,
            Err(why) => {
                let _ = failed(format!("{name}: {why}"));
                return 2;
            }
        };
        anstream::println!(
            "\n{} {}{}",
            styled(QUIET, "Running"),
            styled(STRONG, name),
            styled(QUIET, "…")
        );
        let mut scope = Scope::of_test(test);
        if self.options.allow_any_command {
            scope.commands = Commands::Any;
        }
        let limits = self
            .config
            .limits(self.options.minutes, self.options.max_tokens);
        let result = Run {
            test,
            project_dir: &self.config.project_dir,
            adapter: adapter.as_mut(),
            environment: this_computer(),
            model: &self.model,
            scope: &scope,
            policy: self.config.verdict_policy,
            replay: self.options.replay.into(),
            stop: &self.stop,
            limit: &BudgetLimit {
                budget: Budget::start(limits),
                tracker: Arc::clone(&self.tracker),
            },
            clock: &RealClock::default(),
            signer: self.signer.as_ref(),
            follower: Some(&mut Followed::new()),
            on_step: &mut print_step,
            on_warning: &mut warn,
        }
        .start();
        if let Err(error) = result.save(&self.config.project_dir) {
            warn(&format!("the result was not saved: {error}"));
        }
        print_summary(&result);
        if let (Some(_), Some(reports)) = (&self.signer, &result.reports) {
            print_signed(reports);
        }
        result.exit_code()
    }
}

/// What starts and controls an application of this kind.
pub(crate) fn adapter(name: &str, config: &Config) -> Result<Box<dyn Adapter>, String> {
    match spec::Adapter::from_name(name) {
        Some(spec::Adapter::CommandLine) => Ok(Box::new(CommandLine::default())),
        Some(spec::Adapter::Browser) => {
            browser(&config.browser).map(|browser| Box::new(browser) as _)
        }
        Some(spec::Adapter::WindowsDesktop) => desktop(),
        Some(spec::Adapter::LinuxDesktop) => Err(
            "this preview can't test programs with windows on Linux yet. The argus-app-testing \
             package can."
                .to_owned(),
        ),
        None => Err(format!(
            "unknown adapter '{}': there are desktop-gui, browser and cli",
            shown(name.trim())
        )),
    }
}

/// Programs with windows, without the mouse and the keyboard.
#[cfg(windows)]
fn desktop() -> Result<Box<dyn Adapter>, String> {
    let mode = std::env::var("ARGUS_INPUT_MODE").unwrap_or_default();
    match mode.trim().to_lowercase().as_str() {
        "" | "safe" | "semantic" => Ok(Box::new(argus_adapters::desktop::Desktop::default())),
        // Nobody may think that the mouse was used when it wasn't.
        _ => Err(
            "this preview never uses the mouse and the keyboard of this computer. Take \
             ARGUS_INPUT_MODE out of the environment to test without them."
                .to_owned(),
        ),
    }
}

#[cfg(not(windows))]
fn desktop() -> Result<Box<dyn Adapter>, String> {
    Err(
        "this preview can only test programs with windows on Windows so far. The \
         argus-app-testing package can do it on Linux too."
            .to_owned(),
    )
}

/// The browser that the settings ask for.
fn browser(settings: &BrowserConfig) -> Result<Browser, String> {
    if !settings.sandbox {
        // A run without it has to be on record, and evidence has no place for that yet.
        return Err(
            "this preview can't run a browser without its sandbox yet. Take `sandbox: false` \
             out of the `browser` settings, and run Argus as an ordinary user."
                .to_owned(),
        );
    }
    let browser = Browser::default();
    Ok(match &settings.path {
        Some(path) => browser.with_program(path),
        None => browser,
    })
}

pub(crate) fn warn(message: &str) {
    anstream::println!("{} {}", styled(WARNING, "!"), shown(message));
}

fn print_step(step: &StepResult) {
    let (style, mark) = match step.status {
        Status::Pass => (OK, "✓"),
        Status::Fail => (FAILED, "✗"),
        Status::Error => (ERROR, "✗"),
        Status::Skipped => (QUIET, "⊘"),
    };
    let time = if step.duration_s > 0.0 {
        styled(QUIET, format_args!("{:.2}s", step.duration_s))
    } else {
        String::new()
    };
    let text = shown(&step.text);
    let replay = match step.replay {
        Some("replayed") => styled(QUIET, " as recorded".to_owned()),
        _ => String::new(),
    };
    anstream::println!("  {}  {text}  {time}{replay}", styled(style, mark));
    for action in &step.actions {
        let action = format!("↳ {}", shown(action));
        anstream::println!("     {}", styled(QUIET, action));
    }
    match (step.status, &step.expected, &step.note) {
        (Status::Fail, Some(expected), _) => {
            let actual = step.actual.as_deref().unwrap_or_default();
            for (style, name, text) in [(QUIET, "exp", expected.as_str()), (FAILED, "act", actual)]
            {
                anstream::println!("       {}  {}", styled(style, name), shown(text));
            }
        }
        (Status::Pass, ..) | (_, _, None) => {}
        (_, _, Some(note)) => anstream::println!("       {}", styled(QUIET, shown(note))),
    }
}

fn print_summary(result: &RunResult) {
    if let Some(error) = &result.error {
        anstream::println!("{}", styled(ERROR, format_args!("✗ {}", shown(error))));
    }
    let count =
        |style, status, name: &str| styled(style, format_args!("{} {name}", result.count(status)));
    anstream::println!(
        "\n{} · {} · {} · {:.1}s · {} tokens · exit {}",
        count(OK, Status::Pass, "passed"),
        count(FAILED, Status::Fail, "failed"),
        count(QUIET, Status::Skipped, "skipped"),
        result.duration_s,
        result.usage.total_tokens(),
        result.exit_code(),
    );
    if let Some(verdicts) = result.verdicts() {
        let name = styled(QUIET, "plain-language steps:");
        anstream::println!("{name} {verdicts}");
    }
    for step in result.steps.iter().filter(|step| step.was_true) {
        let text = shown(&step.text);
        anstream::println!("  already true before the step: {text}");
    }
    if let Some(recordings) = &result.recordings {
        print_recordings(recordings, result);
    }
    if let Some(reports) = &result.reports {
        print_report(&reports.join("report.html"));
    }
    if let Some(warning) = result.pass_warning() {
        warn(&format!("passed, but {warning}"));
    }
    if result.out_of_scope {
        warn(
            "the model wanted to do something that this test doesn't allow. If it should be \
             able to, add it to the test file, as in `allow: {commands: [\"npm test\"], \
             origins: [\"https://example.com\"]}`. `--allow-any-command` allows every command \
             for one run.",
        );
    }
}

/// Say what came from the recordings, and what in them is new and should be looked at.
fn print_recordings(recordings: &Recordings, result: &RunResult) {
    let text = |step: usize| {
        let step = result.steps.iter().find(|known| known.index == step);
        step.map_or_else(String::new, |step| shown(&step.text))
    };
    let counts = [
        (recordings.replayed, "replayed"),
        (recordings.healed.len(), "learned anew"),
        (recordings.recorded, "recorded"),
    ];
    let counts = counts.iter().filter(|(count, _)| *count > 0);
    let counts: Vec<String> = counts
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
    if !counts.is_empty() {
        anstream::println!("{} {}", styled(QUIET, "recorded steps:"), counts.join(", "));
    }
    for healed in &recordings.healed {
        anstream::println!("  {} {}", styled(WARNING, "~"), text(healed.step));
        if healed.before.is_empty() && healed.after.is_empty() {
            anstream::println!(
                "      {}",
                styled(QUIET, "the same actions, on a changed page")
            );
        }
        for (style, sign, actions) in [(FAILED, "-", &healed.before), (OK, "+", &healed.after)] {
            for action in actions {
                let action = format!("{sign} {}", shown(action));
                anstream::println!("      {}", styled(style, action));
            }
        }
    }
    if !recordings.healed.is_empty() || recordings.recorded > 0 {
        print_path("to review:", &recordings.file);
    }
    for (step, why) in &recordings.left_out {
        let line = format!("not recorded: {}: {}", text(*step), shown(why));
        anstream::println!("{}", styled(QUIET, line));
    }
}

/// Say where a report is.
pub(crate) fn print_report(report: &Path) {
    print_path("report:", report);
}

/// Say which folder somebody else can check.
pub(crate) fn print_signed(reports: &Path) {
    print_path("signed:", reports.parent().unwrap_or(reports));
}

fn print_path(name: &str, path: &Path) {
    let here = std::env::current_dir().unwrap_or_default();
    let path = path.strip_prefix(&here).unwrap_or(path);
    let name = styled(QUIET, name);
    anstream::println!("{name} {}", shown(&path.display().to_string()));
}

pub(crate) fn this_computer() -> Environment {
    Environment {
        kind: "local".to_owned(),
        isolated: false,
        location: "host".to_owned(),
    }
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
pub(crate) fn shown(text: &str) -> String {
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
