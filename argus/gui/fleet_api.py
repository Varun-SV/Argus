"""Desktop-app methods for the PCs screen.

One :class:`FleetHost` serves every project window of this process. Reading
goes through :class:`FleetObserver`; the few methods that change something
change only this PC's own Fleet membership and settings.
"""
from __future__ import annotations

import base64
import logging
import threading
from typing import Callable, Optional

from argus.fleet.channel import FleetChannelError
from argus.fleet.control_center import ControlCenter
from argus.fleet.enrollment import FleetEnrollmentError
from argus.fleet.host import FleetHost
from argus.fleet.node_agent import Membership, NodeAgent, join, leave
from argus.fleet.observer import FleetObserver
from argus.local_state import read_json

log = logging.getLogger(__name__)
_host: Optional[FleetHost] = None
_host_lock = threading.Lock()


def fleet_host() -> FleetHost:
    global _host
    with _host_lock:
        if _host is None:
            _host = FleetHost()
        return _host


def resume_fleet() -> None:
    """Pick up watching and reporting where the last session left them, without delaying the window."""
    def work() -> None:
        for problem in fleet_host().resume():
            log.warning("Fleet did not resume: %s", problem)
    threading.Thread(target=work, name="argus-fleet-resume", daemon=True).start()


def _answer(work: Callable[[], dict]) -> dict:
    """Expected failures become the bridge's ``{"ok": false}`` shape."""
    try:
        return {"ok": True, **work()}
    except (FleetChannelError, FleetEnrollmentError, OSError) as exc:
        return {"ok": False, "error": str(exc)}


def _status() -> dict:
    host, member = fleet_host(), Membership.load()
    reporting = None
    if member is not None and member.active and not member.is_self:
        stored = read_json(member.directory / "status.json") or {}
        state = str(stored.get("state") or "stopped")
        if state in ("connected", "connecting") and not NodeAgent.is_running(member):
            state = "stopped"
        reporting = {"to": str(member.record.get("control_center_name") or "another Argus"),
                     "name": member.record["name"], "state": state,
                     "detail": str(stored.get("detail") or ""), "shares_details": member.shares_details}
    return {"watching": "here" if host.watching else "elsewhere" if ControlCenter.is_running() else "off",
            "reporting": reporting}


class FleetAPI:
    """Mixed into the object the web UI talks to."""

    def fleet_status(self) -> dict:
        """Which Fleet roles this PC has right now."""
        return _answer(_status)

    def fleet_watch(self) -> dict:
        def work() -> dict:
            fleet_host().watch(web_view=False, remember=True)
            return _status()
        return _answer(work)

    def fleet_stop_watching(self) -> dict:
        def work() -> dict:
            fleet_host().stop_watching(forget=True)
            return _status()
        return _answer(work)

    def fleet_join_code(self) -> dict:
        """A single-use code for one more PC."""
        def work() -> dict:
            if not ControlCenter.is_running():
                raise FleetChannelError("Start watching first.")
            code, expires_at = (fleet_host().center or ControlCenter()).issue_join_code()
            return {"code": code, "expires_at": expires_at}
        return _answer(work)

    def fleet_remove(self, pc_id: str) -> dict:
        def work() -> dict:
            (fleet_host().center or ControlCenter()).remove_node(str(pc_id))
            return {}
        return _answer(work)

    def fleet_join(self, code: str, share_details: bool = False) -> dict:
        def work() -> dict:
            fleet_host().stop_reporting()
            try:
                join(str(code), share_details=bool(share_details))
            finally:
                fleet_host().report()
            return _status()
        return _answer(work)

    def fleet_share(self, details: bool) -> dict:
        def work() -> dict:
            member = Membership.load()
            if member is None:
                raise FleetChannelError("This PC hasn't joined another one.")
            member.share_details(bool(details))
            return _status()
        return _answer(work)

    def fleet_reconnect(self) -> dict:
        def work() -> dict:
            fleet_host().report()
            return _status()
        return _answer(work)

    def fleet_leave(self) -> dict:
        """Stop reporting; ``told`` says whether the other PC heard about it."""
        def work() -> dict:
            host = fleet_host()
            host.stop_reporting()
            told = leave()
            if host.watching:
                host.include_this_pc()
            return {**_status(), "told": told}
        return _answer(work)

    # -- watching ----------------------------------------------------------------

    def fleet_overview(self) -> dict:
        return _answer(lambda: {"view": FleetObserver().overview()})

    def fleet_run(self, run_id: str) -> dict:
        return _answer(lambda: {"run": FleetObserver().run(str(run_id))})

    def fleet_events(self, run_id: str, after: int = 0) -> dict:
        return _answer(lambda: {"events": FleetObserver().events(str(run_id), after=int(after))})

    def fleet_picture(self, run_id: str) -> dict:
        def work() -> dict:
            jpeg = FleetObserver().picture(str(run_id))
            return {"url": "data:image/jpeg;base64," + base64.b64encode(jpeg).decode("ascii") if jpeg else None}
        return _answer(work)
