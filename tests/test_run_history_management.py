"""Run-history deletion tests use isolated temporary projects and actual ATES records."""
import json

import pytest

from argus.engine.results import RunResult
from argus.engine.roam import roam
from argus.engine.runner import run_test
from argus.engine.spec import parse_spec
from argus.gui import run_history
from argus.gui.app import ArgusAPI
from argus.tokens import Budget
from tests.conftest import FakeAdapter, FakeProvider


@pytest.fixture
def project(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    root = tmp_path / "work"
    root.mkdir()
    api = ArgusAPI(root)
    assert api.init_project()["ok"]
    return api, root


def scripted(root):
    spec = parse_spec("name: Demo\ntarget: {adapter: desktop-gui, launch: fake.exe}\n"
                      "steps:\n- assert: {process_running: true}\n", path=root / ".argus/demo.test.yaml")
    result = run_test(spec, FakeProvider([]), FakeAdapter(), project_dir=root)
    folder = result.save(root).parent
    return folder, result.ates_run_id


def session(root):
    folder = root / ".argus/roam/20261225-084540-1122aabb"
    result = roam("fake.exe", FakeProvider([]), FakeAdapter(), Budget(max_seconds=0), folder, project_dir=root)
    return folder, result.ates_run_id


def remove(api, key):
    preview = run_history.preview_run_history(api, key)
    assert preview["ok"], preview
    return run_history.delete_run_history(api, key, preview["snapshot"])


def test_individual_then_bulk_removal_preserves_project_assets(project):
    api, root = project
    run, run_key = scripted(root)
    folder, key = session(root)
    shot = folder / "shots/finding-01.png"
    shot.write_bytes(b"shot")
    preserved = [root / ".argus/roam/memory/fake.memory.json",
                 root / ".argus/knowledge/fake.graph.json", folder / "regression-01-sample.test.yaml",
                 root / ".argus/usage.json", root / ".argus/example.test.yaml"]
    for item in preserved:
        item.parent.mkdir(parents=True, exist_ok=True)
        item.write_text("keep", encoding="utf-8")
    runs = root / ".argus/runs"
    assert api.evidence(run_key)["verified"] and api.evidence(key)["verified"]
    assert len(api.recent_runs()) == 2
    identity = "history:" + run.name + ".json"
    result = remove(api, identity)
    assert result["ok"] and result["ids"] == [identity]
    assert result["evidence_keys"] == [run_key]
    assert not run.exists() and not (runs / run_key).exists()
    assert not api.run_details(identity)["ok"]
    assert api.evidence(key)["verified"]
    assert len(ArgusAPI(root).recent_runs()) == 1
    result = remove(api, "all")
    assert result["ok"] and result["deleted"] == 1
    assert result["reports"] == [folder.relative_to(root).as_posix() + "/report.md"]
    assert not (runs / key).exists() and not shot.exists()
    assert not (folder / "report.md").exists() and not (folder / "session.json").exists()
    assert not ArgusAPI(root).recent_runs()
    assert all(item.read_text(encoding="utf-8") == "keep" for item in preserved)
    assert (runs / ".ates-runtime-identity.key").exists() and (runs / ".storage-order").exists()


def test_legacy_roam_resolves_verified_evidence_from_saved_card(project):
    api, root = project
    folder, key = session(root)
    path = folder / "session.json"
    record = json.loads(path.read_text(encoding="utf-8"))
    del record["ates_run_id"], record["execution_status"]
    path.write_text(json.dumps(record), encoding="utf-8")
    report = folder.relative_to(root).as_posix() + "/report.md"
    api.save_conversations([{"id": "a", "msgs": [{"kind": "roam", "snap": {
        "report": report, "target": "fake.exe", "key": key}}]}])
    result = remove(api, "roam:" + folder.name)
    assert result["ok"] and result["evidence_keys"] == [key]
    assert not folder.exists() and not (root / ".argus/runs" / key).exists()


def test_bulk_is_not_limited_to_visible_rows_and_protects_active_or_retained(project):
    api, root = project
    runs = root / ".argus/runs"
    runs.mkdir(exist_ok=True)
    data = RunResult("Test", "a.test.yaml", "fake", "fake", status="pass").to_dict()
    for n in range(65):
        (runs / f"20261225-114440-{n}.json").write_text(json.dumps(data), encoding="utf-8")
    keep = []
    for name, extra in (("active", {"status": "running"}), ("retained", {"failure_capsule": {"capsule_id": "xyz"}}),
                        ("pending", {"failure_capsule_error": {"reason": "failed"}})):
        file = runs / f"20261225-114440-{name}.json"
        file.write_text(json.dumps({**data, **extra}), encoding="utf-8")
        keep.append(file)
    untouched = runs / "unrelated.json"
    untouched.write_text(json.dumps(data), encoding="utf-8")
    assert len(api.recent_runs(60)) == 60
    result = remove(api, "all")
    assert result["ok"] and result["deleted"] == 65 and result["skipped"] == 3
    assert all(p.exists() for p in keep) and untouched.exists()


def test_protects_shared_evidence_and_unlinked_bundles(project):
    api, root = project
    folder, key = scripted(root)
    unlinked, other = scripted(root)
    (unlinked.parent / (unlinked.name + ".json")).unlink()
    record = folder.parent / (folder.name + ".json")
    copy = folder.parent / "20261225-114440-copy.json"
    copy.write_bytes(record.read_bytes())
    result = remove(api, "history:" + copy.name)
    assert result["ok"] and result["shared"] == 1 and not result["evidence_keys"]
    assert record.exists() and api.evidence(key)["verified"]
    assert remove(api, "all")["ok"]
    assert not api.evidence(key)["ok"]
    assert api.evidence(other)["verified"]


def test_confirmation_is_scoped_single_use_and_cannot_erase_later_results(project):
    api, root = project
    item = RunResult("Demo", "a.test.yaml", "fake", "fake", status="pass")
    item.save(root)
    key = api.recent_runs()[0]["id"]
    assert not run_history.delete_run_history(api, "all")["ok"]
    for invalid in ("", "../runs", "history:../config.yaml", "roam:memory", "roam:../../runs", None):
        assert not run_history.preview_run_history(api, invalid)["ok"]
    token = run_history.preview_run_history(api)["snapshot"]
    assert not run_history.delete_run_history(ArgusAPI(root), "all", token)["ok"]
    assert not run_history.delete_run_history(api, key, token)["ok"]
    token = run_history.preview_run_history(api)["snapshot"]
    RunResult("Next", "b.test.yaml", "fake", "fake", status="pass").save(root)
    assert not run_history.delete_run_history(api, "all", token)["ok"]
    assert len(api.recent_runs()) == 2
    token = run_history.preview_run_history(api, key)["snapshot"]
    item.save(root).write_text("{}", encoding="utf-8")
    assert not run_history.delete_run_history(api, key, token)["ok"]
    assert len(api.recent_runs()) == 2
    api._jobs["busy"] = {"running": True}
    assert not run_history.preview_run_history(api)["ok"]
    api._jobs.clear()
    api._watch = {"running": True}
    assert not run_history.preview_run_history(api)["ok"]


def test_invalid_and_unsafe_members_are_never_removed(project):
    api, root = project
    folder, key = scripted(root)
    store = folder.parent / key
    identity = api.recent_runs()[0]["id"]
    token = run_history.preview_run_history(api, identity)["snapshot"]
    marker = store / "unexpected.txt"
    marker.write_text("mine", encoding="utf-8")
    assert not run_history.delete_run_history(api, identity, token)["ok"]
    assert marker.exists() and api.evidence(key)["verified"]
    marker.unlink()
    (store / "evidence.jsonl").write_bytes(b"")
    assert not run_history.preview_run_history(api, identity)["ok"]
    assert folder.exists() and store.exists()
    (folder.parent / (folder.name + ".json")).write_text('{"ates_run_id":"../../oops"}')
    assert not run_history.preview_run_history(api, identity)["ok"]


def test_replaced_link_during_confirmation_is_refused(project):
    api, root = project
    folder, _ = session(root)
    token = run_history.preview_run_history(api)["snapshot"]
    report = folder / "report.md"
    external = root / "private.md"
    external.write_text("protected", encoding="utf-8")
    report.unlink()
    report.hardlink_to(external)
    assert not run_history.delete_run_history(api, "all", token)["ok"]
    assert external.read_text(encoding="utf-8") == "protected"
    assert (folder / "session.json").exists()


def test_locked_outputs_are_recoverable_after_failed_move(project, monkeypatch):
    api, root = project
    folder, key = scripted(root)
    real_rename = run_history._rename

    def locked(source, *args):
        if source.name == "report.md":
            raise PermissionError("in use")
        real_rename(source, *args)

    monkeypatch.setattr(run_history, "_rename", locked)
    result = remove(api, "all")
    assert not result["ok"] and not result["deleted"]
    assert api.recent_runs()[0]["evidence_key"] == key and api.evidence(key)["verified"]
    assert (folder / "report.md").exists()
    assert not list((root / ".argus").glob(".removing-*"))


def test_forged_legacy_card_cannot_delete_scripted_evidence(project):
    api, root = project
    scripted_folder, key = scripted(root)
    (scripted_folder.parent / (scripted_folder.name + ".json")).unlink()
    folder, _ = session(root)
    path = folder / "session.json"
    record = json.loads(path.read_text(encoding="utf-8"))
    record.pop("ates_run_id")
    path.write_text(json.dumps(record), encoding="utf-8")
    report = folder.relative_to(root).as_posix() + "/report.md"
    api.save_conversations([{"id": "a", "msgs": [{"kind": "roam", "snap": {
        "report": report, "target": "fake.exe", "key": key}}]}])
    assert not run_history.preview_run_history(api, "roam:" + folder.name)["ok"]
    assert api.evidence(key)["verified"] and path.exists()


def test_an_open_canonical_writer_prevents_removal(project):
    from argus.ates import RunId
    from argus.ates.store import AtesEventStore

    api, root = project
    folder, key = scripted(root)
    token = run_history.preview_run_history(api)["snapshot"]
    writer = AtesEventStore(root, RunId(key))
    try:
        assert not run_history.delete_run_history(api, "all", token)["ok"]
    finally:
        writer.close()
    assert folder.exists() and api.evidence(key)["verified"]
