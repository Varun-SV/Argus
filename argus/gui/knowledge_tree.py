"""A bounded, read-only projection of project knowledge for the desktop tree.

Both vector stores save NetworkX node-link graphs. JSON and semantic stores
write a mapping of nodes, edge tuples and separate observation/finding logs.
Never construct a store here. Even opening one can create files or start Docker.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
from contextlib import contextmanager
from io import BytesIO
from pathlib import Path

import yaml

from argus._path_safety import has_redirected_ancestor
from argus.ates.store import _PinnedDirectory
from argus.knowledge.fingerprint import target_key
from argus.knowledge.storage import _DirectoryFiles, _pin, _ProjectDirectories

_MAX_ENTRIES = 4096
_MAX_TARGETS = 128
_MAX_STATES = 300
_MAX_EDGES = 600
_MAX_FINDINGS = 200
_MAX_ACTIONS = 12
_MAX_GRAPH = 4 * 1024 * 1024
_MAX_LOG = 8 * 1024 * 1024
_MAX_ROWS = 20_000
_NAME = re.compile(r"([a-z0-9][a-z0-9-]{0,39})\.(?:graph\.json|states\.ndjson|bugs\.ndjson)")
_PRIVATE = re.compile(
    r"password|passphrase|passwd|secret|token|bearer|credential|authorization|cookie|"
    r"api[ _-]?key|private[ _-]?key|(?:^|\W)(?:sk-|gh[pousr]_|AKIA|eyJ)|"
    r"\b(?:https?|file|data|ftp)[:-]|[a-z0-9_+-]{24,}|\d{9,}|[\\/@?=#<>]|[\x00-\x1f\ud800-\udfff]",
    re.IGNORECASE,
)
_BAD_FILE = "Some saved knowledge could not be read safely. Check the memory folder and refresh."
_EMPTY = "No saved knowledge yet. Run a test or Roam with project memory enabled."


def _result(status, message="", **fields):
    result = {"ok": status != "unavailable", "status": status, "message": message,
              "backend": "Local snapshot", "target": "", "targets": [], "truncated": False,
              "states": [], "transitions": [], "findings": [],
              "counts": {"states": 0, "transitions": 0, "findings": 0, "sessions": None}, **fields}
    if not result["ok"]:
        result["error"] = message
    return result


def _alias(value):
    return hashlib.sha256(value.encode("utf-8", "surrogatepass")).hexdigest()[:16]


def _target_label(key):
    # Display short site keys verbatim. The slug loses punctuation, so it
    # cannot reliably reconstruct a URL. Longer URLs can include credentials.
    site = re.fullmatch(r"https?-((?:www-)?[a-z][a-z0-9]{1,19}-[a-z]{2,6})", key)
    if site and not _PRIVATE.search(site[1]):
        return key
    return "Target " + _alias(key)[:10] if _PRIVATE.search(key) else key


def _title(value, fallback):
    if not isinstance(value, str) or not value.strip() or len(value) > 256 or _PRIVATE.search(value):
        return fallback
    return " ".join(value.split())[:120]


def _action(label):
    # Stored labels can include text typed by a model, menu paths or arbitrary
    # clipboard contents. Project only the supported verbs and safe parameters.
    if not isinstance(label, str):
        return "Action"
    verb, _, arg = label[:96].lower().partition(" ")
    if verb == "click" and re.fullmatch(r"\d{1,6}", arg):
        return f"Click element {arg}"
    if verb == "click" and re.fullmatch(r"\(-?\d{1,6},-?\d{1,6}\)", arg):
        return f"Click {arg}"
    if verb == "scroll" and arg in {"up", "down", "left", "right"}:
        return f"Scroll {arg}"
    if verb == "key" and re.fullmatch(
            r"(?:(?:ctrl|shift|alt|win)\+){0,3}(?:enter|esc|escape|tab|space|backspace|delete|"
            r"home|end|up|down|left|right|f\d\d?)|(?:ctrl|alt|win)\+(?:shift\+)?[a-z]", arg):
        return f"Press {arg.title()}"
    return {"type": "Type text", "click": "Click", "menu": "Open menu", "key": "Press keys",
            "scroll": "Scroll", "wait": "Wait", "launch": "Launch", "close": "Close",
            "drag": "Drag", "navigate": "Navigate", "hover": "Hover",
            "double_click": "Double-click", "right_click": "Right-click"}.get(verb, "Action")


def _timestamp(value):
    return value if type(value) in (int, float) and 0 <= value < 253402300800 else None


def _number(value):
    return value if type(value) is int and 0 <= value < 2**53 else None


def _valid_id(value):
    return isinstance(value, str) and 0 < len(value) <= 128


def _read(files, name, limit):
    file = files / name
    if not file.exists():
        return None
    with file.open("rb") as stream:
        before = os.fstat(stream.fileno())
        data = stream.read(limit + 1)
        after = os.fstat(stream.fileno())
        if (before.st_mtime_ns, before.st_size) != (after.st_mtime_ns, after.st_size):
            raise ValueError("Knowledge changed during inspection")
    return data


@contextmanager
def _directory(path):
    if has_redirected_ancestor(path):
        raise ValueError("Redirected memory directory")
    before = path.lstat()
    pin = _pin(_PinnedDirectory(path))
    try:
        yield _DirectoryFiles(pin)
        if has_redirected_ancestor(path) or not os.path.samestat(before, path.lstat()):
            raise ValueError("Memory directory changed")
    finally:
        pin.close()


def _settings(project):
    # Limit the config read too, and do not resolve unrelated provider keys,
    # OAuth accounts or models just to determine where the graphs live.
    with _directory(project.argus_dir) as files:
        data = _read(files, "config.yaml", 256 * 1024)
    if data is not None and len(data) > 256 * 1024:
        raise ValueError("Oversized settings")
    raw = yaml.safe_load(data) if data else None
    settings = {} if raw is None else raw.get("knowledge") or {}
    if not isinstance(settings, dict):
        raise TypeError("Invalid memory settings")
    return settings


@contextmanager
def _storage(project, custom):
    if custom:
        if not isinstance(custom, str) or len(custom) > 4096 or custom.startswith(("\\\\", "//")):
            raise ValueError("Invalid memory path")
        path = Path(custom).expanduser()
        if path.drive.startswith("\\\\"):
            raise ValueError("Use local memory storage")
        if not path.is_absolute():
            if path.anchor or ".." in path.parts:
                raise ValueError("Memory path leaves project")
            path = project.project_dir / path
        if has_redirected_ancestor(path):
            raise ValueError("Redirected memory folder")
        if not path.exists():
            yield None
            return
        with _directory(path) as files:
            yield files
        return
    path = project.argus_dir / "knowledge"
    if has_redirected_ancestor(path):
        raise ValueError("Redirected memory folder")
    if not path.exists():
        yield None
        return
    dirs = _ProjectDirectories(project.project_dir, create=False)
    try:
        dirs.assert_authoritative()
        yield _DirectoryFiles(dirs.knowledge)
        dirs.assert_authoritative()
    finally:
        dirs.close()


def _targets(files):
    keys = set()
    pin = files.pin
    truncated = False
    with os.scandir(pin.path if os.name == "nt" else pin._fd) as entries:
        for index, entry in enumerate(entries):
            if index >= _MAX_ENTRIES:
                truncated = True
                break
            match = _NAME.fullmatch(entry.name)
            if match:
                keys.add(match[1])
    labels = {_target_label(key): key for key in sorted(keys)}
    return labels, truncated or len(labels) > _MAX_TARGETS


class _Tree:
    def __init__(self, truncated):
        self.states = {}
        self.transitions = []
        self.findings = []
        self.sessions = None
        self.truncated = truncated
        self.partial = False
        self.network_graph = False
        self.has_graph = False

    def _state(self, sid, item):
        if not _valid_id(sid) or not isinstance(item, dict) or sid in self.states:
            self.partial = True
            return
        if len(self.states) >= _MAX_STATES:
            self.truncated = True
            return
        self.states[sid] = {
            "id": sid if re.fullmatch("[0-9a-f]{16}", sid) else "s-" + _alias(sid),
            "title": _title(item.get("window_title"), f"State {len(self.states) + 1}"),
            "visits": _number(item.get("visit_count")),
            "first_seen": _timestamp(item.get("first_seen")),
            "last_seen": _timestamp(item.get("last_seen")),
            "bug_found": item.get("bug_found") is True,
        }

    def _edge(self, edge, index):
        if isinstance(edge, list) and len(edge) in (3, 4):
            start, end, label = edge[:3]
            actions, count = [label], 1
            success = edge[3] if len(edge) > 3 else None
        elif isinstance(edge, dict):
            start, end = edge.get("source"), edge.get("target")
            actions = edge.get("actions", [])
            if not isinstance(actions, list):
                self.partial = True
                return
            count = _number(edge.get("count")) or len(actions) or 1
            # NetworkX records only the first success flag for grouped edges.
            success = edge.get("success") if count == 1 and len(actions) <= 1 else None
        else:
            self.partial = True
            return
        if not (_valid_id(start) and _valid_id(end) and start in self.states and end in self.states):
            self.partial = True
            return
        if len(actions) > _MAX_ACTIONS:
            self.truncated = True
        source, target = self.states[start]["id"], self.states[end]["id"]
        # The JSON ledger is append-only. NetworkX emits one edge per pair
        # and may change its order as the graph grows.
        identity = f"{source}-{target}" if self.network_graph else str(index)
        self.transitions.append({
            "id": f"edge-{identity}", "source": source, "target": target,
            "actions": [_action(action) for action in actions[:_MAX_ACTIONS]] or ["Action"],
            "count": count, "success": success if isinstance(success, bool) else None,
        })

    def graph(self, data):
        if data is None:
            return
        if len(data) > _MAX_GRAPH:
            self.truncated = True
            return
        try:
            graph = json.loads(data)
            nodes = graph["nodes"]
            edges = graph.get("edges", graph.get("links"))
            if not isinstance(nodes, (list, dict)) or not isinstance(edges, list):
                raise TypeError
        except (ValueError, KeyError, TypeError, RecursionError):
            self.partial = True
            return
        self.has_graph = True
        self.network_graph = isinstance(nodes, list)
        if self.network_graph:
            for node in nodes[:_MAX_STATES]:
                self._state(node.get("id") if isinstance(node, dict) else None, node)
        else:
            for sid, item in nodes.items():
                if len(self.states) >= _MAX_STATES:
                    break
                self._state(sid, item)
        for index, edge in enumerate(edges[:_MAX_EDGES]):
            self._edge(edge, index)
        if len(nodes) > _MAX_STATES or len(edges) > _MAX_EDGES:
            self.truncated = True

    def _rows(self, data, limit):
        oversized = len(data) > _MAX_LOG
        self.truncated |= oversized
        for index, line in enumerate(BytesIO(data)):
            if index >= limit:
                self.truncated = True
                return
            if oversized and not line.endswith(b"\n"):
                return
            if not line.strip():
                continue
            try:
                if len(line) > 256 * 1024:
                    raise ValueError
                row = json.loads(line)
                if not isinstance(row, dict):
                    raise TypeError
            except (ValueError, TypeError, RecursionError):
                self.partial = True
                continue
            yield index, row

    def observations(self, data):
        if data is None:
            return
        seen = set()
        recover = not self.states
        complete = len(data) <= _MAX_LOG and data.count(b"\n") < _MAX_ROWS
        for _, row in self._rows(data, _MAX_ROWS):
            session = row.get("session_id")
            if _valid_id(session):
                seen.add(session)
            else:
                complete = False
            if not recover:
                continue
            # A crash can leave observations without a finalized graph.
            sid = row.get("state_id")
            if not _valid_id(sid):
                self.partial = True
                continue
            if sid not in self.states:
                self._state(sid, {"window_title": row.get("window_title"), "visit_count": 0})
                self.has_graph = False
            state = self.states.get(sid)
            if state:
                state["visits"] += 1
                stamp = _timestamp(row.get("timestamp"))
                if stamp is not None:
                    for field, choose in (("first_seen", min), ("last_seen", max)):
                        current = state[field]
                        state[field] = stamp if current is None else choose(current, stamp)
        if complete and not self.partial:
            self.sessions = len(seen)

    def bugs(self, data):
        if data is None:
            return
        for index, row in self._rows(data, _MAX_FINDINGS):
            sid = row.get("state_id")
            if not (_valid_id(sid) or _valid_id(row.get("bug_id"))) or not isinstance(row.get("title"), str):
                self.partial = True
                continue
            state = self.states.get(sid) if _valid_id(sid) else None
            if state:
                state["bug_found"] = True
            else:
                self.partial = True
            level = row.get("severity")
            self.findings.append({
                "id": f"finding-{index}", "state_id": state["id"] if state else "",
                "title": _title(row["title"], f"Finding {index + 1}"),
                "severity": level if level in ("critical", "high", "medium", "low", "info") else "unknown",
                "timestamp": _timestamp(row.get("timestamp")),
            })

    def result(self, kind, selected, targets):
        notes = []
        if self.network_graph:
            backend = "Saved state graph"
            notes.append("Only saved graph data is shown. Vector storage was not opened.")
        elif self.has_graph:
            backend = "Local JSON graph"
            if kind in ("docker", "external", "qdrant", "local"):
                backend += " · JSON fallback"
        else:
            backend = "Local records"
            notes.append("The state graph is unavailable. Showing saved records only.")
        if self.truncated:
            notes.append("This view reached its size limit. Counts include only the records shown.")
            status = "truncated"
        elif not self.states and not self.findings:
            if self.partial or not self.has_graph:
                return _result("unavailable", _BAD_FILE, target=selected, targets=targets)
            return _result("empty", _EMPTY, target=selected, targets=targets, backend=backend)
        elif self.partial or not self.has_graph:
            status = "partial"
        else:
            status = "ready"
        if any(not row["state_id"] for row in self.findings):
            notes.append("Some findings have no matching state in this view.")
        elif self.partial:
            notes.append("Some incomplete or invalid records were skipped.")
        counts = {"states": len(self.states), "transitions": len(self.transitions),
                  "findings": len(self.findings), "sessions": self.sessions}
        return _result(status, " ".join(notes), target=selected, targets=targets, backend=backend,
                       states=list(self.states.values()), transitions=self.transitions, findings=self.findings,
                       counts=counts, truncated=self.truncated)


def snapshot(api, target=""):
    """Read only the chosen target. The caller holds the window's job lock."""
    if not isinstance(target, str) or len(target) > 4096:
        return _result("unavailable", "Choose a saved target.")
    if api._project_required:
        return _result("unavailable", "Open a project to see its knowledge.")
    job = api._jobs.get(api._active_job)
    if api._closing or api._active_ks is not None or (job and job["running"]):
        return _result("unavailable", "Wait for the current run to finish, then refresh the saved graph.")
    selected, targets = "", []
    try:
        project = api._settings_project()
        if has_redirected_ancestor(project.argus_dir):
            raise ValueError("Redirected project data")
        if not project.argus_dir.exists():
            return _result("empty", _EMPTY)
        settings = _settings(project)
        if not settings.get("enabled", True):
            return _result("unavailable", "Project memory is disabled. Enable it in Settings to view knowledge.")
        with _storage(project, settings.get("persist_dir")) as files:
            if files is None:
                return _result("empty", _EMPTY)
            labels, truncated = _targets(files)
            targets = list(labels)[:_MAX_TARGETS]
            if not targets:
                if truncated:
                    return _result("truncated", "The folder scan reached its size limit.", truncated=True)
                return _result("empty", _EMPTY)
            value = target.strip()
            if value:
                selected = value if value in labels else _target_label(target_key(value))
                if selected not in labels:
                    if truncated:
                        return _result("truncated", "The target was not found in the limited folder scan.",
                                       targets=targets, truncated=True)
                    return _result("empty", "No saved knowledge for this target.", targets=targets)
            else:
                recent = _target_label(target_key(api._last_target)) if api._last_target else ""
                selected = recent if recent in labels else targets[0]
            if selected not in targets:
                targets[-1] = selected
            key = labels[selected]
            tree = _Tree(truncated)
            tree.graph(_read(files, key + ".graph.json", _MAX_GRAPH))
            if not tree.network_graph:
                tree.observations(_read(files, key + ".states.ndjson", _MAX_LOG))
                tree.bugs(_read(files, key + ".bugs.ndjson", _MAX_LOG))
            return tree.result(settings.get("type"), selected, targets)
    except (ValueError, RuntimeError, OSError, TypeError, AttributeError, yaml.YAMLError):
        return _result("unavailable", _BAD_FILE, target=selected, targets=targets)
