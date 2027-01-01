//! The secret store against the one that the Python version wrote (`tests/golden/state`).
//! Every value here is a dummy.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use argus_core::config::Config;
use argus_core::secret::{Secret, SecretRef, SecretStore, desktop_scope};
use argus_core::yaml::{self, Value};
use serde_json::Value as Json;

fn recorded_store() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/state/secrets")
}

fn expected(name: &str) -> Json {
    let file = fs::read(recorded_store().join("expected").join(name)).unwrap();
    serde_json::from_slice::<Json>(&file).unwrap()["value"].clone()
}

fn nothing(_: &str) -> Option<String> {
    None
}

/// A folder that no link leads to. On macOS the usual one for temporary files has one.
fn folder() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = argus_core::paths::resolve(folder.path()).unwrap();
    (folder, path)
}

fn name(text: &str) -> SecretRef {
    SecretRef::parse(text).unwrap()
}

fn read(store: &SecretStore<'_>, reference: &str) -> Option<String> {
    let value = store.get(&name(reference)).unwrap();
    value.map(|value| value.expose().to_owned())
}

#[test]
fn names_are_the_ones_that_python_accepts() {
    for case in expected("references.json").as_array().unwrap() {
        let Some(text) = case["input"].as_str() else {
            continue; // not text
        };
        match SecretRef::parse(text) {
            Ok(found) if case["accepted"] == true => assert_eq!(found.as_str(), text),
            // The documentation writes the first part in capitals, so it is accepted.
            Ok(found) => {
                assert!(text.to_lowercase().starts_with("secret://argus/"), "{text}");
                assert_eq!(found.as_str(), "secret://argus/NAME");
            }
            Err(error) => assert_eq!(error.to_string(), case["error"]["message"], "{text}"),
        }
    }
}

#[test]
fn a_secret_can_be_saved_replaced_read_and_removed() {
    let (_keep, folder) = folder();
    let root = folder.join("new").join("secrets");
    let store = SecretStore::in_folder(root.clone(), &nothing).unwrap();
    // Looking into a store that isn't there makes none.
    assert!(store.names().unwrap().is_empty());
    assert_eq!(read(&store, "secret://argus/a"), None);
    assert!(!store.remove(&name("secret://argus/a")).unwrap());
    assert!(!root.exists());

    for (reference, value) in [
        ("secret://argus/b", "dummy-1"),
        ("secret://argus/a", "dummy-2"),
        ("SECRET://ARGUS/b", "dummy-3 \u{e4}\n"),
    ] {
        store
            .set(&name(reference), &value.to_owned().into())
            .unwrap();
    }
    assert_eq!(
        store.names().unwrap(),
        ["secret://argus/a", "secret://argus/b"]
    );
    assert_eq!(
        read(&store, "secret://argus/b").unwrap(),
        "dummy-3 \u{e4}\n"
    );

    let empty = store.set(&name("secret://argus/c"), &Secret::default());
    assert_eq!(
        empty.unwrap_err().to_string(),
        "secret value must be nonempty text"
    );

    // Nothing in the folder holds a value as it is, also not one that was replaced.
    for entry in fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        let bytes = fs::read(&path).unwrap();
        assert!(
            !bytes.windows(5).any(|part| part == b"dummy"),
            "{}",
            path.display()
        );
        assert!(!path.display().to_string().contains("unfinished"));
    }
    assert!(store.remove(&name("secret://argus/b")).unwrap());
    assert!(!store.remove(&name("secret://argus/b")).unwrap());
    assert_eq!(read(&store, "secret://argus/b"), None);

    let relative = SecretStore::in_folder("secrets".into(), &nothing).unwrap_err();
    assert_eq!(relative.to_string(), "secret store path must be absolute");
}

#[test]
fn several_programs_can_make_the_store_at_once() {
    let (_keep, folder) = folder();
    let root = folder.join("secrets");
    std::thread::scope(|scope| {
        for number in 0..12 {
            let root = root.clone();
            scope.spawn(move || {
                let store = SecretStore::in_folder(root, &nothing).unwrap();
                let reference = name(&format!("secret://argus/{number}"));
                store
                    .set(&reference, &format!("dummy-{number}").into())
                    .unwrap();
            });
        }
    });
    let store = SecretStore::in_folder(root, &nothing).unwrap();
    assert_eq!(store.names().unwrap().len(), 12);
    for number in 0..12 {
        let value = read(&store, &format!("secret://argus/{number}"));
        assert_eq!(value.unwrap(), format!("dummy-{number}"));
    }
}

#[test]
fn a_project_finds_the_key_that_the_desktop_app_saved_for_it() {
    let (_keep, folder) = folder();
    let home = folder.join("home").display().to_string();
    let env = move |name: &str| match name {
        "HOME" | "USERPROFILE" | "APPDATA" => Some(home.clone()),
        "USUAL_KEY" => Some("usual".to_owned()),
        _ => None,
    };
    let project = folder.join("project");
    let saved = format!("{}model/openai/one", desktop_scope(&project));
    let store = SecretStore::of_user(&env).unwrap();
    store
        .set(&name(&saved), &"saved".to_owned().into())
        .unwrap();

    let key = |project: &Path, provider: &str, reference: &str| {
        let text = format!(
            "provider: {provider}\nproviders: {{{provider}: {{api_key_ref: {reference:?}, \
             api_key_env: USUAL_KEY}}}}"
        );
        let Value::Map(settings) = yaml::from_str(&text).unwrap() else {
            panic!("settings are a mapping");
        };
        let config = Config::from_mapping(project.into(), (*settings).clone(), None, &env);
        config.unwrap().provider.api_key.expose().to_owned()
    };
    assert_eq!(key(&project, "openai", &saved), "saved");
    // A copy of the settings elsewhere, another provider and a missing entry don't get it.
    assert_eq!(key(&folder.join("copy"), "openai", &saved), "usual");
    assert_eq!(key(&project, "anthropic", &saved), "usual");
    assert_eq!(key(&project, "openai", &format!("{saved}-gone")), "usual");
    assert_eq!(key(&project, "openai", "secret://argus/other"), "usual");
}

/// Both versions use one store. CI sets the variable on every system.
#[test]
fn the_python_version_and_this_one_read_each_other() {
    let Some(python) = std::env::var_os("ARGUS_TEST_PYTHON") else {
        return;
    };
    let (_keep, folder) = folder();
    let root = folder.join("secrets");
    let run = |program: &str| {
        let output = Command::new(&python)
            .args(["-c", program])
            .arg(&root)
            .env(
                "PYTHONPATH",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let begin = "import sys; from argus.secrets import ArgusSecretStore; \
                 store = ArgusSecretStore(sys.argv[1]); ";
    run(&format!(
        "{begin} store.set('secret://argus/python', 'dummy \\u00e4')"
    ));
    let store = SecretStore::in_folder(root.clone(), &nothing).unwrap();
    assert_eq!(
        read(&store, "secret://argus/python").unwrap(),
        "dummy \u{e4}"
    );

    let rust = name("secret://argus/rust");
    store.set(&rust, &"dummy \u{fc}".to_owned().into()).unwrap();
    let found = run(&format!(
        "{begin} print(ascii((store.get('secret://argus/rust'), store.list_refs())))"
    ));
    assert_eq!(
        found.trim(),
        r"('dummy \xfc', ('secret://argus/python', 'secret://argus/rust'))"
    );
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// The recorded store. A checkout doesn't keep who may read a file.
    fn recorded(folder: &Path) -> PathBuf {
        let root = folder.join("secrets");
        fs::create_dir(&root).unwrap();
        let from = recorded_store().join("xdg-data/argus/secrets");
        for file in ["secrets.key", "secrets.sqlite3"] {
            fs::copy(from.join(file), root.join(file)).unwrap();
            set_mode(&root.join(file), 0o600);
        }
        root
    }

    #[test]
    fn the_store_of_the_python_version_is_read_and_kept() {
        let wanted = expected("store.json");
        let (_keep, folder) = folder();
        let root = recorded(&folder);
        let store = SecretStore::in_folder(root.clone(), &nothing).unwrap();
        let names: Vec<Json> = store.names().unwrap().into_iter().map(Json::from).collect();
        assert_eq!(Json::from(names), wanted["list_refs"]);
        for (reference, value) in wanted["get_dummy_values"].as_object().unwrap() {
            assert_eq!(read(&store, reference).as_deref(), value.as_str());
        }

        // The values can't be moved to another name.
        let database = rusqlite::Connection::open(root.join("secrets.sqlite3")).unwrap();
        database
            .execute(
                "UPDATE secrets SET protected = (SELECT protected FROM secrets WHERE ref LIKE \
                 '%api-token') WHERE ref LIKE '%from-stdin'",
                (),
            )
            .unwrap();
        let moved = store.get(&name("secret://argus/golden/from-stdin"));
        assert_eq!(
            moved.unwrap_err().to_string(),
            "Argus secret cannot be resolved"
        );

        // A new entry looks like the earlier ones.
        store
            .set(&name("secret://argus/new"), &"dummy".to_owned().into())
            .unwrap();
        let (hidden, time): (Vec<u8>, String) = database
            .query_row(
                "SELECT protected, updated_at FROM secrets WHERE ref = 'secret://argus/new'",
                (),
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((hidden[0], hidden.len()), (b'A', 1 + 12 + 5 + 16));
        assert_eq!((time.len(), &time[10..11], &time[26..]), (27, "T", "Z"));
    }

    #[test]
    fn a_new_store_is_only_for_this_user() {
        let (_keep, folder) = folder();
        let root = folder.join("secrets");
        let store = SecretStore::in_folder(root.clone(), &nothing).unwrap();
        store
            .set(&name("secret://argus/a"), &"dummy".to_owned().into())
            .unwrap();
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&root.join("secrets.key")), 0o600);
        assert_eq!(mode(&root.join("secrets.sqlite3")), 0o600);
        let schema: String = rusqlite::Connection::open(root.join("secrets.sqlite3"))
            .unwrap()
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table'",
                (),
                |row| row.get(0),
            )
            .unwrap();
        let wanted = &expected("store.json")["sqlite_dump"]["schema"][1][3];
        assert_eq!(schema, wanted.as_str().unwrap());
    }

    #[test]
    fn a_store_that_others_can_read_is_refused() {
        let (_keep, folder) = folder();
        let root = recorded(&folder);
        let store = SecretStore::in_folder(root.clone(), &nothing).unwrap();
        let one = name("secret://argus/golden/api-token");
        let unsafe_file = "Argus secret store file has unsafe permissions or type";

        set_mode(&root.join("secrets.key"), 0o644);
        assert_eq!(store.get(&one).unwrap_err().to_string(), unsafe_file);
        assert_eq!(store.names().unwrap().len(), 3);
        set_mode(&root.join("secrets.key"), 0o600);

        set_mode(&root.join("secrets.sqlite3"), 0o644);
        assert_eq!(store.get(&one).unwrap_err().to_string(), unsafe_file);
        assert_eq!(store.names().unwrap_err().to_string(), unsafe_file);
        set_mode(&root.join("secrets.sqlite3"), 0o600);

        fs::write(root.join("secrets.key"), "short").unwrap();
        let message = store.get(&one).unwrap_err().to_string();
        assert_eq!(message, "Argus secret key is invalid");
        fs::remove_file(root.join("secrets.key")).unwrap();
        let message = store.get(&one).unwrap_err().to_string();
        assert_eq!(message, "Argus secret cannot be resolved");
        assert!(!root.join("secrets.key").exists());
    }

    #[test]
    fn a_link_to_somewhere_else_is_refused() {
        let (_keep, folder) = folder();
        let real = recorded(&folder);
        let linked = folder.join("linked");
        symlink(&real, &linked).unwrap();
        let wanted = "secret store directory must not be a symlink or reparse point";
        for root in [linked.clone(), linked.join("below")] {
            let store = SecretStore::in_folder(root, &nothing).unwrap();
            assert_eq!(store.names().unwrap_err().to_string(), wanted);
            let saved = store.set(&name("secret://argus/a"), &"dummy".to_owned().into());
            assert_eq!(saved.unwrap_err().to_string(), wanted);
        }
        // The user's own home folder may be on another disk.
        let env = |name: &str| (name == "HOME").then(|| linked.display().to_string());
        let store = SecretStore::in_folder(linked.join("below"), &env).unwrap();
        assert!(store.names().unwrap().is_empty());

        let key = real.join("secrets.key");
        fs::rename(&key, folder.join("key")).unwrap();
        symlink(folder.join("key"), &key).unwrap();
        let store = SecretStore::in_folder(real, &nothing).unwrap();
        let message = store
            .get(&name("secret://argus/golden/api-token"))
            .unwrap_err();
        assert_eq!(
            message.to_string(),
            "Argus secret store file must not be a symlink or reparse point"
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_store_is_in_the_folder_that_python_uses() {
        let wanted = &expected("store.json")["default_secret_dir"];
        for (case, data_home) in [
            ("XDG_DATA_HOME empty", Some("")),
            ("XDG_DATA_HOME set", Some("/data")),
            ("XDG_DATA_HOME unset", None),
            ("XDG_DATA_HOME=relative/data", Some("relative/data")),
        ] {
            let env = |name: &str| match name {
                "HOME" => Some("/home/me".to_owned()),
                "XDG_DATA_HOME" => data_home.map(str::to_owned),
                _ => None,
            };
            match argus_core::secret::default_dir(&env) {
                Ok(found) => {
                    let wanted = wanted[case]["value"].as_str().unwrap();
                    let wanted = wanted
                        .replace("<HOME>", "/home/me")
                        .replace("<DATA_HOME>", "/data");
                    assert_eq!(found, Path::new(&wanted), "{case}");
                }
                Err(error) => assert_eq!(error.to_string(), wanted[case]["error"]["message"]),
            }
        }
    }
}
