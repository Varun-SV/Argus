"""Read-only knowledge projection using only isolated projects and local files."""
import json
import os

import pytest

from argus.adapters.base import Observation
from argus.config import ArgusConfig
from argus.gui import knowledge_tree
from argus.gui.app import ArgusAPI
from argus.knowledge.json_store import JsonKnowledgeStore

PRIVATE = "PRIVATE_CREDENTIAL"
GRAPH = {"nodes": {"first": {"window_title": "Editor", "visit_count": 3}}, "edges": []}


@pytest.fixture(autouse=True)
def offline(monkeypatch):
    def forbidden(*_args, **_kwargs):
        pytest.fail("Knowledge browsing must not resolve providers or initialize the store")

    monkeypatch.setattr(ArgusAPI, "_config", forbidden)
    monkeypatch.setattr(ArgusConfig, "make_knowledge_store", forbidden)
    monkeypatch.setattr("argus.knowledge.create_knowledge_store", forbidden)
    monkeypatch.setattr("requests.Session.send", forbidden)


def project(tmp_path, **settings):
    root = tmp_path / ".argus"
    root.mkdir()
    (root / "config.yaml").write_text(json.dumps({"provider": "chatgpt", "knowledge": settings}))
    return ArgusAPI(tmp_path), root / "knowledge"


def graph(folder, data=GRAPH, name="app"):
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / f"{name}.graph.json"
    path.write_text(json.dumps(data))
    return path


def test_real_records_are_linked_stable_and_private(tmp_path):
    api, folder = project(tmp_path, type="semantic")
    store = JsonKnowledgeStore(folder)
    target = "notepad.exe"
    first = Observation("Untitled - Notepad", url="https://example.org/" + PRIVATE)
    second = Observation("Save as", screenshot_png=PRIVATE.encode())
    start = store.record_state(first, target, PRIVATE, 0)
    end = store.record_state(second, target, PRIVATE, 1)
    store.record_state(second, target, "another", 0)
    store.record_transition(start, {"action": "click", "element_id": 3}, end, target, PRIVATE)
    store.record_transition(end, {"action": "type", "text": PRIVATE}, end, target, PRIVATE, False)
    store.record_finding("Missing file extension", "high", end, [], target, PRIVATE,
                         expected=PRIVATE, actual=PRIVATE, detail=PRIVATE)
    store.close()
    before = {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in folder.iterdir()}
    result = api.knowledge_tree(target)
    assert result == api.knowledge_tree(result["target"]) == api.knowledge_tree()
    assert result["ok"] and result["status"] == "ready" and not result["truncated"]
    assert result["target"] == "notepad-exe" and result["targets"] == ["notepad-exe"]
    assert result["counts"] == {"states": 2, "transitions": 2, "findings": 1, "sessions": 2}
    assert result["states"][0]["title"] == first.window_title
    saved = result["states"][1]
    assert saved["visits"] == 2 and saved["bug_found"] and saved["id"] == end
    assert saved["first_seen"] <= saved["last_seen"]
    action, typed = result["transitions"]
    assert (action["source"], action["target"], action["success"]) == (start, end, True)
    assert action["actions"] == ["Click element 3"]
    assert typed["source"] == typed["target"] == end and typed["success"] is False
    assert typed["actions"] == ["Type text"]
    finding, = result["findings"]
    assert finding["state_id"] == end and finding["title"] == "Missing file extension"
    assert finding["timestamp"] > 0 and finding["severity"] == "high"
    assert PRIVATE not in json.dumps(result)
    assert before == {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in folder.iterdir()}


@pytest.mark.parametrize("edge_key", ["links", "edges"])
def test_vector_graph_needs_no_vector_backend(tmp_path, edge_key):
    api, folder = project(tmp_path, type="external", vector_url="https://invalid/" + PRIVATE)
    graph(folder, {
        "nodes": [{"id": "a", "window_title": "Welcome", "visit_count": 1},
                  {"id": "b", "window_title": "Account", "bug_found": True}],
        edge_key: [{"source": "a", "target": "b", "count": 2, "success": True,
                    "actions": ["key ctrl+s", "type " + PRIVATE]},
                   {"source": "b", "target": "b", "count": 1, "actions": ["menu " + PRIVATE],
                    "success": False}],
    })
    result = api.knowledge_tree()
    assert result["ok"] and result["status"] == "ready" and "Vector" in result["message"]
    assert result["counts"] == {"states": 2, "transitions": 2, "findings": 0, "sessions": None}
    first, second = result["states"]
    assert second["bug_found"] and second["visits"] is None and second["last_seen"] is None
    grouped, single = result["transitions"]
    assert grouped["source"] == first["id"] and grouped["target"] == second["id"]
    assert grouped["actions"] == ["Press Ctrl+S", "Type text"]
    assert grouped["count"] == 2 and grouped["success"] is None and single["success"] is False
    assert PRIVATE not in json.dumps(result)


def test_project_target_selection_and_fallback(tmp_path):
    api, folder = project(tmp_path, type="docker")
    graph(folder, name="aaa")
    graph(folder, name="notepad-exe")
    api._last_target = "notepad.exe"
    result = api.knowledge_tree()
    assert "fallback" in result["backend"]
    assert result["targets"] == ["aaa", "notepad-exe"] and result["target"] == "notepad-exe"
    assert api.knowledge_tree("aaa")["target"] == "aaa"
    assert api.knowledge_tree("unseen")["status"] == "empty"
    assert not api.knowledge_tree([])["ok"]


def test_simple_website_key_is_recognizable_and_selectable(tmp_path):
    api, folder = project(tmp_path)
    graph(folder, name="https-example-org")
    graph(folder, name="https-api-key")
    result = api.knowledge_tree("https://example.org")
    assert result["target"] == "https-example-org"
    assert "https-api-key" not in result["targets"]
    assert result == api.knowledge_tree(result["target"])


def test_sensitive_labels_and_target_are_not_echoed(tmp_path):
    api, folder = project(tmp_path)
    url = "https://example.org/?token=PRIVATE"
    slug = knowledge_tree.target_key(url)
    graph(folder, {"nodes": {PRIVATE: {"window_title": "API key = " + PRIVATE, "desc": PRIVATE}},
                   "edges": [[PRIVATE, PRIVATE, "key " + PRIVATE]]}, slug)
    (folder / (slug + ".bugs.ndjson")).write_text(json.dumps({
        "bug_id": PRIVATE, "state_id": PRIVATE, "title": "password: " + PRIVATE,
        "severity": PRIVATE, "detail": PRIVATE, "embedding": [PRIVATE]}))
    result = api.knowledge_tree(url)
    assert result["target"] in result["targets"]
    assert result == api.knowledge_tree(result["target"])
    assert result["counts"]["findings"] == 1
    assert "private" not in json.dumps(result).lower() and slug not in json.dumps(result)


@pytest.mark.parametrize("phase", ["missing", "disabled", "active", "reserved", "closing", "launcher", "no_graph"])
def test_empty_and_unavailable_never_create_files(tmp_path, phase):
    api = ArgusAPI(tmp_path, project_required=phase == "launcher")
    if phase in {"disabled", "no_graph"}:
        api, _ = project(tmp_path, enabled=phase == "no_graph")
    elif phase == "active":
        api._active_ks = object()
    elif phase == "reserved":
        assert api._begin_job({"id": "pending", "running": True}) is None
    elif phase == "closing":
        api._closing = True
    before = list(tmp_path.rglob("*"))
    result = api.knowledge_tree()
    expected = "empty" if phase in {"missing", "no_graph"} else "unavailable"
    assert result["status"] == expected and result["message"] and not result["states"]
    assert list(tmp_path.rglob("*")) == before


@pytest.mark.parametrize("custom", ["relative", "absolute"])
def test_configured_directory(tmp_path, custom):
    folder = tmp_path / "graphs"
    path = folder.name if custom == "relative" else str(folder)
    api, _ = project(tmp_path, persist_dir=path)
    graph(folder)
    assert api.knowledge_tree()["states"][0]["title"] == "Editor"
    assert not (tmp_path / ".argus" / "knowledge").exists()


@pytest.mark.parametrize("custom", ["../graphs", "//server/share", "\\\\server\\share"])
def test_disallowed_folders(tmp_path, custom):
    api, _ = project(tmp_path, persist_dir=custom)
    assert api.knowledge_tree()["status"] == "unavailable"


def test_hard_link_is_refused(tmp_path):
    api, folder = project(tmp_path)
    folder.mkdir()
    other = graph(tmp_path)
    os.link(other, folder / "alias.graph.json")
    result = api.knowledge_tree()
    assert result["status"] == "unavailable" and not result["states"]


def test_unsafe_target_does_not_hide_other_targets(tmp_path):
    api, folder = project(tmp_path)
    graph(folder)
    other = graph(tmp_path, name="other")
    os.link(other, folder / "other.states.ndjson")
    assert api.knowledge_tree("app")["status"] == "ready"
    assert api.knowledge_tree("other")["status"] == "unavailable"
    assert other.read_text() == json.dumps(GRAPH)


def test_invalid_config_and_malformed_numbers_do_not_leak_into_tree(tmp_path):
    api, folder = project(tmp_path)
    graph(folder, {"nodes": {"one": {"first_seen": float("nan"), "visit_count": -1}}, "edges": []})
    state, = api.knowledge_tree()["states"]
    assert state["first_seen"] is None and state["visits"] is None
    (tmp_path / ".argus" / "config.yaml").write_text("invalid: [" + PRIVATE)
    result = api.knowledge_tree()
    assert not result["ok"] and PRIVATE not in json.dumps(result)


def test_orphaned_findings_are_never_attached_to_unrelated_states(tmp_path):
    api, folder = project(tmp_path)
    graph(folder)
    (folder / "app.bugs.ndjson").write_text(json.dumps({"state_id": "unknown", "title": "Missing menu"}))
    result = api.knowledge_tree()
    assert result["status"] == "partial" and "matching state" in result["message"]
    assert not result["states"][0]["bug_found"] and not result["findings"][0]["state_id"]


def test_broken_graph_falls_back_to_saved_observations(tmp_path):
    api, folder = project(tmp_path)
    path = graph(folder)
    path.write_bytes(b"{" + PRIVATE.encode())
    assert api.knowledge_tree()["status"] == "unavailable"
    (folder / "app.states.ndjson").write_text("\n".join([
        json.dumps({"state_id": "a", "window_title": "Home", "session_id": "one", "timestamp": 102}),
        PRIVATE,
        json.dumps({"state_id": "a", "window_title": "Home", "session_id": "two", "timestamp": 109}),
    ]))
    result = api.knowledge_tree()
    assert result["status"] == "partial" and result["message"]
    state, = result["states"]
    assert state["visits"] == 2 and state["first_seen"] == 102 and state["last_seen"] == 109
    assert PRIVATE not in json.dumps(result)


def test_caps_preserve_real_counts_and_valid_links(tmp_path, monkeypatch):
    api, folder = project(tmp_path)
    graph(folder, {"nodes": {"a": {}, "b": {}, "c": {}},
                   "edges": [["a", "b", "click 3"], ["a", "c", "click 2"], ["a", "b", "click 4"]]})
    monkeypatch.setattr(knowledge_tree, "_MAX_STATES", 2)
    monkeypatch.setattr(knowledge_tree, "_MAX_EDGES", 2)
    result = api.knowledge_tree()
    assert result["status"] == "truncated" and result["truncated"]
    assert len(result["states"]) == 2 and len(result["transitions"]) == 1
    assert result["transitions"][0]["target"] == result["states"][1]["id"]
    monkeypatch.setattr(knowledge_tree, "_MAX_GRAPH", 4)
    result = api.knowledge_tree()
    assert result["status"] == "truncated" and not result["states"]


def test_log_and_target_limits_are_visible(tmp_path, monkeypatch):
    api, folder = project(tmp_path)
    graph(folder)
    graph(folder, name="other")
    line = json.dumps({"state_id": "first", "session_id": "one"}) + "\n"
    (folder / "app.states.ndjson").write_bytes((line * 3).encode())
    monkeypatch.setattr(knowledge_tree, "_MAX_LOG", len(line))
    monkeypatch.setattr(knowledge_tree, "_MAX_TARGETS", 1)
    result = api.knowledge_tree()
    assert result["truncated"] and result["counts"]["sessions"] is None
    assert result["targets"] == ["app"]
    result = api.knowledge_tree("other")
    assert result["target"] == "other" and result["targets"] == ["other"] and result["truncated"]
