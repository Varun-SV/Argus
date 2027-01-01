//! Two PCs on one computer: one watches, the other runs tests. Everything goes through the
//! encrypted connection, as between two real ones.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use argus_fleet::{
    Agent, ControlCenter, Feed, Membership, NewRun, Note, Observer, Page, Presence, RunSummary,
    State, Trouble, Watching, join, leave,
};
use tempfile::TempDir;

const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// A PC of its own, with a project in which tests can run.
struct Pc {
    root: TempDir,
    project: TempDir,
}

impl Pc {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            project: tempfile::tempdir().unwrap(),
        }
    }

    fn root(&self) -> &Path {
        self.root.path()
    }

    fn watch(&self, port: u16) -> (Watching, Arc<ControlCenter>) {
        let center = ControlCenter::open(self.root()).unwrap();
        Watching::start(center, HERE, Some(port)).unwrap()
    }

    /// Join the Fleet of another PC, and report the tests in the project.
    async fn join(&self, center: &ControlCenter, name: &str) -> Membership {
        let member = join(self.root(), &code(center), name).await.unwrap();
        member.projects().add(self.project.path()).unwrap();
        member
    }

    async fn report(&self) -> Agent {
        let agent = Agent::start(self.root().to_owned()).await.unwrap();
        agent.expect("another agent reports")
    }
}

fn code(center: &ControlCenter) -> String {
    let addresses = ["127.0.0.1".to_owned()];
    let (code, _) = center.new_join_code(Some(&addresses)).unwrap();
    code.expose().to_owned()
}

/// A test that is running. Its events are those of a recorded one.
struct Test {
    id: String,
    lines: Vec<Vec<u8>>,
    evidence: PathBuf,
}

impl Test {
    fn begin(project: &Path, number: u32) -> Self {
        let recorded = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/golden/ates/stores/cli-pass/project/.argus/runs");
        let recorded = fs::read_dir(recorded).unwrap().map(|entry| entry.unwrap());
        let recorded = recorded.map(|entry| entry.path().join("evidence.jsonl"));
        let recorded = recorded.filter_map(|file| fs::read_to_string(file).ok());
        let recorded = recorded.last().unwrap();
        let first: serde_json::Value =
            serde_json::from_str(recorded.lines().next().unwrap()).unwrap();
        let id = format!("RUN-{number}");
        let lines = recorded.replace(first["run_id"].as_str().unwrap(), &id);
        let folder = id.parse::<argus_ates::RunId>().unwrap().folder_name();
        let folder = project.join(".argus/runs").join(folder);
        fs::create_dir_all(&folder).unwrap();
        Self {
            id,
            lines: lines
                .lines()
                .map(|line| format!("{line}\n").into_bytes())
                .collect(),
            evidence: folder.join("evidence.jsonl"),
        }
    }

    fn write(&self, lines: std::ops::Range<usize>) {
        let mut options = fs::OpenOptions::new();
        let mut file = options
            .append(true)
            .create(true)
            .open(&self.evidence)
            .unwrap();
        file.write_all(&self.lines[lines].concat()).unwrap();
    }
}

/// Wait until something is true, or fail after a while.
async fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let began = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(began.elapsed() < Duration::from_secs(20), "no {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn find(observer: &Observer, run: &str) -> Option<RunSummary> {
    let runs = observer.overview().unwrap().runs;
    runs.into_iter().find(|found| found.id == run)
}

fn events(observer: &Observer, run: &str) -> usize {
    let events = observer.events(run, 0).unwrap();
    events.map_or(0, |events| events.len())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_test_is_followed_from_another_pc() {
    let (desk, lab) = (Pc::new(), Pc::new());
    let (watching, center) = desk.watch(0);
    let observer = Observer::new(desk.root());
    let old = Test::begin(lab.project.path(), 1);
    old.write(0..old.lines.len());
    let evidence = fs::File::options().append(true).open(&old.evidence);
    let before = SystemTime::now() - Duration::from_secs(60);
    evidence.unwrap().set_modified(before).unwrap();
    lab.join(&center, "lab-1").await;
    let agent = lab.report().await;
    let pc = until("PC", || {
        let pcs = observer.overview().unwrap().pcs;
        pcs.into_iter().find(|pc| pc.clock.is_some())
    });
    let pc = pc.await;
    // It needs a look if this computer itself has little room left on its disk.
    let is_there = matches!(pc.state, Presence::Online | Presence::Attention);
    assert!(pc.name == "lab-1" && is_there, "{pc:?}");
    assert!(pc.capacity.unwrap().memory_mb > 0 && !pc.os.is_empty());
    assert!(!pc.here && !pc.shares_details);

    let test = Test::begin(lab.project.path(), 2);
    test.write(0..3);
    let seen = until("run", || {
        find(&observer, &test.id).filter(|_| events(&observer, &test.id) == 3)
    });
    let seen = seen.await;
    assert_eq!((seen.state, seen.ended), (State::Running, false));
    assert_eq!(seen.pc_name, "lab-1");
    // The run from before this PC chose the folder stays there.
    assert!(find(&observer, &old.id).is_none());

    // The PC that watches is off for a while. The test goes on.
    let port = watching.address().port();
    watching.stop().await;
    drop(center);
    test.write(3..test.lines.len() - 1);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (watching, _center) = desk.watch(port);
    let all = test.lines.len();
    until("events", || {
        (events(&observer, &test.id) == all - 1).then_some(())
    })
    .await;
    test.write(all - 1..all);
    let seen = until("end", || find(&observer, &test.id).filter(|run| run.ended)).await;
    assert_eq!(seen.state, State::Passed);
    assert_eq!(seen.steps_done, seen.steps_total);
    let view = observer.run(&test.id).unwrap().unwrap();
    assert!(!view.details && !view.picture.available);

    agent.stop().await;
    watching.stop().await;
}

/// A run of this version says more about itself than its evidence does.
#[tokio::test(flavor = "multi_thread")]
async fn a_test_tells_about_itself() {
    let (desk, lab) = (Pc::new(), Pc::new());
    let (watching, center) = desk.watch(0);
    let observer = Observer::new(desk.root());
    let member = lab.join(&center, "lab-1").await;
    member.share_details(true).unwrap();
    let agent = lab.report().await;

    // One of them is in a project that was chosen too. Each is there once.
    let elsewhere = tempfile::tempdir().unwrap();
    let begin = |project: &Path, number: u32| {
        let test = Test::begin(project, number);
        test.write(0..3);
        let steps = ["Sign in".to_owned()];
        let feed = Feed::begin(
            lab.root(),
            &NewRun {
                run: &test.id.parse().unwrap(),
                folder: test.evidence.parent().unwrap(),
                kind: "scripted",
                name: "login.test.yaml",
                target: "https://example.com",
                steps: &steps,
            },
        );
        (test, feed.unwrap())
    };
    let (test, mut feed) = begin(elsewhere.path(), 1);
    let (killed, killed_feed) = begin(lab.project.path(), 2);
    let jpeg = b"\xff\xd8\xff picture";
    feed.picture(jpeg, "OBS-1");
    let look = || observer.run(&test.id).unwrap();
    let view = until("picture", || look().filter(|view| view.picture.available)).await;
    assert_eq!(observer.picture(&test.id).unwrap().unwrap(), jpeg);
    assert_eq!(view.summary.name, "login.test.yaml");
    assert_eq!(
        (view.target.as_str(), view.details),
        ("https://example.com", true)
    );
    assert_eq!(view.steps[0].text, "Sign in");

    test.write(3..test.lines.len());
    let text = Note {
        note: "it took long".to_owned(),
        ..Note::default()
    };
    feed.end("pass", "", BTreeMap::from([(0, text)]));
    let view = until("end", || look().filter(|view| view.summary.ended)).await;
    assert_eq!(view.summary.state, State::Passed);
    assert_eq!(view.steps[0].note.as_ref().unwrap().note, "it took long");
    assert!(observer.picture(&test.id).unwrap().is_none());

    // It ends without a word.
    drop(killed_feed);
    let ended = || find(&observer, &killed.id).filter(|run| run.ended);
    assert_eq!(until("end", ended).await.state, State::Interrupted);
    assert_eq!(observer.overview().unwrap().runs.len(), 2);
    let left = || {
        let left = fs::read_dir(lab.root().join("node/feed")).unwrap().count();
        (left == 0).then_some(())
    };
    until("empty folder", left).await;

    // A no counts, also if nobody reports then, and if there is a new yes before it is heard.
    agent.stop().await;
    member.share_details(false).unwrap();
    member.share_details(true).unwrap();
    assert_eq!(look().unwrap().target, "https://example.com");
    let agent = lab.report().await;
    until("no texts", || look().filter(|view| view.target.is_empty())).await;
    let (third, _feed) = begin(elsewhere.path(), 3);
    let later = || observer.run(&third.id).unwrap();
    let told = || later().filter(|view| view.target == "https://example.com");
    until("texts of a later run", told).await;
    assert!(look().unwrap().target.is_empty());

    member.share_details(false).unwrap();
    let hidden = || later().filter(|view| !view.details && view.target.is_empty());
    until("no texts", hidden).await;
    agent.stop().await;
    watching.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pc_that_restarts_goes_on() {
    let (desk, lab) = (Pc::new(), Pc::new());
    let (watching, center) = desk.watch(0);
    let observer = Observer::new(desk.root());
    lab.join(&center, "lab-1").await;
    let test = Test::begin(lab.project.path(), 1);
    test.write(0..2);
    let agent = lab.report().await;
    // Only one program on a PC reports.
    assert!(Agent::start(lab.root().to_owned()).await.unwrap().is_none());
    until("events", || {
        (events(&observer, &test.id) == 2).then_some(())
    })
    .await;
    agent.stop().await;
    let status = Membership::load(lab.root()).unwrap().status().unwrap();
    assert_eq!(status.state, "stopped");

    test.write(2..test.lines.len());
    let agent = lab.report().await;
    let seen = until("end", || find(&observer, &test.id).filter(|run| run.ended)).await;
    assert_eq!(seen.state, State::Passed);
    agent.stop().await;
    watching.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pc_can_be_removed_or_leave() {
    let (desk, lab) = (Pc::new(), Pc::new());
    let (watching, center) = desk.watch(0);
    let observer = Observer::new(desk.root());
    let member = lab.join(&center, "lab-1").await;
    let mut agent = lab.report().await;
    until("PC", || observer.overview().unwrap().pcs.pop()).await;
    center.remove(member.node_id()).unwrap();
    assert!(observer.overview().unwrap().pcs.is_empty());
    tokio::time::timeout(Duration::from_secs(20), agent.ended())
        .await
        .expect("the agent goes on");
    assert_eq!(member.status().unwrap().state, "removed");

    // It joins again as a new PC, and then leaves by itself.
    let again = lab.join(&center, "lab-1").await;
    assert_ne!(again.node_id(), member.node_id());
    assert!(leave(lab.root()).await.unwrap());
    assert!(Membership::load(lab.root()).is_none());
    assert!(Agent::start(lab.root().to_owned()).await.is_err());
    watching.stop().await;
}

/// The watching PC gets another address. Whoever joins again need not start reporting anew.
#[tokio::test(flavor = "multi_thread")]
async fn reporting_moves_with_the_other_pc() {
    let (desk, lab) = (Pc::new(), Pc::new());
    let (watching, center) = desk.watch(0);
    let port = watching.address().port();
    let member = lab.join(&center, "lab-1").await;
    let agent = lab.report().await;
    let is = |state: &'static str| {
        let member = member.clone();
        move || member.status().filter(|status| status.state == state)
    };
    until("connection", is("connected")).await;
    watching.stop().await;
    drop(center);
    until("break", is("connecting")).await;
    // Nobody else gets the old port meanwhile.
    let old = std::net::TcpListener::bind((HERE, port));
    let (watching, center) = desk.watch(0);
    assert_ne!(watching.address().port(), port);
    let again = lab.join(&center, "lab-1").await;
    assert_eq!(again.node_id(), member.node_id());
    until("connection", is("connected")).await;
    drop(old);
    agent.stop().await;
    watching.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_is_for_one_pc() {
    let (desk, first, second) = (Pc::new(), Pc::new(), Pc::new());
    let (watching, center) = desk.watch(0);
    let code = code(&center);
    let member = join(first.root(), &code, "").await.unwrap();
    assert!(!member.name().is_empty());
    // Doing it twice is fine, for the same PC.
    let again = join(first.root(), &code, "").await.unwrap();
    assert_eq!(again.node_id(), member.node_id());
    let error = join(second.root(), &code, "").await.unwrap_err();
    assert_eq!(error.trouble, Trouble::Refused);
    assert!(error.to_string().contains("already used"), "{error}");
    assert!(Membership::load(second.root()).is_none());
    assert!(join(second.root(), "argus-nonsense", "").await.is_err());

    // A PC reports to one other at a time.
    let other = Pc::new();
    let (other_watching, other_center) = other.watch(0);
    let error = join(first.root(), &self::code(&other_center), "")
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("Leave that one first"),
        "{error}"
    );
    other_watching.stop().await;
    watching.stop().await;
}

/// Somebody else answers at the address of the Control Center.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_said_to_somebody_else() {
    let (desk, lab, stranger) = (Pc::new(), Pc::new(), Pc::new());
    let (watching, center) = desk.watch(0);
    lab.join(&center, "lab-1").await;
    let (port, code) = (watching.address().port(), code(&center));
    watching.stop().await;
    let error = join(Pc::new().root(), &code, "").await.unwrap_err();
    assert_eq!(error.trouble, Trouble::Unreachable);

    let (watching, _center) = stranger.watch(port);
    let error = join(Pc::new().root(), &code, "").await.unwrap_err();
    assert_eq!(error.trouble, Trouble::Impostor);
    let agent = lab.report().await;
    let member = Membership::load(lab.root()).unwrap();
    until("warning", || {
        member.status().filter(|status| status.state == "blocked")
    })
    .await;
    assert!(
        Observer::new(stranger.root())
            .overview()
            .unwrap()
            .pcs
            .is_empty()
    );
    agent.stop().await;
    watching.stop().await;
}

/// Ask the page for something, as a program on this PC could.
async fn ask(url: &str, cookie: Option<&str>, host: Option<&str>) -> reqwest::Response {
    // Another request may have done it already.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut request = client.get(url);
    for (name, value) in [("cookie", cookie), ("host", host)] {
        if let Some(value) = value {
            request = request.header(name, value);
        }
    }
    request.send().await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_is_for_who_has_its_link() {
    let desk = Pc::new();
    let (watching, _center) = desk.watch(0);
    let page = Page::start(desk.root()).unwrap();
    let url = page.url();
    let (address, _) = url.split_once('?').unwrap();
    assert!(fs::read_to_string(page.link()).unwrap().contains(&url));
    for (url, status) in [(address, 401), (&format!("{address}?token=x"), 403)] {
        assert_eq!(ask(url, None, None).await.status(), status, "{url}");
    }
    let answer = ask(&url, None, None).await;
    assert_eq!(answer.status(), 303);
    assert_eq!(answer.headers()["location"], "/");
    let cookie = answer.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly; SameSite=Strict"), "{cookie}");
    let cookie = Some(cookie.split(';').next().unwrap());

    let html = ask(address, cookie, None).await;
    assert_eq!(html.status(), 200);
    let rules = html.headers()["content-security-policy"].to_str().unwrap();
    assert!(rules.starts_with("default-src 'none'"), "{rules}");
    for part in ["page.js", "view.js", "page.css", "api/fleet"] {
        let answer = ask(&format!("{address}{part}"), cookie, None).await;
        assert_eq!(answer.status(), 200, "{part}");
    }
    for part in [
        "api/runs/RUN-1",
        "api/runs/RUN-1/picture",
        "settings.json",
        "../x",
    ] {
        let answer = ask(&format!("{address}{part}"), cookie, None).await;
        assert_eq!(answer.status(), 404, "{part}");
    }
    // A name that somebody gave the address of this PC.
    let answer = ask(address, cookie, Some("evil.example:80")).await;
    assert_eq!(answer.status(), 403);
    let link = page.link().to_owned();
    page.stop().await;
    assert!(!link.exists());
    watching.stop().await;
}
