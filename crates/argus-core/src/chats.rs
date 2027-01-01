//! Chats that the desktop app saved for a project.
//!
//! They are in the user's own folder, not in the project, in a file per project. This
//! module reads them. The desktop app owns the file and is the only one that writes it.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::Environment;
use crate::paths;
use crate::python::parse_json;

/// So many chats are taken from a place of an earlier version.
const KEPT: usize = 30;

/// Where the desktop app keeps what belongs to this user. `None` if the system names no
/// such folder.
#[must_use]
pub fn state_folder(env: Environment<'_>) -> Option<PathBuf> {
    let named = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(folder) = named("ARGUS_GUI_STATE_DIR") {
        return paths::expand_home(&folder, env);
    }
    let in_home = |path: &str| Some(paths::home_folder(env)?.join(path));
    if cfg!(windows) {
        return named("LOCALAPPDATA")
            .or_else(|| named("APPDATA"))
            .map(PathBuf::from)
            .or_else(|| in_home("AppData\\Local"))
            .map(|folder| folder.join("Argus"));
    }
    if cfg!(target_os = "macos") {
        return in_home("Library/Application Support/Argus");
    }
    named("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| in_home(".local/state"))
        .map(|folder| folder.join("argus"))
}

/// The saved chats of a project, newest first, as the desktop app wrote them. A project
/// without any, or a file that can't be read, has none.
///
/// Chats in the two places of earlier versions are read too, and stay there.
#[must_use]
pub fn load(project_dir: &Path, env: Environment<'_>) -> Vec<Value> {
    let Ok(project) = project_dir
        .canonicalize()
        .and_then(|_| paths::resolve(project_dir))
    else {
        return Vec::new();
    };
    saved_for(&paths::compared(&project), env)
        .or_else(|| {
            // Before the folder's name was compared as Windows does.
            let chats = saved_for(&project.to_string_lossy(), env)?;
            Some(chats.into_iter().take(KEPT).collect())
        })
        .or_else(|| {
            let folder = project.join(".argus");
            let file = folder.join("gui").join("conversations.json");
            let parts = [folder.as_path(), file.parent()?];
            let chats = read(&file, &parts)?;
            Some(chats.into_iter().take(KEPT).collect())
        })
        .unwrap_or_default()
}

/// `None` if there is no file for the project.
fn saved_for(project: &str, env: Environment<'_>) -> Option<Vec<Value>> {
    let key = paths::short_digest(project);
    let folder = state_folder(env)?.join("projects").join(key);
    match paths::link_on_the_way(&folder, env) {
        Ok(None) => read(&folder.join("conversations.json"), &[]),
        _ => Some(Vec::new()),
    }
}

/// The chats in a file. `None` if there is no such file, and none if it or a folder on the
/// way is a link or something else, or if it holds something else.
fn read(file: &Path, folders: &[&Path]) -> Option<Vec<Value>> {
    let folders = folders.iter().map(|folder| (*folder, true));
    for (path, is_folder) in folders.chain([(file, false)]) {
        match paths::look_at(path) {
            Ok(None) => return None,
            Ok(Some(found)) if paths::is_link(&found) => return Some(Vec::new()),
            Ok(Some(found)) if is_folder && found.is_dir() => {}
            // Nothing else, because reading a pipe could take forever.
            Ok(Some(found)) if !is_folder && found.is_file() => {}
            _ => return Some(Vec::new()),
        }
    }
    let text = std::fs::read(file)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok());
    match text.as_deref().and_then(parse_json) {
        Some(Value::Array(chats)) => Some(chats),
        _ => Some(Vec::new()),
    }
}
