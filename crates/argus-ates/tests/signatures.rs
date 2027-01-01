//! Signed runs (specification V08). The same signatures are made by another program in
//! `tests/golden/signatures`.

#![allow(clippy::unwrap_used)] // a broken fixture should stop the test

use std::fs;
use std::path::{Path, PathBuf};

use argus_ates::{PublicKey, SIGNATURES, Signature, SigningKey, sign, signature, verify};
use argus_core::secret::Secret;
use tempfile::TempDir;

fn golden(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden")
        .join(path)
}

/// A key from a seed of 32 equal bytes, in base64 without its end.
fn key(seed: &str) -> SigningKey {
    SigningKey::from_secret(&Secret::from(seed.to_owned())).unwrap()
}

fn ours() -> SigningKey {
    key("CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk")
}

fn theirs() -> SigningKey {
    SigningKey::generate().unwrap()
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

/// A stored run in a folder of its own, as it is after somebody passed it on.
fn run(name: &str) -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let runs = golden(&format!("ates/stores/{name}/project/.argus/runs"));
    let stored = if runs.is_dir() {
        let runs = fs::read_dir(runs)
            .unwrap()
            .map(|entry| entry.unwrap().path());
        runs.into_iter().find(|path| path.is_dir()).unwrap()
    } else {
        golden(&format!("reports/{name}"))
    };
    let id = if stored.ends_with(name) {
        "RUN-1".as_ref()
    } else {
        stored.file_name().unwrap()
    };
    let run = folder.path().join(id);
    copy(&stored, &run);
    if stored.ends_with(name) {
        // The files that these runs kept aren't stored, nor is the key for their numbers.
        fs::write(run.join(".ates-artifact-hmac-key"), [7; 32]).unwrap();
        let events = fs::read_to_string(run.join("evidence.jsonl")).unwrap();
        for line in events.lines() {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            if let Some(path) = event.pointer("/payload/artifact/path") {
                let path = path.as_str().unwrap();
                fs::create_dir_all(run.join(path).parent().unwrap()).unwrap();
                fs::write(run.join(path), path).unwrap();
            }
        }
    }
    (folder, run)
}

#[test]
fn another_program_makes_the_same_signatures() {
    let mut count = 0;
    for entry in fs::read_dir(golden("signatures")).unwrap() {
        let entry = entry.unwrap().file_name().into_string().unwrap();
        let Some(name) = entry.strip_suffix(".intoto.jsonl") else {
            continue;
        };
        let (_folder, run) = run(name);
        let file = sign(&run, &ours()).unwrap();
        let wanted = fs::read(golden("signatures").join(&entry)).unwrap();
        assert!(fs::read(file).unwrap() == wanted, "{name}");
        let by = Signature::By(vec![ours().public()]);
        assert_eq!(signature(&run).unwrap(), by, "{name}");
        // Once is enough.
        sign(&run, &ours()).unwrap();
        assert!(fs::read(run.join(SIGNATURES)).unwrap() == wanted, "{name}");
        count += 1;
    }
    assert!(count >= 8);
}

#[test]
fn a_change_shows() {
    let (_folder, run) = run("cli-pass");
    assert_eq!(signature(&run).unwrap(), Signature::None);
    sign(&run, &ours()).unwrap();
    let by_us = Signature::By(vec![ours().public()]);

    // The signature is of the manifest, and the manifest names the other files.
    let evidence = run.join("evidence.jsonl");
    let bytes = fs::read(&evidence).unwrap();
    fs::write(&evidence, [&bytes, &b"\n"[..]].concat()).unwrap();
    assert!(verify(&run).is_err());
    assert_eq!(signature(&run).unwrap(), by_us);
    fs::remove_file(&evidence).unwrap();
    let missing = verify(&run).unwrap_err().to_string();
    assert!(
        missing.starts_with("evidence.jsonl can't be read"),
        "{missing}"
    );
    fs::write(&evidence, bytes).unwrap();
    assert!(verify(&run).is_ok());

    let manifest = run.join("manifests/package-manifest-0001.json");
    let bytes = fs::read(&manifest).unwrap();
    for changed in [Some([&bytes, &b" "[..]].concat()), None] {
        match changed {
            Some(changed) => fs::write(&manifest, changed).unwrap(),
            None => fs::remove_file(&manifest).unwrap(),
        }
        let why = "it belongs to another run, or the manifest of this one was changed";
        assert_eq!(signature(&run).unwrap(), Signature::Invalid(why));
        assert!(verify(&run).is_err());
    }
    fs::write(&manifest, bytes).unwrap();
    assert_eq!(signature(&run).unwrap(), by_us);

    // The name of the key is part of the file. Another name doesn't fit the signature.
    let file = run.join(SIGNATURES);
    let lines = fs::read_to_string(&file).unwrap();
    let other = theirs().public().to_string();
    fs::write(&file, lines.replace(&ours().public().to_string(), &other)).unwrap();
    let why = "it was changed, or somebody else made it";
    assert_eq!(signature(&run).unwrap(), Signature::Invalid(why));
    let first = lines.lines().next().unwrap();
    fs::write(&file, first).unwrap();
    let why = "a part of it is missing";
    assert_eq!(signature(&run).unwrap(), Signature::Invalid(why));
}

#[test]
fn signatures_of_others_stay() {
    let (_folder, run) = run("cli-pass");
    let file = run.join(SIGNATURES);
    // A file of another tool, whose last line has no end.
    let foreign = r#"{"payloadType":"text/plain","payload":"aGk=","signatures":[]}"#;
    fs::write(&file, format!("not JSON\n{foreign}")).unwrap();
    assert_eq!(signature(&run).unwrap(), Signature::None);
    let theirs = theirs();
    sign(&run, &theirs).unwrap();
    sign(&run, &ours()).unwrap();
    let both = Signature::By(vec![theirs.public(), ours().public()]);
    assert_eq!(signature(&run).unwrap(), both);
    let lines = fs::read_to_string(&file).unwrap();
    assert!(lines.starts_with(&format!("not JSON\n{foreign}\n")));
    // The order means nothing, and neither do lines of which nobody knows the use.
    let mut lines: Vec<&str> = lines.lines().collect();
    lines.reverse();
    fs::write(&file, lines.join("\n")).unwrap();
    let both = Signature::By(vec![ours().public(), theirs.public()]);
    assert_eq!(signature(&run).unwrap(), both);
}

#[test]
fn the_signature_of_another_run_is_worth_nothing() {
    let (_first, passed) = run("cli-pass");
    let (_second, failed) = run("cli-fail");
    sign(&passed, &ours()).unwrap();
    fs::copy(passed.join(SIGNATURES), failed.join(SIGNATURES)).unwrap();
    let Signature::Invalid(why) = signature(&failed).unwrap() else {
        panic!("it counts");
    };
    assert!(why.starts_with("it belongs to another run"));
}

#[test]
fn keys_are_texts() {
    let key = ours();
    let text = key.public().to_string();
    assert_eq!(
        text,
        "argus-ed25519:_RckOFqgx1tk-3jNYC-h2ZH96_drE8WO1wLqyDXp9hg"
    );
    assert_eq!(text.parse(), Ok(key.public()));
    assert!(!format!("{key:?}").contains(key.secret().expose()));
    for wrong in [
        "",
        "argus-ed25519:",
        &text[14..],
        &text[..text.len() - 1],
        &format!("{text}="),
        &text.to_uppercase(),
    ] {
        assert!(wrong.parse::<PublicKey>().is_err(), "{wrong}");
    }
    for wrong in ["", "CQ", "no key"] {
        assert!(SigningKey::from_secret(&Secret::from(wrong.to_owned())).is_none());
    }
    let (one, other) = (theirs(), theirs());
    assert_ne!(one.public(), other.public());
    let kept = SigningKey::from_secret(one.secret()).unwrap();
    assert_eq!(kept.public(), one.public());
}
