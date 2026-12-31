"""Keep desktop snapshots and legacy Roam evidence links consistent with history."""
from __future__ import annotations

import json
from pathlib import Path

from argus._path_safety import is_redirected_path


def _mapping(value):
    return value if isinstance(value, dict) else {}


def saved_links(api, chats):
    """Legacy Roam used the chat card as its sole link to an evidence bundle."""
    for chat in chats:
        messages = _mapping(chat).get("msgs")
        if not isinstance(messages, list):
            continue
        for message in messages:
            if _mapping(message).get("kind") != "roam":
                continue
            snap = _mapping(message.get("snap"))
            if not all(isinstance(snap.get(k), str) for k in ("report", "target", "key")):
                continue
            report = snap["report"]
            parts = report.split("/")
            if len(parts) != 4 or parts[:2] != [".argus", "roam"] or parts[3] != "report.md":
                continue
            record = api._roam_result(parts[2])
            if record and not record.get("ates_run_id") and record["target"] == snap["target"]:
                yield parts[2], snap["key"]


def link_file(api) -> Path:
    from argus.gui.app import _conversation_path
    return _conversation_path(api._config(), identity=api._conversation_key()).with_name("legacy-roams.json")


def read_links(path):
    from argus.gui.app import _read_nofollow
    if is_redirected_path(path):
        raise OSError("Redirected history links")
    return _mapping(json.loads(_read_nofollow(path))) if path.is_file() else {}


def retain_links(api, chats):
    """Keep just session IDs and evidence IDs when a conversation is deleted."""
    from argus.gui.app import _write_atomic
    entries = dict(saved_links(api, chats))
    if entries:
        path = link_file(api)
        links = read_links(path)
        links.update(entries)
        _write_atomic(path, json.dumps(links).encode("utf-8"))


def _matches(item, keys, reports):
    return (any(isinstance(key, str) and key in keys for key in (
        item.get("key"), item.get("evidence_key"), item.get("ates_run_id"),
        _mapping(item.get("result")).get("ates_run_id"))) or
        isinstance(item.get("report"), str) and item["report"] in reports)


def _clear_jobs(api, keys, reports):
    for key, result in list(api._results.items()):
        if key in keys or _matches(result, keys, reports):
            keys.add(key)
            del api._results[key]
    if api._last_finished in keys:
        api._last_finished = None
    if api._last_failed in keys:
        api._last_failed = None
    for job_id, job in list(api._jobs.items()):
        if job.get("running"):
            continue
        if job.get("kind") == "run":
            runs = job.get("runs", [])
            kept = [run for run in runs if not _matches(run, keys, reports)]
            if len(kept) == len(runs):
                continue
            if kept:
                job.update(runs=kept, current=0, action="Finished")
        elif _matches(job, keys, reports):
            kept = []
            if api._last_target == job.get("target"):
                api._last_target = ""
                api._last_adapter = ""
        else:
            continue
        if api._active_job == job_id:
            api._active_job = None
            api._latest_screenshot = None
            api._latest_screenshot_ts = 0.0
        if not kept:
            for cache in (api._jobs, api._job_specs, api._job_trackers, api._job_vision):
                cache.pop(job_id, None)
            for order in (api._finished_jobs, api._watch_jobs):
                if job_id in order:
                    order.remove(job_id)


def prune(api, result):
    """Run after committed deletion, preserving messages independent of the results."""
    from argus.gui.app import _write_atomic
    keys = set(result["evidence_keys"])
    ids = set(result["ids"])
    reports = set(result["reports"])
    _clear_jobs(api, keys, reports)
    api._removed_evidence.update(keys)
    chats = api.load_conversations()
    changed = []
    for chat in chats:
        messages = _mapping(chat).get("msgs")
        if not isinstance(messages, list):
            continue
        removed = False
        for i, value in enumerate(messages):
            m = _mapping(value)
            kind = m.get("kind")
            if kind == "report" and isinstance(m.get("rows"), list):
                rows = [row for row in m["rows"] if isinstance(row, dict) and
                        row.get("id") not in result["ids"] and not _matches(row, keys, reports)]
                if len(rows) == len(m["rows"]):
                    continue
                if rows:
                    m.update(rows=rows)
                    removed = True
                    continue
            elif not ((kind in ("run", "roam") and _matches(_mapping(m.get("snap")), keys, reports))
                       or (kind == "evidence" and _mapping(m.get("e")).get("run_id") in result["evidence_keys"])
                       or m.get("resultKey") in result["evidence_keys"] or m.get("resultKey") in result["ids"]):
                continue
            messages[i] = {"id": m.get("id"), "role": "argus", "kind": "text",
                           "text": "This result was deleted from Run history."}
            removed = True
        if removed:
            chat["followups"] = []
            changed.append(chat)
    result["changed_chats"] = changed
    try:
        if changed and not api.save_conversations(chats)["ok"]:
            raise OSError("Could not save updated conversations.")
        if reports:
            path = link_file(api)
            links = read_links(path)
            kept = {k: v for k, v in links.items() if "roam:" + k not in ids}
            if len(kept) != len(links):
                _write_atomic(path, json.dumps(kept).encode("utf-8"))
    except (OSError, ValueError):
        result.update(ok=False, error="History was deleted but some chat references could not be updated.")
