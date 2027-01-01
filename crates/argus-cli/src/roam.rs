//! `argus roam`.

use std::process::ExitCode;
use std::sync::Arc;

use argus_core::actions::{CommandRule, Commands, Scope};
use argus_core::stop::Stop;
use argus_core::tokens::{Budget, Tracker};
use argus_engine::{BudgetLimit, Exploration, LiveModel, RealClock, Roam, explored};

use crate::follow::Followed;
use crate::keys::signing_key;
use crate::output::{FAILED, PATH, QUIET, STRONG, WARNING, failed, project_config, styled};
use crate::run::{
    adapter, print_report, print_signed, runs_here, shown, stop_on_interrupt, this_computer, warn,
};

/// What `argus roam` can be told.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// The address of a website, such as http://localhost:3000, or a command.
    target: String,
    /// Time budget in minutes.
    #[arg(long)]
    minutes: Option<f64>,
    /// Token budget (ignored for ollama, which is local and free).
    #[arg(long)]
    max_tokens: Option<i64>,
    /// Don't write a draft of a test for each finding.
    #[arg(long)]
    no_regressions: bool,
    /// What TARGET is: browser, cli or desktop-gui. Without it, an address is opened in a
    /// browser, and everything else is desktop-gui.
    #[arg(long)]
    adapter: Option<String>,
    /// Go on from what earlier roams did with this target (this is the default).
    #[arg(long, overrides_with = "no_memory")]
    memory: bool,
    /// Don't look at what earlier roams did, and don't remember this one.
    #[arg(long)]
    no_memory: bool,
    /// Let the model run every command that it wants on this computer. Otherwise it runs only
    /// TARGET, with any arguments.
    #[arg(long)]
    allow_any_command: bool,
}

pub(crate) fn run(options: &Options) -> ExitCode {
    let config = match project_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let target = options.target.trim();
    let is_address = ["http://", "https://"]
        .iter()
        .any(|scheme| target.to_lowercase().starts_with(scheme));
    let usual = if is_address { "browser" } else { "desktop-gui" };
    let name = options.adapter.as_deref().unwrap_or(usual);
    let ready = runs_here(&config).and_then(|()| {
        if target.is_empty() {
            return Err("say what to explore, such as http://localhost:3000".to_owned());
        }
        adapter(name, &config).map_err(|why| match options.adapter {
            None => format!(
                "{why} If {} is a command, add `--adapter cli`.",
                shown(target)
            ),
            Some(_) => why,
        })
    });
    let ready = ready.and_then(|adapter| Ok((adapter, signing_key()?)));
    let (mut adapter, signer) = match ready {
        Ok(ready) => ready,
        Err(why) => return failed(why),
    };
    let tracker = Arc::new(Tracker::default());
    let model = match LiveModel::new(&config.provider, Arc::clone(&tracker)) {
        Ok(model) => model,
        Err(error) => return failed(format!("Can't make web requests: {error}")),
    };
    let stop = Stop::default();
    stop_on_interrupt(&stop, "the roam");
    let budget = Budget::start(config.limits(options.minutes, options.max_tokens));
    anstream::println!(
        "{} {} {} {}",
        styled(
            QUIET,
            format_args!("Argus v{} · provider:", argus_core::PREVIEW_VERSION)
        ),
        styled(
            PATH,
            shown(&format!(
                "{}:{}",
                config.provider.name, config.provider.model
            ))
        ),
        styled(QUIET, "· adapter:"),
        styled(
            QUIET,
            format_args!("{} · budget: {}", adapter.name(), budget.describe())
        ),
    );
    let remembers = !options.no_memory;
    let found = Roam {
        target,
        project_dir: &config.project_dir,
        adapter: adapter.as_mut(),
        environment: this_computer(),
        model: &model,
        scope: &scope(name, target, options.allow_any_command),
        stop: &stop,
        limit: &BudgetLimit {
            budget,
            tracker: Arc::clone(&tracker),
        },
        clock: &RealClock::default(),
        explored: if remembers {
            explored(&config.project_dir, target)
        } else {
            Vec::new()
        },
        signer: signer.as_ref(),
        follower: Some(&mut Followed::new()),
        on_event: &mut |line| anstream::println!("  {}", styled(QUIET, shown(line))),
    }
    .start();
    let saved = found.save(&config.project_dir, !options.no_regressions);
    if remembers && let Err(error) = found.remember(&config.project_dir) {
        warn(&format!(
            "the next roam won't know what this one did: {error}"
        ));
    }
    let used = tracker.usage();
    if used.calls > 0
        && let Err(error) = used.add_to_project(&config.project_dir)
    {
        warn(&format!("the token usage was not saved: {error}"));
    }
    summarize(&found);
    match saved {
        Ok(folder) => print_report(&folder.join("report.md")),
        Err(error) => warn(&format!("the result was not saved: {error}")),
    }
    if let (Some(_), Some(reports)) = (&signer, &found.reports) {
        print_signed(reports);
    }
    ExitCode::from(found.exit_code())
}

/// What the model may do. Whoever explores a program wants to see what it does with other
/// arguments. That is still this program, and with its session the model could do no less.
fn scope(adapter: &str, target: &str, any_command: bool) -> Scope {
    let mut scope = Scope::of_target(adapter, target);
    if any_command {
        scope.commands = Commands::Any;
    } else if let Commands::Listed(rules) = &mut scope.commands
        && !rules.is_empty()
    {
        rules.extend(CommandRule::parse(&format!("{target} *")));
    }
    scope
}

fn summarize(found: &Exploration) {
    let count = found.findings.len();
    let findings = if count == 1 { "finding" } else { "findings" };
    anstream::println!("\n{}", styled(STRONG, format_args!("{count} {findings}")));
    for finding in &found.findings {
        let style = match finding.severity.as_str() {
            "high" => FAILED,
            "low" => QUIET,
            _ => WARNING,
        };
        let severity = styled(style, format_args!("{:<6}", finding.severity));
        anstream::println!("  {severity}  {}", shown(&finding.title));
    }
    if found.out_of_scope {
        warn(
            "the model wanted to do something that it may not do here. It can open only the site \
             that it explores, and run only the given command. `--allow-any-command` allows \
             every command.",
        );
    }
}
