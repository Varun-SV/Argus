//! What Argus remembers about an app: the files in `.argus/knowledge` (specification C-02).
//!
//! For every app there is a graph of the states that it was seen in, and beside it a list
//! of observations and one of findings. This module reads them. Writing them, and looking
//! for similar states, comes with the engine.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::paths;
use crate::python::parse_json;

const GRAPH: &str = ".graph.json";

/// Name of an app's files: `https://example.test/app` is `https-example-test-app`.
#[must_use]
pub fn target_key(target: &str) -> String {
    let mut key = String::new();
    for ch in target.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            key.push(ch);
        } else if !key.ends_with('-') {
            key.push('-');
        }
    }
    let key: String = key.trim_matches('-').chars().take(40).collect();
    if key.is_empty() {
        "target".to_owned()
    } else {
        key
    }
}

/// A state that an app was seen in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// Title of its window.
    pub window_title: String,
    /// How often it was seen.
    pub visit_count: u64,
    /// Whether something was found wrong there.
    pub bug_found: bool,
    /// When it was seen last, in seconds since 1970.
    pub last_seen: Option<f64>,
}

/// Something that was done in one state and led to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    /// Where it was done.
    pub from: String,
    /// Where it led.
    pub to: String,
    /// What was done, each in a few words.
    pub actions: Vec<String>,
}

/// The states of an app and the ways between them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Graph {
    /// Every state by its id.
    pub states: BTreeMap<String, State>,
    /// In the order of the file.
    pub transitions: Vec<Transition>,
}

/// How much is known about an app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// States in the graph.
    pub states: usize,
    /// Ways between them.
    pub transitions: usize,
    /// Findings in the list.
    pub findings: usize,
    /// States where something was found wrong.
    pub states_with_findings: usize,
    /// Runs that observed it.
    pub sessions: usize,
}

/// The knowledge files of a project.
#[derive(Debug, Clone)]
pub struct KnowledgeFiles {
    project: PathBuf,
}

impl KnowledgeFiles {
    /// The files of the project in this folder. It doesn't have to have any.
    #[must_use]
    pub fn of_project(project_dir: &Path) -> Self {
        Self {
            project: project_dir.to_owned(),
        }
    }

    /// A project can come from someone else, so no link leads out of it.
    fn folder(&self) -> io::Result<PathBuf> {
        let mut folder = self.project.clone();
        for name in [".argus", "knowledge"] {
            folder.push(name);
            paths::refuse_link(&folder)?;
        }
        Ok(folder)
    }

    /// The keys of all apps with a graph, sorted.
    #[must_use]
    pub fn targets(&self) -> Vec<String> {
        let entries = self.folder().and_then(std::fs::read_dir);
        let entries = entries.into_iter().flatten();
        let names: BTreeSet<String> = entries
            .filter_map(|entry| {
                let name = entry.ok()?.file_name().into_string().ok()?;
                name.strip_suffix(GRAPH).map(str::to_owned)
            })
            .collect();
        names.into_iter().collect()
    }

    /// The graph of an app. It is empty if there is none, or none that can be read.
    #[must_use]
    pub fn graph(&self, target: &str) -> Graph {
        self.read(target, GRAPH)
            .and_then(|text| parse_json(&text))
            .and_then(|graph| Graph::from_document(&graph))
            .unwrap_or_default()
    }

    /// Everything that was observed in an app, oldest first.
    #[must_use]
    pub fn observations(&self, target: &str) -> Vec<Map<String, Value>> {
        self.rows(target, ".states.ndjson")
    }

    /// Everything that was found wrong in an app, oldest first.
    #[must_use]
    pub fn findings(&self, target: &str) -> Vec<Map<String, Value>> {
        self.rows(target, ".bugs.ndjson")
    }

    /// How much is known about an app.
    #[must_use]
    pub fn stats(&self, target: &str) -> Stats {
        let graph = self.graph(target);
        let sessions: BTreeSet<String> = self
            .observations(target)
            .iter()
            .map(|row| {
                row.get("session_id")
                    .map(Value::to_string)
                    .unwrap_or_default()
            })
            .collect();
        Stats {
            states: graph.states.len(),
            transitions: graph.transitions.len(),
            findings: self.findings(target).len(),
            states_with_findings: graph
                .states
                .values()
                .filter(|state| state.bug_found)
                .count(),
            sessions: sessions.len(),
        }
    }

    /// One JSON object per line. A line that holds anything else is left out.
    fn rows(&self, target: &str, ending: &str) -> Vec<Map<String, Value>> {
        let text = self.read(target, ending).unwrap_or_default();
        text.lines()
            .filter_map(|line| match parse_json(line) {
                Some(Value::Object(row)) => Some(row),
                _ => None,
            })
            .collect()
    }

    /// `None` if there is no such file, or if it is anything but a file of its own.
    fn read(&self, target: &str, ending: &str) -> Option<String> {
        let file = self.folder().ok()?.join(target_key(target) + ending);
        let mut file = paths::open_own_file(&file, OpenOptions::new().read(true)).ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        Some(text)
    }
}

impl Graph {
    /// Two kinds of files exist. The one without a vector store has the states by their id
    /// and a list of every step. The other is a "node-link" file of NetworkX, in which a way
    /// between two states stands once, with all that was done on it.
    fn from_document(document: &Value) -> Option<Self> {
        let edges = document.get("edges").or_else(|| document.get("links"));
        let edges = edges
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut graph = Self::default();
        match document.get("nodes")? {
            Value::Object(states) => {
                graph.states = states
                    .iter()
                    .map(|(id, state)| (id.clone(), State::from_document(state)))
                    .collect();
                graph.transitions = edges.iter().filter_map(Transition::from_list).collect();
            }
            Value::Array(states) => {
                graph.states = states
                    .iter()
                    .filter_map(|state| {
                        let id = state.get("id")?.as_str()?;
                        Some((id.to_owned(), State::from_document(state)))
                    })
                    .collect();
                graph.transitions = edges.iter().filter_map(Transition::from_object).collect();
            }
            _ => return None,
        }
        Some(graph)
    }
}

impl State {
    fn from_document(state: &Value) -> Self {
        let title = state.get("window_title").and_then(Value::as_str);
        Self {
            window_title: title.unwrap_or_default().to_owned(),
            visit_count: state
                .get("visit_count")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            bug_found: state.get("bug_found") == Some(&Value::Bool(true)),
            last_seen: state.get("last_seen").and_then(Value::as_f64),
        }
    }
}

impl Transition {
    fn from_list(edge: &Value) -> Option<Self> {
        let text = |index: usize| edge.get(index)?.as_str().map(str::to_owned);
        Some(Self {
            from: text(0)?,
            to: text(1)?,
            actions: text(2).into_iter().collect(),
        })
    }

    fn from_object(edge: &Value) -> Option<Self> {
        let text = |name: &str| edge.get(name)?.as_str().map(str::to_owned);
        let actions = edge.get("actions").and_then(Value::as_array);
        let actions = actions.into_iter().flatten().filter_map(Value::as_str);
        Some(Self {
            from: text("source")?,
            to: text("target")?,
            actions: actions.map(str::to_owned).collect(),
        })
    }
}
