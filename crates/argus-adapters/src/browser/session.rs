//! A browser of Argus's own, with one page.
//!
//! It has a profile of its own, so it knows nothing of the person and leaves nothing behind.
//! Other browsers on the computer are never touched (ACT-07, TGT-04).

use std::ffi::OsString;
use std::fs;
use std::io::Read as _;
use std::path::Path;
use std::process::{ChildStderr, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use argus_core::stop::Stop;
use argus_platform::process::Program;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::line::{Line, Trouble};

/// How long the browser may take to start, and to open a page.
const STARTS: Duration = Duration::from_secs(30);
/// How long it may take for anything else.
const ANSWERS: Duration = Duration::from_secs(30);
/// How long it may take to end by itself.
const ENDS: Duration = Duration::from_secs(3);
/// How long its files may still be in use then.
const LETS_GO: Duration = Duration::from_secs(5);

/// The size of the page, as in the Python version.
pub(super) const WIDTH: i64 = 1280;
pub(super) const HEIGHT: i64 = 720;

/// What a browser doesn't need for a test, and what would ask the person something.
const ARGUMENTS: [&str; 21] = [
    "--headless=new",
    "--remote-debugging-pipe",
    "--no-startup-window",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-breakpad",
    "--disable-component-update",
    "--disable-default-apps",
    "--disable-extensions",
    "--disable-hang-monitor",
    "--disable-search-engine-choice-screen",
    "--disable-sync",
    "--deny-permission-prompts",
    "--hide-scrollbars",
    // A test sees the same pages on every computer, as in the Python version.
    "--lang=en-US",
    "--metrics-recording-only",
    "--mute-audio",
    "--password-store=basic",
    "--use-mock-keychain",
    "--disable-features=Translate,MediaRouter,OptimizationHints,NetworkTimeServiceQuerying,\
     AutofillServerCommunication,AimEnabled,AimServerEligibilityEnabled,PreconnectToSearch",
];

/// Without these, the browser would fetch a dictionary, and offer to keep passwords.
const SETTINGS: &str = r#"{
    "browser": {"enable_spellchecking": false},
    "spellcheck": {"blocked_dictionaries": ["en-US"]},
    "credentials_enable_service": false,
    "profile": {"password_manager_enabled": false}
}"#;

const PAGE: &str = include_str!("page.js");

/// A browser with one page. When it is dropped, it is ended.
#[derive(Debug)]
pub(super) struct Session {
    program: Program,
    line: Line,
    complaints: Arc<Mutex<Vec<u8>>>,
    profile: Option<TempDir>,
    stop: Stop,
    /// The line to the page.
    page: String,
    /// The page itself. Its main frame has the same name.
    target: String,
    /// The functions of Argus, in a world of their own.
    tools: Option<String>,
    /// The page is being replaced by another one.
    loads: bool,
    /// The documents that took the place of the one before, since an address was opened.
    opened: Vec<String>,
    /// The document that has been read to its end.
    loaded: String,
    /// The page has crashed.
    crashed: bool,
    /// What dialogs said since somebody asked.
    dialogs: Vec<String>,
}

impl Session {
    /// Start a browser with an empty page.
    pub(super) fn start(program: &Path, sandbox: bool, stop: &Stop) -> Result<Self, String> {
        let profile = tempfile::Builder::new().prefix("argus-browser-").tempdir();
        let profile =
            profile.map_err(|error| format!("it gets no folder for its files: {error}"))?;
        let settings = profile.path().join("Default");
        let settings = fs::create_dir(&settings)
            .and_then(|()| fs::write(settings.join("Preferences"), SETTINGS));
        settings.map_err(|error| format!("its settings can't be written: {error}"))?;
        let mut command = Command::new(program);
        command.args(ARGUMENTS);
        command.arg(format!("--window-size={WIDTH},{HEIGHT}"));
        if !sandbox {
            command.arg("--no-sandbox");
        }
        let mut folder = OsString::from("--user-data-dir=");
        folder.push(profile.path());
        command.arg(folder);
        command.current_dir(profile.path());
        // Chrome on Linux takes its language from here.
        command.env("LANGUAGE", "en_US");
        command.stdin(Stdio::null()).stdout(Stdio::null());
        command.stderr(Stdio::piped());
        let pipes = |reads, writes| format!("--remote-debugging-io-pipes={reads},{writes}").into();
        let started = Program::start_controlled(command, pipes);
        let (mut program, out, incoming) = started.map_err(|error| error.to_string())?;
        let complaints = keep_end(program.pipes().2);
        let line = Line::new(out, incoming).map_err(|error| error.to_string())?;
        let mut session = Self {
            program,
            line,
            complaints,
            profile: Some(profile),
            stop: stop.clone(),
            page: String::new(),
            target: String::new(),
            tools: None,
            loads: false,
            opened: Vec::new(),
            loaded: String::new(),
            crashed: false,
            dialogs: Vec::new(),
        };
        match session.open_page() {
            Ok(()) => Ok(session),
            Err(trouble) => Err(session.why(trouble)),
        }
    }

    fn open_page(&mut self) -> Result<(), Trouble> {
        let until = Instant::now() + STARTS;
        let page = json!({"url": "about:blank", "width": WIDTH, "height": HEIGHT});
        let page = self.ask(None, "Target.createTarget", page, until)?;
        self.target = text(&page, "targetId")?;
        let attach = json!({"targetId": self.target, "flatten": true});
        let attached = self.ask(None, "Target.attachToTarget", attach, until)?;
        self.page = text(&attached, "sessionId")?;
        // A test must not fill the disk of the person.
        let downloads = json!({"behavior": "deny"});
        self.ask(None, "Browser.setDownloadBehavior", downloads, until)?;
        let size = json!({
            "width": WIDTH, "height": HEIGHT, "deviceScaleFactor": 1, "mobile": false,
        });
        for (method, parameters) in [
            ("Page.enable", json!({})),
            ("Inspector.enable", json!({})),
            ("Page.setLifecycleEventsEnabled", json!({"enabled": true})),
            ("Emulation.setDeviceMetricsOverride", size),
        ] {
            self.of_page(method, parameters, until)?;
        }
        Ok(())
    }

    /// Why the browser doesn't work, in its own words if it has any.
    fn why(&mut self, trouble: Trouble) -> String {
        match trouble {
            Trouble::Refused(why) => return why,
            Trouble::TimedOut => return "it took too long".to_owned(),
            Trouble::Stopped => return "the run was stopped".to_owned(),
            Trouble::Gone => {}
        }
        // Its last words may still be on their way.
        let began = Instant::now();
        while matches!(self.program.exit_code(), Ok(None)) && began.elapsed() < ENDS {
            thread::sleep(Duration::from_millis(20));
        }
        thread::sleep(Duration::from_millis(50));
        let complaints = self.complaints.lock();
        let complaints = complaints.unwrap_or_else(PoisonError::into_inner);
        let complaints = String::from_utf8_lossy(&complaints);
        if complaints.contains("sandbox") {
            return "its sandbox can't start here. Install Google Chrome from its own package, \
                    which allows that, and don't run Argus as root"
                .to_owned();
        }
        let last = complaints
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty());
        last.map_or_else(
            || "it ended at once".to_owned(),
            |line| line.trim().to_owned(),
        )
    }

    /// Ask the page something that the browser knows.
    pub(super) fn of_page(
        &mut self,
        method: &str,
        parameters: Value,
        until: Instant,
    ) -> Result<Value, Trouble> {
        let page = self.page.clone();
        self.ask(Some(&page), method, parameters, until)
    }

    /// The same, with the usual time.
    pub(super) fn tell(&mut self, method: &str, parameters: Value) -> Result<Value, Trouble> {
        self.of_page(method, parameters, Instant::now() + ANSWERS)
    }

    fn ask(
        &mut self,
        session: Option<&str>,
        method: &str,
        parameters: Value,
        until: Instant,
    ) -> Result<Value, Trouble> {
        let number = self.line.send(session, method, parameters)?;
        loop {
            if self.crashed {
                return Err(Trouble::Gone);
            }
            let stop = self.stop.clone();
            let mut message = self.line.next(until, &stop)?;
            if message["id"] != number {
                self.hear(&message)?;
                continue;
            }
            if let Some(why) = message.pointer("/error/message").and_then(Value::as_str) {
                return Err(Trouble::Refused(why.to_owned()));
            }
            return Ok(message["result"].take());
        }
    }

    /// Something happened in the page.
    fn hear(&mut self, event: &Value) -> Result<(), Trouble> {
        let about = &event["params"];
        let is_main = about["frameId"] == *self.target;
        match event["method"].as_str().unwrap_or_default() {
            "Page.frameStartedLoading" if is_main => self.loads = true,
            "Page.frameStoppedLoading" if is_main => self.loads = false,
            "Page.frameRequestedNavigation" if is_main => {
                self.loads |= about["disposition"] == "currentTab";
            }
            "Page.lifecycleEvent" if is_main && about["name"] == "DOMContentLoaded" => {
                self.loads = false;
                about["loaderId"]
                    .as_str()
                    .unwrap_or_default()
                    .clone_into(&mut self.loaded);
            }
            "Page.frameNavigated" if about["frame"]["id"] == *self.target => {
                self.tools = None;
                if let Some(document) = about["frame"]["loaderId"].as_str() {
                    self.opened.push(document.to_owned());
                }
            }
            "Inspector.targetCrashed" => self.crashed = true,
            // While a dialog is open, nothing else in the page goes on.
            "Page.javascriptDialogOpening" => {
                let (kind, says) = (&about["type"], &about["message"]);
                let may_leave = kind == "beforeunload";
                if !may_leave {
                    let (kind, says) = (kind.as_str(), says.as_str());
                    let (kind, says) = (kind.unwrap_or_default(), says.unwrap_or_default());
                    self.dialogs.push(format!("{kind}: {says}"));
                }
                let page = self.page.clone();
                let answer = json!({"accept": may_leave});
                self.line
                    .send(Some(&page), "Page.handleJavaScriptDialog", answer)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// What dialogs said since the last time. Each was closed at once.
    pub(super) fn dialogs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.dialogs)
    }

    /// Open an address, and wait until its text is there. Pictures may come later.
    pub(super) fn open(&mut self, address: &str) -> Result<(), String> {
        let until = Instant::now() + STARTS;
        self.opened.clear();
        let opened = self.of_page("Page.navigate", json!({"url": address}), until);
        let opened = opened.map_err(|trouble| self.why(trouble))?;
        if let Some(why) = opened["errorText"].as_str().filter(|why| !why.is_empty()) {
            return Err(why.to_owned());
        }
        // Without one, it was only another place on the same page.
        let Some(document) = opened["loaderId"].as_str() else {
            return Ok(());
        };
        while !self.has_loaded(document) {
            let stop = self.stop.clone();
            let heard = self.line.next(until, &stop);
            let heard = heard.and_then(|event| self.hear(&event));
            heard.map_err(|trouble| self.why(trouble))?;
            if self.crashed {
                return Err("the page crashed".to_owned());
            }
        }
        Ok(())
    }

    /// Whether the text of a document is there, or that of one which took its place since.
    fn has_loaded(&self, document: &str) -> bool {
        let since = self.opened.iter().skip_while(|opened| *opened != document);
        self.loaded == document || since.into_iter().any(|opened| *opened == self.loaded)
    }

    /// Wait until no other page is on its way, but not for long.
    fn settle(&mut self) -> Result<(), Trouble> {
        /// A page that loads for longer is looked at as it is.
        const LONGEST: Duration = Duration::from_secs(10);
        let until = Instant::now() + LONGEST;
        while let Some(event) = self.line.ready() {
            self.hear(&event)?;
        }
        while self.loads && !self.crashed {
            let stop = self.stop.clone();
            match self.line.next(until, &stop) {
                Ok(event) => self.hear(&event)?,
                Err(Trouble::TimedOut) => self.loads = false,
                Err(trouble) => return Err(trouble),
            }
        }
        Ok(())
    }

    /// Call one of the functions of Argus in the page. The answer is a value, or the name of
    /// what stays in the page.
    pub(super) fn call(
        &mut self,
        name: &str,
        arguments: Vec<Value>,
        stays: bool,
    ) -> Result<Value, Trouble> {
        let tools = self.tools()?;
        let function = format!("async function (...all) {{ return await this.{name}(...all); }}");
        self.of_object(&tools, &function, arguments, stays)
    }

    /// The functions of Argus. Every page needs them anew, and has them once it is drawn.
    fn tools(&mut self) -> Result<String, Trouble> {
        self.settle()?;
        if let Some(tools) = &self.tools {
            return Ok(tools.clone());
        }
        let world = json!({"frameId": self.target, "worldName": "argus"});
        let world = self.tell("Page.createIsolatedWorld", world)?;
        let world = world["executionContextId"].as_i64();
        let world = world.ok_or_else(|| Trouble::Refused("the page has no world".to_owned()))?;
        let tools = json!({"contextId": world, "expression": PAGE});
        let tools = self.tell("Runtime.evaluate", tools)?;
        let tools = result_of(tools, true)?;
        let tools = tools.as_str().unwrap_or_default().to_owned();
        let drawn = "async function () { await this.drawn(); }";
        self.of_object(&tools, drawn, Vec::new(), false)?;
        self.tools = Some(tools.clone());
        Ok(tools)
    }

    /// Wait until a page that has just loaded is there for the keyboard. The answer is a name
    /// for it, or `None` if it goes away for another one, which the next look finds.
    pub(super) fn be_drawn(&mut self) -> Result<Option<String>, Trouble> {
        match self.tools() {
            Ok(page) => Ok(Some(page)),
            Err(Trouble::Refused(_)) => Ok(None),
            Err(trouble) => Err(trouble),
        }
    }

    /// Whether the page is still there and stays, after it had the time to act on a key.
    pub(super) fn stays(&mut self, page: &str) -> Result<bool, Trouble> {
        // A form is sent a moment after the key. Until then nothing says so.
        let waits = "async function () { await this.drawn(); }";
        match self.of_object(page, waits, Vec::new(), false) {
            Ok(_) | Err(Trouble::Refused(_)) => {}
            Err(trouble) => return Err(trouble),
        }
        while let Some(event) = self.line.ready() {
            self.hear(&event)?;
        }
        Ok(!self.loads && self.tools.as_deref() == Some(page))
    }

    /// Ask something of an object that stayed in the page.
    pub(super) fn of_object(
        &mut self,
        object: &str,
        function: &str,
        arguments: Vec<Value>,
        stays: bool,
    ) -> Result<Value, Trouble> {
        let answer = self.tell(
            "Runtime.callFunctionOn",
            json!({
                "objectId": object,
                "functionDeclaration": function,
                "arguments": arguments,
                "awaitPromise": true,
                "returnByValue": !stays,
            }),
        )?;
        result_of(answer, stays)
    }

    /// Whether a click at a point gets to a frame.
    pub(super) fn is_frame_at(&mut self, x: f64, y: f64) -> Result<bool, Trouble> {
        // The browser counts from the start of the page here, and also looks behind closed walls.
        let scrolled = self.call("scrolled", Vec::new(), false)?;
        let from_start =
            |at: f64, axis: usize| (at + scrolled[axis].as_f64().unwrap_or(0.0)).floor();
        #[allow(clippy::cast_possible_truncation)] // No page is that large.
        let (x, y) = (from_start(x, 0) as i64, from_start(y, 1) as i64);
        self.tell("DOM.enable", json!({}))?;
        let found = self.tell("DOM.getNodeForLocation", json!({"x": x, "y": y}));
        let gets_there = match found {
            // There is nothing at all.
            Err(Trouble::Refused(_)) => Ok(false),
            Err(trouble) => return Err(trouble),
            Ok(found) if found["frameId"] != self.target.as_str() => Ok(true),
            Ok(found) => {
                let node = json!({"backendNodeId": found["backendNodeId"]});
                let node = self.tell("DOM.describeNode", node);
                node.map(|found| is_frame(&found["node"]))
            }
        };
        self.tell("DOM.disable", json!({}))?;
        gets_there
    }

    /// Whether what is typed can get to a frame.
    pub(super) fn is_frame_focused(&mut self) -> Result<bool, Trouble> {
        let active = self.call("active", Vec::new(), true)?;
        let active = active.as_str().unwrap_or_default().to_owned();
        let node = json!({"objectId": active, "depth": 0});
        let node = self.tell("DOM.describeNode", node)?["node"].take();
        let roots = node["shadowRoots"].as_array().into_iter().flatten();
        let is_closed = roots.clone().any(|root| root["shadowRootType"] == "closed");
        let gets_there = if is_frame(&node) {
            true
        } else if is_closed {
            // The page only says that it is somewhere behind this wall. There it could be in
            // any frame.
            let all = json!({"objectId": active, "depth": -1, "pierce": true});
            has_frame(&self.tell("DOM.describeNode", all)?["node"])
        } else {
            false
        };
        self.forget(&active)?;
        Ok(gets_there)
    }

    /// The addresses of all frames in the page if what is typed can get to one of them.
    pub(super) fn frames_with_keyboard(&mut self) -> Result<Option<Vec<String>>, Trouble> {
        Ok(match self.is_frame_focused()? {
            true => Some(self.frames()?),
            false => None,
        })
    }

    /// The addresses of all frames in the page.
    pub(super) fn frames(&mut self) -> Result<Vec<String>, Trouble> {
        fn below(tree: &Value, page: &str, addresses: &mut Vec<String>) {
            for child in tree["childFrames"].as_array().into_iter().flatten() {
                let part = |name: &str| child["frame"][name].as_str().unwrap_or_default();
                let made = ["about:", "blob:"];
                let address = if !made.iter().any(|made| part("url").starts_with(made)) {
                    part("url").to_owned()
                } else if part("securityOrigin").starts_with("http") {
                    format!("{}/", part("securityOrigin"))
                } else {
                    // One without an address of its own belongs to the page that made it.
                    page.to_owned()
                };
                below(child, &address, addresses);
                addresses.push(address);
            }
        }
        let tree = self.tell("Page.getFrameTree", json!({}))?["frameTree"].take();
        let page = tree["frame"]["url"].as_str().unwrap_or_default();
        let mut addresses = Vec::new();
        below(&tree, page, &mut addresses);
        // The frames of other sites live in programs of their own.
        let targets = self.ask(
            None,
            "Target.getTargets",
            json!({}),
            Instant::now() + ANSWERS,
        )?;
        let targets = targets["targetInfos"].as_array().into_iter().flatten();
        let targets = targets.filter(|target| {
            let kind = target["type"].as_str().unwrap_or_default();
            !matches!(kind, "page" | "tab" | "browser") && !kind.contains("work")
        });
        let targets = targets.filter_map(|target| target["url"].as_str());
        // The browser shows parts of itself in the same way. No page can have them inside.
        let is_own = |url: &str| {
            let schemes = ["chrome:", "edge:", "devtools:"];
            schemes.iter().any(|scheme| url.starts_with(scheme))
        };
        addresses.extend(targets.filter(|url| !is_own(url)).map(str::to_owned));
        Ok(addresses)
    }

    /// Something that stayed in the page isn't needed any more.
    pub(super) fn forget(&mut self, object: &str) -> Result<(), Trouble> {
        self.tell("Runtime.releaseObject", json!({"objectId": object}))?;
        Ok(())
    }

    /// Give the page the functions of Argus again.
    pub(super) fn start_anew(&mut self) {
        self.tools = None;
    }

    /// Whether the page can be used.
    pub(super) fn is_alive(&self) -> bool {
        !self.crashed && !self.line.is_closed()
    }

    /// End the browser and delete its files.
    pub(super) fn end(&mut self) -> Result<(), String> {
        let Some(profile) = self.profile.take() else {
            return Ok(());
        };
        if self.line.send(None, "Browser.close", json!({})).is_ok() {
            let began = Instant::now();
            while matches!(self.program.exit_code(), Ok(None)) && began.elapsed() < ENDS {
                thread::sleep(Duration::from_millis(10));
            }
        }
        self.program.stop(Duration::ZERO);
        // On Windows, files can't be deleted while anything still has them open.
        let folder = profile.keep();
        let began = Instant::now();
        loop {
            match fs::remove_dir_all(&folder) {
                Err(error) if folder.exists() => {
                    if began.elapsed() > LETS_GO {
                        let folder = folder.display();
                        return Err(format!("the files in {folder} can't be deleted: {error}"));
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                _ => return Ok(()),
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Whoever wants to know of a problem ends it before.
        let _ = self.end();
    }
}

fn text(answer: &Value, name: &str) -> Result<String, Trouble> {
    let text = answer[name].as_str().map(str::to_owned);
    text.ok_or_else(|| Trouble::Refused(format!("it said nothing about its {name}")))
}

/// Whether a node shows a page of its own.
fn is_frame(node: &Value) -> bool {
    const FRAMES: [&str; 6] = [
        "iframe",
        "frame",
        "object",
        "embed",
        "fencedframe",
        "portal",
    ];
    let name = node["localName"].as_str();
    name.is_some_and(|name| FRAMES.contains(&name))
}

/// Whether there is a frame in a node, also behind closed walls.
fn has_frame(node: &Value) -> bool {
    let below = ["children", "shadowRoots"].map(|name| node[name].as_array());
    is_frame(node) || below.into_iter().flatten().flatten().any(has_frame)
}

/// What a function gave back.
fn result_of(mut answer: Value, stays: bool) -> Result<Value, Trouble> {
    if let Some(problem) = answer.get("exceptionDetails") {
        let what = problem
            .pointer("/exception/description")
            .unwrap_or(&problem["text"]);
        let what = what.as_str().unwrap_or("it failed");
        return Err(Trouble::Refused(what.to_owned()));
    }
    let part = if stays { "objectId" } else { "value" };
    Ok(answer["result"][part].take())
}

/// Keep the last of what the browser complains about.
fn keep_end(stream: Option<ChildStderr>) -> Arc<Mutex<Vec<u8>>> {
    const KEPT: usize = 64 * 1024;
    let kept = Arc::<Mutex<Vec<u8>>>::default();
    let Some(mut stream) = stream else {
        return kept;
    };
    let fill = Arc::clone(&kept);
    let reader = thread::Builder::new().name("argus-browser".to_owned());
    // Without the thread, its complaints are only lost when it has too many of them.
    let _ = reader.spawn(move || {
        let mut part = [0; 4096];
        while let Ok(length @ 1..) = stream.read(&mut part) {
            let mut kept = fill.lock().unwrap_or_else(PoisonError::into_inner);
            kept.extend_from_slice(&part[..length]);
            let more = kept.len().saturating_sub(KEPT);
            kept.drain(..more);
        }
    });
    kept
}
