//! `argus fleet`: watch the tests on several PCs from one of them.

use std::fmt::Display;
use std::io::{self, IsTerminal as _, Read as _};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::{Command as Program, ExitCode, Stdio};
use std::time::Duration;

use anstyle::Style;
use argus_core::config::process_environment;
use argus_core::{chats, paths};
use argus_fleet::{
    Agent, ControlCenter, Membership, Observer, Overview, Page, Pc, Presence, Projects, State,
    Watching,
};
use clap::{Args, Subcommand, ValueEnum};

use crate::output::{FAILED, OK, PATH, QUIET, STRONG, WARNING, failed, styled};
use crate::secrets::agrees;
use crate::table::{Align, Cell, draw, terminal_width};

/// Runs in the list of `status`.
const SHOWN: usize = 20;

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Watch from this PC. Runs until you press Ctrl+C.
    Start {
        /// The port where the other PCs connect. Without it, the last one or 47610.
        #[arg(long)]
        port: Option<u16>,
        /// The network address to listen on. Without it, all addresses of this PC.
        #[arg(long)]
        host: Option<IpAddr>,
        /// Don't open the page in your browser.
        #[arg(long)]
        no_open: bool,
    },
    /// Make a code that lets one more PC join. Do it on the PC that watches.
    Add {
        /// An address of this PC that the other one should use. Can be given more than once.
        /// Without it, Argus finds them.
        #[arg(long = "address", value_name = "IP_OR_NAME")]
        addresses: Vec<String>,
    },
    /// Show your PCs, the tests that run on them, and the latest results.
    Status,
    /// Stop watching a PC and delete the copies of its results here.
    Remove {
        /// Its name, or its identifier.
        pc: String,
        /// Don't ask first.
        #[arg(long)]
        yes: bool,
    },
    /// Let another PC watch the tests on this one.
    Join(Join),
    /// Report the tests on this PC to the one that watches. Runs until you press Ctrl+C.
    Connect,
    /// Choose the project folders where this PC also reports the tests of the Python version.
    /// Those of this version are reported from everywhere. Without a folder, list them.
    Projects {
        /// A project folder.
        folder: Option<PathBuf>,
        /// Don't report the tests of the Python version there any more.
        #[arg(long, requires = "folder")]
        remove: bool,
    },
    /// Choose what the other PC sees of the tests here. Without a level, say what it is now.
    Share {
        /// progress: names of tests, how many steps are done, and results. details: also what
        /// the steps and errors say, and live pictures of websites under test.
        level: Option<Level>,
    },
    /// Stop letting the other PC watch this one.
    Leave {
        /// Don't ask first.
        #[arg(long)]
        yes: bool,
    },
}

/// How much of a test another PC sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Level {
    Progress,
    Details,
}

impl Level {
    fn of(member: &Membership) -> Self {
        if member.shares_details() {
            Self::Details
        } else {
            Self::Progress
        }
    }

    /// What the other PC sees.
    fn describe(self) -> &'static str {
        match self {
            Self::Progress => "how far tests are, but no texts or pictures of them",
            Self::Details => "what the steps and errors say too, and live pictures of websites",
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct Join {
    /// Read the code from standard input.
    #[arg(long, conflicts_with = "code_file")]
    stdin: bool,
    /// Read the code from a file.
    #[arg(long, value_name = "FILE")]
    code_file: Option<PathBuf>,
    /// What to call this PC. Without it, its computer name.
    #[arg(long, default_value = "")]
    name: String,
    /// What the other PC sees: progress, or details too. See `fleet share`.
    #[arg(long, value_name = "LEVEL")]
    share: Option<Level>,
    /// A project folder. The tests that the Python version runs there are reported too. Can be
    /// given more than once.
    #[arg(long = "project", value_name = "FOLDER")]
    projects: Vec<PathBuf>,
    /// Join only, and report later with `fleet connect`.
    #[arg(long)]
    no_connect: bool,
}

type Done = Result<(), String>;

pub(crate) fn run(command: Command) -> ExitCode {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build();
    let (Ok(runtime), Some(root)) = (runtime, root()) else {
        return failed("This computer names no folder for the files of Argus.");
    };
    let done = match command {
        Command::Start {
            port,
            host,
            no_open,
        } => runtime.block_on(start(&root, host, port, !no_open)),
        Command::Add { addresses } => add(&root, &addresses),
        Command::Status => status(&root),
        Command::Remove { pc, yes } => remove(&root, &pc, yes),
        Command::Join(options) => runtime.block_on(join(&root, options)),
        Command::Connect => runtime.block_on(report(&root)),
        Command::Projects { folder, remove } => projects(&root, folder.as_deref(), remove),
        Command::Share { level } => share(&root, level),
        Command::Leave { yes } => runtime.block_on(leave(&root, yes)),
    };
    // A browser may still hold a connection.
    runtime.shutdown_timeout(Duration::from_secs(1));
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => failed(message),
    }
}

/// The folder where this user's Fleet is. The Python version would have it in the same place.
pub(crate) fn root() -> Option<PathBuf> {
    let named = process_environment("ARGUS_FLEET_DIR").filter(|folder| !folder.is_empty());
    if let Some(folder) = named {
        return paths::expand_home(&folder, &process_environment);
    }
    Some(chats::state_folder(&process_environment)?.join("fleet"))
}

fn said(error: impl Display) -> String {
    error.to_string()
}

fn done(text: impl Display) {
    anstream::println!("{} {text}", styled(OK, "✓"));
}

fn hint(text: impl Display) {
    anstream::println!("{}", styled(QUIET, format!("  {text}")));
}

/// Until somebody presses Ctrl+C.
async fn interrupted() {
    if tokio::signal::ctrl_c().await.is_err() {
        // This system can't tell. The program ends the hard way.
        std::future::pending::<()>().await;
    }
}

async fn start(root: &Path, host: Option<IpAddr>, port: Option<u16>, open: bool) -> Done {
    let center = ControlCenter::open(root).map_err(said)?;
    let host = host.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let (watching, center) = Watching::start(center, host, port).map_err(said)?;
    let page = Page::start(root).map_err(said)?;
    done(format!(
        "Watching on {}, port {}",
        styled(STRONG, center.name()),
        center.port()
    ));
    anstream::println!("  all your PCs: {}", styled(PATH, page.url()));
    hint("To add a PC, run `argus-next fleet add` in another terminal.");
    let own = match own_reports(root, &center, host).await {
        Ok(own) => own,
        Err(problem) => {
            anstream::println!("{} {problem}", styled(WARNING, "!"));
            None
        }
    };
    hint("If Windows asks, allow Argus on private networks only. Ctrl+C stops watching.");
    if open && !open_file(page.link()) {
        hint("The page doesn't open by itself here. Open the link above.");
    }
    interrupted().await;
    anstream::println!("\nStopped watching. Tests on the other PCs go on.");
    if let Some(own) = own {
        own.stop().await;
    }
    page.stop().await;
    watching.stop().await;
    Ok(())
}

/// A PC that watches shows its own tests too, unless it reports to another one.
async fn own_reports(
    root: &Path,
    center: &ControlCenter,
    host: IpAddr,
) -> Result<Option<Agent>, String> {
    let member = Membership::load(root).filter(Membership::is_active);
    if let Some(member) = member.filter(|member| !member.is_self()) {
        return Err(format!(
            "This PC reports to {}, so its own tests are shown there and not here.",
            member.center_name()
        ));
    }
    if Projects::of(root).list().map_err(said)?.is_empty() {
        hint("To see the tests of this PC too, run `argus-next fleet projects FOLDER`.");
    }
    let here = if host.is_unspecified() {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        host
    };
    let (code, _) = center
        .new_join_code(Some(&[here.to_string()]))
        .map_err(said)?;
    argus_fleet::join(root, code.expose(), "")
        .await
        .map_err(said)?;
    Agent::start(root.to_owned()).await.map_err(said)
}

/// Open a file as a double click would. Returns whether that began.
fn open_file(file: &Path) -> bool {
    let mut program = if cfg!(windows) {
        let mut program = Program::new("rundll32.exe");
        program.arg("url.dll,FileProtocolHandler");
        program
    } else if cfg!(target_os = "macos") {
        Program::new("open")
    } else {
        Program::new("xdg-open")
    };
    let quiet = program
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    quiet.spawn().is_ok()
}

fn add(root: &Path, addresses: &[String]) -> Done {
    if !ControlCenter::is_running(root) {
        return Err(
            "This PC isn't watching yet. Run `argus-next fleet start` first and leave it \
                    open."
                .to_owned(),
        );
    }
    let center = ControlCenter::open(root).map_err(said)?;
    let addresses = Some(addresses).filter(|addresses| !addresses.is_empty());
    let (code, _) = center.new_join_code(addresses).map_err(said)?;
    anstream::println!(
        "On the other PC, run {} and paste this code:\n",
        styled(STRONG, "argus-next fleet join")
    );
    anstream::println!("{}\n", code.expose());
    hint("It works once, for the next 10 minutes. Who has it can add a PC, so share it privately.");
    Ok(())
}

fn status(root: &Path) -> Done {
    let member = Membership::load(root).filter(Membership::is_active);
    if let Some(member) = member.as_ref().filter(|member| !member.is_self()) {
        let (style, text, detail) = how_reporting_goes(member);
        anstream::println!(
            "This PC reports to {}: {}",
            styled(STRONG, member.center_name()),
            styled(style, text)
        );
        if !detail.is_empty() {
            hint(detail);
        }
        hint(format!("It sees {}.", Level::of(member).describe()));
    }
    if !ControlCenter::exists(root) {
        if member.is_none() {
            anstream::println!(
                "This PC isn't watching others, and no other one watches it. See \
                 `argus-next fleet --help`."
            );
        }
        return Ok(());
    }
    if !ControlCenter::is_running(root) {
        anstream::println!(
            "{} Watching is off, so this may be old. Run `argus-next fleet start`.",
            styled(WARNING, "!")
        );
    }
    let overview = Observer::new(root).overview().map_err(said)?;
    anstream::print!("{}", pcs_table(&overview));
    if overview.runs.is_empty() {
        hint("No tests reported yet.");
    } else {
        anstream::print!("{}", runs_table(&overview));
    }
    Ok(())
}

fn how_reporting_goes(member: &Membership) -> (Style, &'static str, String) {
    let status = member.status();
    let (state, detail) =
        status.map_or_else(Default::default, |status| (status.state, status.detail));
    match state.as_str() {
        "blocked" => (FAILED, "stopped, because another Argus answered", detail),
        "removed" => (FAILED, "removed by that PC", String::new()),
        "connected" if member.is_reporting() => (OK, "connected", String::new()),
        "connecting" if member.is_reporting() => (WARNING, "trying to connect", detail),
        _ => {
            let how = "Start it again with `argus-next fleet connect`.";
            (WARNING, "not reporting right now", how.to_owned())
        }
    }
}

fn pcs_table(overview: &Overview) -> String {
    let columns = [
        ("PC", Align::Left),
        ("state", Align::Left),
        ("system", Align::Left),
        ("running", Align::Right),
        ("last seen", Align::Left),
    ];
    let row = |pc: &Pc| {
        let (style, mut state) = match pc.state {
            Presence::Online => (OK, "online".to_owned()),
            Presence::Attention => (WARNING, "online".to_owned()),
            Presence::Offline => (FAILED, "offline".to_owned()),
        };
        if !pc.conditions.is_empty() {
            state += &format!(" ({})", pc.conditions.join(", "));
        }
        let name = if pc.here {
            format!("{} (this PC)", pc.name)
        } else {
            pc.name.clone()
        };
        let seen = pc.last_seen.map_or_else(
            || "never".to_owned(),
            |seen| match overview.at - seen {
                since if since < 15.0 => "just now".to_owned(),
                since => format!("{} ago", duration(since)),
            },
        );
        vec![
            Cell::new(name),
            Cell::styled(state, style),
            Cell::new(pc.os.as_str()),
            Cell::new(pc.running.len().to_string()),
            Cell::new(seen),
        ]
    };
    let rows: Vec<_> = overview.pcs.iter().map(row).collect();
    draw(&columns, &rows, terminal_width())
}

fn runs_table(overview: &Overview) -> String {
    let columns = [
        ("test", Align::Left),
        ("PC", Align::Left),
        ("state", Align::Left),
        ("steps", Align::Right),
        ("findings", Align::Right),
        ("time", Align::Right),
    ];
    let runs = overview.runs.iter().take(SHOWN);
    let rows: Vec<_> = runs
        .map(|run| {
            let (style, state) = match run.state {
                State::Passed => (OK, "passed"),
                State::Failed => (FAILED, "failed"),
                State::Cancelled => (QUIET, "cancelled"),
                State::Interrupted => (WARNING, "interrupted"),
                State::Unknown => (WARNING, "no contact"),
                State::Finishing => (PATH, "finishing"),
                State::Running | State::Pending => (PATH, "running"),
                State::Error | State::OutcomeUnknown | State::Skipped => (FAILED, "error"),
            };
            vec![
                Cell::new(run.name.as_str()),
                Cell::new(run.pc_name.as_str()),
                Cell::styled(state, style),
                // A roam has no steps.
                Cell::new(if run.kind == "roam" {
                    "-".to_owned()
                } else {
                    format!("{}/{}", run.steps_done, run.steps_total)
                }),
                Cell::new(run.findings.to_string()),
                Cell::new(duration(run.elapsed)),
            ]
        })
        .collect();
    draw(&columns, &rows, terminal_width())
}

fn duration(seconds: f64) -> String {
    let seconds = Duration::try_from_secs_f64(seconds)
        .unwrap_or_default()
        .as_secs();
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        3600..86400 => format!("{}h {:02}m", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{}d", seconds / 86400),
    }
}

fn remove(root: &Path, pc: &str, yes: bool) -> Done {
    if !ControlCenter::exists(root) {
        return Err("This PC isn't watching others.".to_owned());
    }
    let pcs = Observer::new(root).overview().map_err(said)?.pcs;
    let same = |found: &&Pc| found.name.to_lowercase() == pc.to_lowercase() || found.id == pc;
    let found: Vec<&Pc> = pcs.iter().filter(same).collect();
    let [found] = found[..] else {
        if found.is_empty() {
            return Err(format!(
                "There is no PC called {pc}. `argus-next fleet status` lists them."
            ));
        }
        let ids: Vec<&str> = found.iter().map(|pc| pc.id.as_str()).collect();
        return Err(format!(
            "Several PCs have that name. Use one of these instead: {}",
            ids.join(", ")
        ));
    };
    let question = format!("Remove {}? Its own results stay on that PC.", found.name);
    if !yes && !agrees(&question, &mut io::stdin().lock())? {
        return Ok(());
    }
    let center = ControlCenter::open(root).map_err(said)?;
    center.remove(&found.id).map_err(said)?;
    done(format!(
        "Removed {}. It needs a new code to join again.",
        found.name
    ));
    Ok(())
}

async fn join(root: &Path, options: Join) -> Done {
    let code = if options.stdin {
        let mut code = String::new();
        let read = io::stdin().take(64 * 1024).read_to_string(&mut code);
        read.map_err(|error| format!("The code can't be read: {error}"))?;
        code
    } else if let Some(file) = &options.code_file {
        std::fs::read_to_string(file)
            .map_err(|error| format!("{} can't be read: {error}", file.display()))?
    } else if io::stdin().is_terminal() {
        rpassword::prompt_password("Join code (from `argus-next fleet add` on the other PC): ")
            .map_err(|error| format!("The code can't be read: {error}"))?
    } else {
        return Err("Nobody can type the code here. Use --stdin or --code-file.".to_owned());
    };
    let member = argus_fleet::join(root, &code, &options.name)
        .await
        .map_err(said)?;
    if let Some(level) = options.share {
        let shares = level == Level::Details;
        member.share_details(shares).map_err(said)?;
    }
    done(format!(
        "{} now reports to {}. That PC sees {}.",
        styled(STRONG, member.name()),
        styled(STRONG, member.center_name()),
        Level::of(&member).describe()
    ));
    for folder in &options.projects {
        choose(&member.projects(), folder)?;
    }
    if options.no_connect {
        hint("Start reporting with `argus-next fleet connect`.");
        return Ok(());
    }
    report(root).await
}

fn choose(projects: &Projects, folder: &Path) -> Done {
    projects
        .add(folder)
        .map_err(|error| format!("{} can't be used: {error}", folder.display()))?;
    done(format!(
        "Tests of the Python version in {} are reported too.",
        folder.display()
    ));
    Ok(())
}

async fn report(root: &Path) -> Done {
    let Some(mut agent) = Agent::start(root.to_owned()).await.map_err(said)? else {
        hint("Another Argus on this PC reports already, so there is nothing left to do.");
        return Ok(());
    };
    let Some(member) = Membership::load(root) else {
        return Err("This PC doesn't report to another Argus yet.".to_owned());
    };
    if member.projects().list().map_err(said)?.is_empty() {
        hint("Tests that `argus-next` runs are reported. For those of the Python version, choose");
        hint("their project with `argus-next fleet projects FOLDER`.");
    }
    hint("This PC reports as long as this stays open. Ctrl+C stops reporting.");
    let mut shown = None;
    let ended = loop {
        let news = member
            .status()
            .map(|status| (status.state, status.detail))
            .filter(|(state, _)| state != "stopped");
        if news.is_some() && news != shown {
            let (style, text, detail) = how_reporting_goes(&member);
            anstream::println!("  {} {}", styled(style, text), styled(QUIET, detail));
            shown = news;
        }
        tokio::select! {
            () = agent.ended() => break true,
            () = interrupted() => break false,
            () = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    };
    if !ended {
        agent.stop().await;
        anstream::println!("\nStopped reporting. `argus-next fleet connect` starts it again.");
        return Ok(());
    }
    match member.status() {
        Some(status) if status.state == "removed" => {
            Err("The other PC removed this one. Join again with a new code.".to_owned())
        }
        _ => {
            anstream::println!("This PC has left that Argus.");
            Ok(())
        }
    }
}

fn projects(root: &Path, folder: Option<&Path>, remove: bool) -> Done {
    let projects = Projects::of(root);
    let Some(folder) = folder else {
        let list = projects.list().map_err(said)?;
        if list.is_empty() {
            hint("No project folder is chosen. Add one with `argus-next fleet projects FOLDER`.");
        }
        for project in list {
            anstream::println!("{}", project.path.display());
        }
        return Ok(());
    };
    if !remove {
        return choose(&projects, folder);
    }
    if projects.remove(folder).map_err(said)? {
        done(format!(
            "Tests in {} aren't reported any more.",
            folder.display()
        ));
        Ok(())
    } else {
        Err(format!("{} wasn't chosen.", folder.display()))
    }
}

fn share(root: &Path, level: Option<Level>) -> Done {
    let Some(member) = Membership::load(root) else {
        return Err("This PC doesn't report to another Argus yet.".to_owned());
    };
    let Some(level) = level else {
        let level = Level::of(&member);
        anstream::println!("{} sees {}.", member.center_name(), level.describe());
        return Ok(());
    };
    member
        .share_details(level == Level::Details)
        .map_err(said)?;
    done(format!(
        "{} sees {}.",
        member.center_name(),
        level.describe()
    ));
    hint(match level {
        Level::Progress => {
            "It deletes the texts and pictures that it had, as soon as this PC reports."
        }
        Level::Details => "This begins with the next test. Anybody at that PC can read it.",
    });
    Ok(())
}

async fn leave(root: &Path, yes: bool) -> Done {
    let member = Membership::load(root).filter(|member| !member.is_self());
    let Some(member) = member else {
        return Err("This PC doesn't report to another one.".to_owned());
    };
    let question = format!("Stop reporting to {}?", member.center_name());
    if !yes && !agrees(&question, &mut io::stdin().lock())? {
        return Ok(());
    }
    if argus_fleet::leave(root).await.map_err(said)? {
        done("Left. The other PC has deleted its copies of the results of this one.");
    } else {
        anstream::println!(
            "{} Left, but the other PC didn't answer. Remove this PC there with `argus-next fleet \
             remove`.",
            styled(WARNING, "!")
        );
    }
    Ok(())
}
