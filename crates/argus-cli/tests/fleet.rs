//! `argus-next fleet`, with two users' folders on one computer as two PCs.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

fn fleet(root: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_argus-next"));
    command
        .arg("fleet")
        .args(arguments)
        .env("ARGUS_FLEET_DIR", root)
        .stdin(Stdio::null());
    command
}

fn text(output: &Output) -> String {
    let (out, err) = (&output.stdout, &output.stderr);
    String::from_utf8_lossy(&[out.as_slice(), err].concat()).into_owned()
}

/// Run a command to its end, and check its exit code.
fn done(command: &mut Command, code: i32) -> String {
    let output = command.output().unwrap();
    let text = text(&output);
    assert_eq!(output.status.code(), Some(code), "{text}");
    text
}

/// A program that runs until the test ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn watch(root: &Path) -> Running {
    let options = ["start", "--host", "127.0.0.1", "--port", "0", "--no-open"];
    let child = fleet(root, &options).stdout(Stdio::piped()).spawn();
    let mut running = Running(child.unwrap());
    let mut lines = BufReader::new(running.0.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap().contains("Ctrl+C stops watching")));
    // Somebody must read on, or the program waits for that.
    std::thread::spawn(move || lines.for_each(drop));
    running
}

#[test]
fn a_pc_joins_and_leaves() {
    let folder = tempfile::tempdir().unwrap();
    let [desk, lab, project] = ["desk", "lab", "project"].map(|name| {
        let path = folder.path().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    });
    let nothing = done(&mut fleet(&desk, &["status"]), 0);
    assert!(nothing.contains("isn't watching others"), "{nothing}");
    let early = done(&mut fleet(&desk, &["add"]), 2);
    assert!(early.contains("fleet start"), "{early}");

    let _watching = watch(&desk);
    let twice = done(&mut fleet(&desk, &["start", "--no-open"]), 2);
    assert!(twice.contains("already watching"), "{twice}");
    let added = done(&mut fleet(&desk, &["add", "--address", "127.0.0.1"]), 0);
    let code = added
        .lines()
        .find(|line| line.starts_with("argus-"))
        .unwrap();
    // Nobody can type it here.
    let blind = done(&mut fleet(&lab, &["join"]), 2);
    assert!(blind.contains("--stdin"), "{blind}");
    let project = project.to_str().unwrap();
    let options = [
        "join",
        "--stdin",
        "--name",
        "lab-1",
        "--no-connect",
        "--project",
        project,
    ];
    let mut join = fleet(&lab, &options);
    let mut join = join
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(join.stdin.take().unwrap(), "{code}").unwrap();
    let joined = join.wait_with_output().unwrap();
    assert!(joined.status.success(), "{}", text(&joined));
    assert!(text(&joined).contains("lab-1 now reports to"));
    let list = done(&mut fleet(&lab, &["projects"]), 0);
    assert!(list.trim().ends_with("project"), "{list}");
    let gone = done(&mut fleet(&lab, &["projects", project, "--remove"]), 0);
    assert!(gone.contains("aren't reported any more"), "{gone}");

    let status = done(&mut fleet(&lab, &["status"]), 0);
    assert!(status.contains("not reporting right now"), "{status}");
    // It is there before it reports for the first time.
    let status = done(&mut fleet(&desk, &["status"]), 0);
    assert!(status.contains("lab-1"), "{status}");
    let wrong = done(&mut fleet(&desk, &["remove", "lab-2", "--yes"]), 2);
    assert!(wrong.contains("no PC called lab-2"), "{wrong}");
    let left = done(&mut fleet(&lab, &["leave", "--yes"]), 0);
    assert!(left.contains("Left. The other PC"), "{left}");
    let again = done(&mut fleet(&lab, &["leave", "--yes"]), 2);
    assert!(again.contains("doesn't report"), "{again}");
}
