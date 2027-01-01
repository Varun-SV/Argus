//! Saved chats and knowledge files against what the Python version wrote
//! (`tests/golden/state`).

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::path::{Path, PathBuf};

use argus_core::chats;
use argus_core::knowledge::{KnowledgeFiles, Stats, target_key};
use serde_json::{Value as Json, json};

fn recorded(path: &str) -> PathBuf {
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/state");
    golden.join(path)
}

fn expected(path: &str) -> Json {
    serde_json::from_slice::<Json>(&fs::read(recorded(path)).unwrap()).unwrap()["value"].clone()
}

/// A folder that no link leads to. On macOS the usual one for temporary files has one.
fn folder() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = argus_core::paths::resolve(folder.path()).unwrap();
    (folder, path)
}

/// Where the desktop app keeps the chats of a project, as the secret store names it too.
fn chat_file(state: &Path, project: &Path) -> PathBuf {
    let scope = argus_core::secret::desktop_scope(project);
    let key = scope.trim_end_matches('/').rsplit('/').next().unwrap();
    state.join("projects").join(key).join("conversations.json")
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn ids(chats: &[Json]) -> Vec<&str> {
    chats
        .iter()
        .map(|chat| chat["id"].as_str().unwrap())
        .collect()
}

#[test]
fn saved_chats_load_as_in_python() {
    let wanted = expected("conversations/expected/load_conversations.json");
    let store = recorded("conversations/xdg-state/argus/projects");
    let (_keep, folder) = folder();
    let state = folder.join("state");
    let env = |name: &str| (name == "ARGUS_GUI_STATE_DIR").then(|| state.display().to_string());
    // The recorded folders belong to projects that don't exist here, so each file moves to
    // the folder of a project that does.
    let keys = expected("conversations/expected/identity.json")["keys"].clone();
    let load = |identity: &str| {
        let project = folder.join(identity.rsplit('/').next().unwrap());
        fs::create_dir_all(&project).unwrap();
        let from = store.join(keys[identity].as_str().unwrap());
        let text = fs::read_to_string(from.join("conversations.json")).unwrap();
        write(&chat_file(&state, &project), &text);
        chats::load(&project, &env)
    };
    let busy = &wanted["busy_retention"]["load_conversations"];
    assert_eq!(&Json::from(load("/golden/project")), busy);
    let moved = load("/golden/legacy-project");
    let wanted_ids = &wanted["legacy_project_local_migration"]["load_conversations_ids"];
    assert_eq!(&json!(ids(&moved)), wanted_ids);
    assert!(load("/golden/non-list-project").is_empty());

    // A project without saved chats has none, and looking makes no folder for it.
    let other = folder.join("other");
    fs::create_dir(&other).unwrap();
    assert!(chats::load(&other, &env).is_empty());
    assert!(!chat_file(&state, &other).parent().unwrap().exists());
    assert!(chats::load(&folder.join("missing"), &env).is_empty());
    write(&chat_file(&state, &other), "[{\"id\": \"a\"");
    assert!(chats::load(&other, &env).is_empty());
}

#[test]
fn chats_that_an_early_version_kept_in_the_project_are_read() {
    let wanted = expected("conversations/expected/load_conversations.json");
    let wanted = &wanted["legacy_project_local_migration"]["load_conversations_ids"];
    let (_keep, folder) = folder();
    let env = |name: &str| {
        (name == "ARGUS_GUI_STATE_DIR").then(|| folder.join("state").display().to_string())
    };
    let project = folder.join("project");
    let early = project.join(".argus/gui/conversations.json");
    let input = recorded("conversations/inputs/legacy-project/.argus/gui/conversations.json");
    write(&early, &fs::read_to_string(input).unwrap());
    assert_eq!(&json!(ids(&chats::load(&project, &env))), wanted);
    assert!(early.exists());
    // Once the desktop app has moved them, its copy counts.
    write(
        &chat_file(&folder.join("state"), &project),
        "[{\"id\": \"new\"}]",
    );
    assert_eq!(ids(&chats::load(&project, &env)), ["new"]);
}

#[test]
#[cfg(target_os = "linux")]
fn chats_are_looked_for_where_python_keeps_them() {
    let wanted = expected("conversations/expected/identity.json")["gui_state_root"].clone();
    for (case, name, value) in [
        (
            "ARGUS_GUI_STATE_DIR=/golden/gui-state-override",
            "ARGUS_GUI_STATE_DIR",
            "/golden/gui-state-override",
        ),
        ("XDG_STATE_HOME set", "XDG_STATE_HOME", "/state"),
        ("XDG_STATE_HOME unset", "", ""),
        (
            "XDG_STATE_HOME=relative/state",
            "XDG_STATE_HOME",
            "relative/state",
        ),
    ] {
        let env = |asked: &str| match asked {
            "HOME" => Some("/home/me".to_owned()),
            _ => (asked == name).then(|| value.to_owned()),
        };
        let wanted = wanted[case].as_str().unwrap();
        let wanted = wanted
            .replace("<HOME>", "/home/me")
            .replace("<STATE_HOME>", "/state");
        assert_eq!(
            chats::state_folder(&env).unwrap(),
            Path::new(&wanted),
            "{case}"
        );
    }
}

fn stats(value: &Json) -> Stats {
    let number = |name: &str| usize::try_from(value[name].as_u64().unwrap()).unwrap();
    Stats {
        states: number("states"),
        transitions: number("transitions"),
        findings: number("bugs"),
        states_with_findings: number("bug_nodes"),
        sessions: number("sessions"),
    }
}

#[test]
fn knowledge_files_load_as_in_python() {
    let wanted = expected("knowledge/expected/store.json");
    let files = KnowledgeFiles::of_project(&recorded("knowledge/project"));
    for (target, key) in wanted["target_key"].as_object().unwrap() {
        assert_eq!(&target_key(target), key.as_str().unwrap(), "{target}");
    }
    assert_eq!(files.targets(), ["https-example-test-app", "notepad-exe"]);
    for (target, value) in wanted["get_stats_target"].as_object().unwrap() {
        assert_eq!(files.stats(target), stats(&value[target]), "{target}");
    }

    let graph = files.graph("notepad.exe");
    let save_as = wanted["ids"]["save_as"].as_str().unwrap();
    let editor = wanted["ids"]["editor"].as_str().unwrap();
    let state = &graph.states[save_as];
    assert_eq!(
        (state.window_title.as_str(), state.bug_found),
        ("Save As", true)
    );
    assert!(state.last_seen.is_some());
    let visits = wanted["confidence_for_state"]["after_graph_loaded"].as_u64();
    assert_eq!(Some(graph.states[editor].visit_count), visits);
    let first = &graph.transitions[0];
    assert_eq!((first.from.as_str(), first.to.as_str()), (editor, save_as));
    assert_eq!(first.actions, ["menu File>Save As"]);

    let found = &files.findings("notepad.exe")[0];
    let bug = &wanted["retrieve"]["past_bugs"][0];
    assert_eq!(
        (&found["title"], &found["severity"]),
        (&bug["title"], &bug["severity"])
    );
    assert_eq!(files.observations("notepad.exe")[0]["state_id"], editor);
}

#[test]
fn graphs_of_the_other_stores_are_read_too() {
    let (_keep, folder) = folder();
    let files = KnowledgeFiles::of_project(&folder);
    assert!(files.targets().is_empty());
    assert_eq!(files.stats("app"), Stats::default());

    // NetworkX calls the ways "links" up to version 3.3, and "edges" from then on.
    for name in ["links", "edges"] {
        let graph = json!({
            "directed": true, "multigraph": false, "graph": {},
            "nodes": [
                {"window_title": "A", "visit_count": 3, "bug_found": true, "last_seen": 1.5, "id": "a"},
                {"window_title": "B", "visit_count": 1, "bug_found": false, "id": "b"},
            ],
            name: [{"actions": ["click 1", "key enter"], "count": 2, "success": true,
                    "source": "a", "target": "b"}],
        });
        write(
            &folder.join(".argus/knowledge/app.graph.json"),
            &graph.to_string(),
        );
        let found = files.graph("App");
        assert_eq!(
            (found.states["a"].visit_count, found.states["a"].bug_found),
            (3, true)
        );
        assert_eq!(found.transitions[0].actions, ["click 1", "key enter"]);
        let found = files.stats("App");
        assert_eq!(
            (found.states, found.transitions, found.states_with_findings),
            (2, 1, 1)
        );
    }

    for broken in [
        "",
        "[]",
        "{\"nodes\": 5}",
        "{\"nodes\": {}, \"edges\": [5, [1, 2], []]}",
    ] {
        write(&folder.join(".argus/knowledge/app.graph.json"), broken);
        assert_eq!(files.stats("app"), Stats::default(), "{broken}");
    }
    let lines = "{\"session_id\": \"s1\"}\n\nnot json\n[1]\n{\"session_id\": \"s1\"}\n{}";
    write(&folder.join(".argus/knowledge/app.states.ndjson"), lines);
    assert_eq!(files.observations("app").len(), 3);
    assert_eq!(files.stats("app").sessions, 2);
}

#[test]
#[cfg(unix)]
fn a_link_in_place_of_a_file_is_not_followed() {
    use std::os::unix::fs::symlink;

    let (_keep, folder) = folder();
    let env = |name: &str| {
        (name == "ARGUS_GUI_STATE_DIR").then(|| folder.join("state").display().to_string())
    };
    let chats_elsewhere = folder.join("elsewhere/conversations.json");
    write(&chats_elsewhere, "[{\"id\": \"someone else's\"}]");
    for case in [
        "canonical file",
        "canonical folder",
        "project file",
        "project folder",
    ] {
        let project = folder.join(case);
        fs::create_dir(&project).unwrap();
        let (link, target) = match case {
            "canonical file" => (chat_file(&folder.join("state"), &project), &chats_elsewhere),
            "project file" => (
                project.join(".argus/gui/conversations.json"),
                &chats_elsewhere,
            ),
            "project folder" => (project.join(".argus/gui"), &folder.join("elsewhere")),
            _ => {
                let file = chat_file(&folder.join("state"), &project);
                (file.parent().unwrap().to_owned(), &folder.join("elsewhere"))
            }
        };
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(target, link).unwrap();
        assert!(chats::load(&project, &env).is_empty(), "{case}");
    }
}

#[test]
#[cfg(unix)]
fn knowledge_from_somewhere_else_is_not_read() {
    use std::os::unix::fs::symlink;

    let (_keep, folder) = folder();
    let graph = "{\"nodes\": {\"a\": {}}, \"edges\": []}";
    write(&folder.join("real/.argus/knowledge/app.graph.json"), graph);
    let real = |path: &str| folder.join("real").join(path);
    for (case, link) in [
        ("graph", ".argus/knowledge/app.graph.json"),
        ("folder", ".argus/knowledge"),
        ("argus", ".argus"),
    ] {
        let link_path = folder.join(case).join(link);
        fs::create_dir_all(link_path.parent().unwrap()).unwrap();
        symlink(real(link), link_path).unwrap();
    }
    let second_name = folder.join("second name/.argus/knowledge/app.graph.json");
    for (case, states) in [("graph", 0), ("folder", 0), ("argus", 0), ("real", 1)] {
        let files = KnowledgeFiles::of_project(&folder.join(case));
        assert_eq!(files.graph("app").states.len(), states, "{case}");
        // Only the name of the file is seen when the file itself is a link.
        let targets = usize::from(case == "graph" || case == "real");
        assert_eq!(files.targets().len(), targets, "{case}");
    }
    fs::create_dir_all(second_name.parent().unwrap()).unwrap();
    fs::hard_link(real(".argus/knowledge/app.graph.json"), second_name).unwrap();
    let files = KnowledgeFiles::of_project(&folder.join("second name"));
    assert_eq!(files.graph("app").states.len(), 0);
}

/// Nobody writes to the pipe, so reading it would never end.
#[test]
#[cfg(unix)]
fn a_pipe_in_place_of_a_file_does_not_stop_argus() {
    let (_keep, folder) = folder();
    let pipe = |path: &str| {
        let path = folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let made = std::process::Command::new("mkfifo").arg(path).status();
        assert!(made.unwrap().success());
    };
    pipe(".argus/knowledge/app.graph.json");
    pipe(".argus/knowledge/app.states.ndjson");
    pipe(".argus/gui/conversations.json");
    let files = KnowledgeFiles::of_project(&folder);
    assert_eq!(files.stats("app"), Stats::default());
    let env = |name: &str| {
        (name == "ARGUS_GUI_STATE_DIR").then(|| folder.join("state").display().to_string())
    };
    assert!(chats::load(&folder, &env).is_empty());
}
