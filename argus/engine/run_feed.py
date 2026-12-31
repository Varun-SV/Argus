"""What a test run tells the Fleet Node Agent on the same PC.

A run never talks to the network. When this PC has joined a Fleet, every run
leaves a private entry in the per-user feed directory: which evidence stream to
follow, a lock that lives as long as the run, and its outcome. The Node Agent
(:mod:`argus.fleet.node_agent`) reads the feed and does the sending.

Canonical evidence stays in the ATES store and stays redacted. The readable
extras (step text, target, finding titles, error text, pictures of the app
under test) are written here only when this PC shares details, and they never
flow back into evidence.

Nothing here may change how a run behaves: any failure switches the feed off
for that run.
"""
from __future__ import annotations

import hashlib
import io
import logging
import os
import shutil
import time
from contextlib import contextmanager
from contextvars import ContextVar
from functools import wraps
from pathlib import Path
from typing import Iterator, Mapping, Optional, Sequence

from argus.local_state import FileLease, clean_text, fleet_root, private_dir, read_json, write_bytes, write_json

RUN_FEED_VERSION = "argus-run-feed-v1"
FRAME_INTERVAL_S = 1.0
FRAME_MAX_SIZE = (1280, 960)
FRAME_MAX_BYTES = 512 * 1024
MAX_STEPS = 2000
MAX_FINDINGS = 500
_KEEP_ENTRIES = 200
_KEEP_SECONDS = 14 * 24 * 3600

log = logging.getLogger(__name__)
_current: ContextVar[Optional["RunFeed"]] = ContextVar("argus_run_feed", default=None)


def feed_dir() -> Path:
    return fleet_root() / "node" / "feed"


def sharing_file() -> Path:
    return fleet_root() / "node" / "sharing.json"


def shares_details() -> bool:
    return (read_json(sharing_file()) or {}).get("details") is True


def screen_is_shareable(adapter_type: str, environment_type: str) -> bool:
    """Whether a run's screenshots show only the app under test.

    A Capsule shows its guest and the browser adapter shows its own page. A
    desktop test running directly on this PC would show the PC's own desktop,
    which Fleet never sends.
    """
    return environment_type == "capsule" or adapter_type == "browser"


def _never_break_a_run(method):
    @wraps(method)
    def guarded(self, *args, **kwargs):
        if self._off:
            return None
        try:
            return method(self, *args, **kwargs)
        except Exception as exc:  # noqa: BLE001 - monitoring must not fail a test run
            log.debug("run feed switched off: %s: %s", type(exc).__name__, exc)
            self._off = True
            return None
    return guarded


class RunFeed:
    """One run's entry. Every method is safe to call when no Fleet is joined."""

    def __init__(self) -> None:
        self._off = False
        self._dir: Optional[Path] = None
        self._lease: Optional[FileLease] = None
        self._details: Optional[dict] = None
        self._frames = False
        self._last_frame = float("-inf")

    @_never_break_a_run
    def start(self, *, run_id: str, evidence_path: Path, kind: str, name: str,
              adapter_type: str, environment_type: str, target: str = "",
              steps: Sequence[str] = ()) -> None:
        root = feed_dir()
        if self._dir is not None:
            return
        if not root.is_dir():
            self._off = True  # This PC hasn't joined a Fleet.
            return
        _forget_old_entries(root)
        entry = private_dir(root / run_id)
        self._lease = FileLease(entry / "alive.lock")
        self._dir = entry
        if shares_details():
            self._details = {
                "target": clean_text(target, 300),
                "steps": [clean_text(text, 500) for text in steps[:MAX_STEPS]],
                "findings": {}, "notes": {}, "error": "",
            }
            self._frames = screen_is_shareable(adapter_type, environment_type)
            write_json(entry / "details.json", self._details)
        write_json(entry / "run.json", {
            "feed_version": RUN_FEED_VERSION, "run_id": run_id,
            "evidence_path": str(evidence_path), "kind": kind,
            "name": clean_text(name, 200), "started_at": time.time(),
        })

    @_never_break_a_run
    def frame(self, screenshot_png: Optional[bytes], observation_id: str) -> None:
        if not self._frames or not screenshot_png:
            return
        now = time.monotonic()
        if now - self._last_frame < FRAME_INTERVAL_S:
            return
        self._last_frame = now
        if not shares_details():
            return  # Turned off while this run was going.
        jpeg = _shrink(screenshot_png)
        if jpeg is None:
            return
        write_bytes(self._dir / "frame.jpg", jpeg)
        write_json(self._dir / "frame.json", {
            "captured_at": time.time(), "observation_id": observation_id,
            "sha256": hashlib.sha256(jpeg).hexdigest(),
        })

    @_never_break_a_run
    def finding(self, finding_id: str, title: object, description: object) -> None:
        if self._details is None or len(self._details["findings"]) >= MAX_FINDINGS:
            return
        if isinstance(description, Mapping):
            description = " · ".join(
                label + str(description[key]) for key, label in
                (("expected", "Expected: "), ("actual", "Got: "), ("detail", "")) if description.get(key))
        self._details["findings"][finding_id] = {
            "title": clean_text(title, 300), "description": clean_text(description, 1000)}
        self._save_details()

    @_never_break_a_run
    def outcome(self, status: str, *, error: object = None, steps: Sequence = ()) -> None:
        """Record how the run ended, after its evidence was finalized."""
        if self._dir is None:
            return
        if self._details is not None:
            self._details["error"] = clean_text(error, 1000)
            for step in steps[:MAX_STEPS]:
                note = {key: clean_text(value, 500) for key in ("expected", "actual", "note")
                        if (value := getattr(step, key, None))}
                if note and getattr(step, "status", "") != "pass":
                    self._details["notes"][str(step.index)] = note
            self._save_details()
        write_json(self._dir / "outcome.json", {"status": str(status), "ended_at": time.time()})

    def _save_details(self) -> None:
        if shares_details():
            write_json(self._dir / "details.json", self._details)

    def close(self) -> None:
        lease, self._lease = self._lease, None
        self._off = True
        if lease is not None:
            try:
                lease.close()
            except OSError as exc:
                log.debug("run feed lock could not be released: %s", exc)


def current_feed() -> RunFeed:
    """The feed of the run in progress, or an inert one outside a run."""
    feed = _current.get()
    if feed is None:
        feed = RunFeed()
        feed._off = True
    return feed


@contextmanager
def run_feed() -> Iterator[RunFeed]:
    """Keep one run's entry open from before it starts until it is finalized."""
    feed = RunFeed()
    token = _current.set(feed)
    try:
        yield feed
    finally:
        _current.reset(token)
        feed.close()


def _shrink(png: bytes) -> Optional[bytes]:
    from PIL import Image, UnidentifiedImageError

    try:
        with Image.open(io.BytesIO(png)) as source:
            image = source.convert("RGB")
    except (UnidentifiedImageError, OSError, ValueError, Image.DecompressionBombError):
        return None  # One unreadable screenshot is not a reason to stop reporting the run.
    image.thumbnail(FRAME_MAX_SIZE)
    for quality in (70, 45, 25):
        out = io.BytesIO()
        image.save(out, "JPEG", quality=quality, optimize=True)
        if out.tell() <= FRAME_MAX_BYTES:
            return out.getvalue()
    return None


def _forget_old_entries(root: Path) -> None:
    """Bound what an agent that never runs would otherwise leave behind."""
    entries = sorted((entry for entry in os.scandir(root) if entry.is_dir(follow_symlinks=False)),
                     key=lambda entry: entry.stat(follow_symlinks=False).st_mtime, reverse=True)
    oldest = time.time() - _KEEP_SECONDS
    for index, entry in enumerate(entries):
        if index < _KEEP_ENTRIES and entry.stat(follow_symlinks=False).st_mtime >= oldest:
            continue
        if not FileLease.held(Path(entry.path) / "alive.lock"):
            shutil.rmtree(entry.path, ignore_errors=True)
