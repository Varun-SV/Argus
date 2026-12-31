"""Plan and remove finished desktop history, reports and verified run evidence.

The webview can select an opaque row ID. Only names discovered in the open
project can become deletion targets. Never take a filesystem path from a
result, a model output, or a conversation.
"""
from __future__ import annotations

import json
import os
import re
import stat
import uuid
from contextlib import ExitStack, closing, contextmanager, suppress
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path

from argus._path_safety import has_redirected_ancestor, is_redirected_stat
from argus.ates import FinalizationError, RunId, verify_finalized_run
from argus.ates.store import AtesStoreError, _PinnedDirectory, _run_directory_key
from argus.engine.results import valid_run_history

_SESSION = re.compile(r"[0-9]{8}-[0-9]{6}(?:-[a-f0-9]{8})?")
_INDEX = re.compile(r"[0-9]{8}-[0-9]{6}-[^/\\:]+\.json")
_EVIDENCE = {
    "run.json", "evidence.jsonl", "approvals.jsonl", "audit.jsonl",
    ".ates-writer.lock", ".ates-derived-state.lock",
    "manifests/manifest-0001.json", "manifests/package-manifest-0001.json",
    "reports/.ates-writer.lock", "reports/report-manifest-0001.json",
    "reports/report.md", "reports/report.html", "reports/report.json", "reports/junit.xml",
}
_INVALID = (OSError, ValueError, TypeError, KeyError, OverflowError, RecursionError,
            AtesStoreError, FinalizationError)


@dataclass
class _Plan:
    project: Path
    selection: str
    ids: list[str] = field(default_factory=list)
    reports: list[str] = field(default_factory=list)
    evidence_keys: list[str] = field(default_factory=list)
    evidence_count: int = 0
    skipped: int = 0
    shared: int = 0
    # Every move is either one named output file or one whole verified ATES store.
    moves: dict[Path, dict] = field(default_factory=dict)
    parents: dict[Path, tuple] = field(default_factory=dict)
    cleanup: set[Path] = field(default_factory=set)


def _stamp(path: Path, directory=False) -> tuple:
    info = path.lstat()
    valid = stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode) and info.st_nlink == 1
    if not valid or is_redirected_stat(info):
        raise ValueError("Untrusted history member")
    identity = (info.st_dev, info.st_ino, info.st_mode)
    return identity if directory else (*identity, info.st_size, info.st_mtime_ns)


def _tree(path: Path) -> dict:
    """Inventory a private evidence directory, rejecting redirects and special files."""
    items = {".": _stamp(path, True)}
    pending = [path]
    while pending:
        for entry in pending.pop().iterdir():
            rel = entry.relative_to(path).as_posix()
            if len(entry.relative_to(path).parts) > 32:
                raise ValueError("Unexpected history directory depth")
            folder = stat.S_ISDIR(entry.lstat().st_mode)
            items[rel] = _stamp(entry, folder)
            if folder:
                pending.append(entry)
    return items


def _read(path: Path) -> dict:
    from argus.gui.app import _read_nofollow

    state = _stamp(path)
    if state[3] > 32 * 1024 * 1024:
        raise ValueError("History record too large")
    data = json.loads(_read_nofollow(path))
    if not isinstance(data, dict) or _stamp(path) != state:
        raise ValueError("Invalid or changed history record")
    return data


def _evidence(path: Path, key: str, rows: list) -> dict:
    """Only a completed bundle tied to these sessions is eligible."""
    files = _tree(path)
    if not {"run.json", "evidence.jsonl", ".ates-writer.lock"} <= files.keys():
        raise ValueError("Incomplete evidence")
    if _read(path / "run.json").get("run_id") != key:
        raise ValueError("Evidence binding does not match")
    verified = verify_finalized_run(path)
    if str(verified.outcome.run_id) != key:
        raise ValueError("Unexpected evidence identity")
    artifacts = json.loads(verified.evidence_manifest_bytes)["artifacts"]
    allowed = _EVIDENCE | {artifact["path"] for artifact in artifacts}
    for rel, info in files.items():
        if stat.S_ISREG(info[2]) and rel not in allowed:
            raise ValueError("Unexpected file in evidence directory")
    with (path / "evidence.jsonl").open("rb") as stream:
        run = json.loads(stream.readline())["payload"]["run"]
    start = datetime.fromisoformat(run["started_at"].replace("Z", "+00:00")).timestamp()
    for identity, item in rows:
        roam = identity.startswith("roam:")
        if run["execution_kind"] != ("roam" if roam else "scripted"):
            raise ValueError("Evidence belongs to a different kind of run")
        # Legacy cards are hints only. The session must also lie in the
        # verified execution interval, even when a chat supplies the key.
        if roam and not (start - .01 <= item["started_at"] <= verified.outcome.finalized_at.timestamp() + .01):
            raise ValueError("This Roam session does not match the evidence")
        # The scripted runner allocates the result before it opens ATES.
        if not roam and not (item["started_at"] - .01 <= start <= item["started_at"] + item["duration_s"] + 5):
            raise ValueError("This scripted run does not match the evidence")
    return files


def _outputs(folder: Path, index: Path, item: dict, roam: bool) -> tuple[dict, set]:
    """Leave regression test YAML, user files and project memory alone."""
    files = {index: {".": _stamp(index)}}
    cleanup = set()
    if folder.exists() or folder.is_symlink():
        _stamp(folder, True)
        cleanup.add(folder)
        if not roam:
            result = folder / "result.json"
            if _read(result) != {k: v for k, v in item.items() if k != "ates_run_id"}:
                raise ValueError("Mismatched result directory")
            files[result] = {".": _stamp(result)}
        report = folder / "report.md"
        if report.exists() or report.is_symlink():
            files[report] = {".": _stamp(report)}
        shots = folder / "shots"
        if shots.exists() or shots.is_symlink():
            _stamp(shots, True)
            cleanup.add(shots)
            for shot in shots.iterdir():
                if re.fullmatch(r"(?:finding|step)-[0-9]+\.png", shot.name):
                    files[shot] = {".": _stamp(shot)}
    return files, cleanup


def _plan(api, history_id: str) -> _Plan:
    from argus.gui.app import _argus_subdir

    if not isinstance(history_id, str) or not history_id:
        raise ValueError("Select a history entry")
    cfg = api._config()
    project = Path(cfg.project_dir).resolve(strict=True)
    runs = _argus_subdir(cfg, "runs", create=False)
    roam = _argus_subdir(cfg, "roam", create=False)
    plan = _Plan(project, history_id)
    candidates = {}
    references = {}
    legacy = None
    for root, prefix in ((runs, "history:"), (roam, "roam:")):
        if not root.exists():
            continue
        _stamp(root, True)
        for entry in sorted(root.iterdir()):
            session = root == roam
            if not (_SESSION.fullmatch(entry.name) if session else entry.suffix.lower() == ".json"):
                continue
            identity = prefix + entry.name
            # An unfamiliar index name may still reference shared evidence.
            # Only Argus-generated timestamped names authorize removal.
            selected = history_id in ("all", identity) and (session or bool(_INDEX.fullmatch(entry.name)))
            try:
                if session:
                    _stamp(entry, True)
                    index = entry / "session.json"
                    folder = entry
                    if not index.exists() and not index.is_symlink():
                        continue  # A saved regression test can outlive its session.
                else:
                    index = entry
                    folder = entry.with_suffix("")
                item = _read(index)
                key = item.get("ates_run_id")
                report = f".argus/roam/{entry.name}/report.md" if session else ""
                if session and not key:
                    if legacy is None:
                        legacy = api._legacy_roam_keys()
                    key = legacy.get((report, item.get("target")))
                if key:
                    key = str(RunId(key))
                    references.setdefault(key, set()).add(identity)
                if not selected:
                    continue
                if session:
                    if (api._roam_result(entry.name) is None or item.get("execution_status") not in
                            (None, "pass", "fail", "error", "cancelled", "outcome_unknown")):
                        raise ValueError("Incomplete Roam session")
                elif not valid_run_history(item) or item["status"] == "running":
                    raise ValueError("Incomplete run")
                if item.get("failure_capsule") or item.get("failure_capsule_error"):
                    raise ValueError("Retained Capsule")
                files, cleanup = _outputs(folder, index, item, session)
                candidates[identity] = (item, key, report, files, cleanup)
            except _INVALID:
                if selected:
                    plan.skipped += 1

    for key, owners in references.items():
        selected = owners.intersection(candidates)
        if not selected:
            continue
        if owners - selected:
            plan.shared += 1
            continue
        store = runs / _run_directory_key(RunId(key))
        try:
            if store.exists() or store.is_symlink():
                plan.moves[store] = _evidence(store, key, [(i, candidates[i][0]) for i in selected])
                plan.evidence_count += 1
            plan.evidence_keys.append(key)
        except _INVALID:
            for identity in selected:
                del candidates[identity]
                plan.skipped += 1

    for identity, (_, _, report, files, cleanup) in candidates.items():
        plan.ids.append(identity)
        if report:
            plan.reports.append(report)
        plan.moves.update(files)
        plan.cleanup.update(cleanup)
    for source in plan.moves:
        source.relative_to(project / ".argus")
        for parent in source.parents:
            if parent in plan.parents:
                break
            plan.parents[parent] = _stamp(parent, True)
            if parent == project:
                break
    return plan


def _busy(api):
    return (api._closing or api._inspecting_capsule or (api._watch or {}).get("running")
            or any(job.get("running") for job in api._jobs.values()))


def preview_run_history(api, history_id: str = "all") -> dict:
    """Issue a single-use, project-window-local token for this exact selection."""
    with api._lock:
        api._history_preview = None
        if _busy(api):
            return {"ok": False, "error": "Finish the current run and stop Watch before deleting history."}
        try:
            plan = _plan(api, history_id)
        except _INVALID:
            return {"ok": False, "error": "Could not check this project's history safely."}
        if not plan.ids:
            return {"ok": False, "count": 0, "skipped": plan.skipped,
                    "error": "No removable history found. Active, retained or unverifiable results are protected."}
        token = uuid.uuid4().hex
        api._history_preview = (token, plan)
        return {"ok": True, "snapshot": token, "count": len(plan.ids),
                "skipped": plan.skipped, "shared": plan.shared, "evidence_count": plan.evidence_count}


@contextmanager
def _pinned(plan, parent):
    """Hold each parent against namespace swaps during the mutation."""
    with ExitStack() as stack:
        previous = None
        directory = plan.project
        for name in ("", *parent.relative_to(plan.project).parts):
            directory = directory / name
            pinned = stack.enter_context(closing(_PinnedDirectory(directory)))
            if previous:
                previous.assert_child_identity(name, pinned, "history")
            if _stamp(directory, True) != plan.parents[directory]:
                raise OSError("History folder changed")
            previous = pinned
        yield pinned


def _rename(src: Path, parent, dst: Path, dest_parent):
    if os.name == "nt":
        os.rename(src, dst)
    else:
        os.rename(src.name, dst.name, src_dir_fd=parent._fd, dst_dir_fd=dest_parent._fd)


@contextmanager
def _staging_folder(staging):
    staging.mkdir(mode=0o700)
    try:
        yield
    finally:
        # Never delete the contents of a failed rollback.
        with suppress(OSError):
            staging.rmdir()


def _commit(plan):
    """Detach the reviewed files first. Roll back if any move fails, including a busy writer."""
    root = plan.project / ".argus"
    staging = root / (".removing-" + uuid.uuid4().hex)
    moved = {}
    with _pinned(plan, root), _staging_folder(staging):
        with closing(_PinnedDirectory(staging)) as dest:
            try:
                for source, files in plan.moves.items():
                    target = staging / str(len(moved))
                    with _pinned(plan, source.parent) as parent:
                        directory = stat.S_ISDIR(files["."][2])
                        if _stamp(source, directory) != files["."]:
                            raise OSError("History entry changed")
                        with ExitStack() as locks:
                            if directory and os.name != "nt":
                                import fcntl
                                store = locks.enter_context(closing(_PinnedDirectory(source)))
                                fcntl.flock(store._fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                            _rename(source, parent, target, dest)
                        moved[source] = target
                        if (_tree(target) if directory else {".": _stamp(target)}) != files:
                            raise OSError("History changed during removal")
            except (OSError, ValueError, AtesStoreError):
                for source, target in reversed(moved.items()):
                    with _pinned(plan, source.parent) as parent:
                        if not source.exists() and not source.is_symlink():
                            _rename(target, dest, source, parent)
                raise
        try:
            # No recursive erase. Remove only the exact reviewed members.
            for source, target in moved.items():
                files = plan.moves[source]
                for rel in sorted(files, key=lambda s: len(Path(s).parts), reverse=True):
                    member = target / rel
                    directory = stat.S_ISDIR(files[rel][2])
                    if has_redirected_ancestor(member) or _stamp(member, directory) != files[rel]:
                        raise OSError("Unexpected history file")
                    if directory:
                        member.rmdir()
                    else:
                        member.unlink()
            for directory in sorted(plan.cleanup, key=lambda p: len(p.parts), reverse=True):
                if not has_redirected_ancestor(directory) and not any(directory.iterdir()):
                    directory.rmdir()
        except (OSError, ValueError):
            return False
    return True


def delete_run_history(api, history_id: str = "", snapshot: str = "") -> dict:
    """Remove only a selection reviewed by the same project window."""
    with api._lock:
        prior = getattr(api, "_history_preview", None)
        api._history_preview = None
        stale = {"ok": False, "deleted": 0, "error": "Run history changed. Refresh and confirm again."}
        if (not prior or prior[0] != snapshot or prior[1].selection != history_id or _busy(api)):
            return stale
        try:
            plan = _plan(api, history_id)
            if plan != prior[1]:
                return stale
            cleaned = _commit(plan)
        except _INVALID:
            return {"ok": False, "deleted": 0,
                    "error": "Could not remove this history safely. Close open reports and refresh."}
        result = {"ok": cleaned, "deleted": len(plan.ids), "skipped": plan.skipped,
                  "shared": plan.shared, "ids": plan.ids, "evidence_keys": plan.evidence_keys,
                  "reports": plan.reports}
        if not cleaned:
            result["error"] = "History was removed, but some stored files could not be erased."
        return result
