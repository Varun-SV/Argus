"""The Fleet roles this process is playing, for the CLI and the desktop app.

A PC can watch others (Control Center), report to another Argus (Node), or
both to itself: a PC that watches also reports its own runs, over the same
encrypted link as everyone else, so its tests appear next to the others.
"""
from __future__ import annotations

import threading
from pathlib import Path
from typing import Optional

from argus.local_state import LeaseHeld, read_json

from .channel import FleetChannelError
from .control_center import ControlCenter, ControlCenterServer, control_center_dir
from .node_agent import Membership, NodeAgent, join
from .observer import FleetObserver, ObserverServer


class AlreadyWatching(FleetChannelError):
    """Another Argus process on this PC is the Control Center right now."""


class FleetHost:
    def __init__(self, root: Optional[Path] = None) -> None:
        self._root = root
        self._lock = threading.RLock()
        self.center: Optional[ControlCenter] = None
        self._server: Optional[ControlCenterServer] = None
        self._view: Optional[ObserverServer] = None
        self._agent: Optional[NodeAgent] = None

    @property
    def watching(self) -> bool:
        return self._server is not None

    @property
    def view_url(self) -> str:
        return self._view.url if self._view is not None else ""

    @property
    def agent(self) -> Optional[NodeAgent]:
        return self._agent

    def watch(self, *, host: str = "0.0.0.0", port: Optional[int] = None, web_view: bool = True,
              view_port: int = 0, remember: bool = False) -> ControlCenter:
        """Start watching: listen for other PCs, and report this one too.

        ``remember`` makes the desktop app pick this up again next time.
        """
        with self._lock:
            if self._server is None:
                center = ControlCenter(self._root)
                try:
                    self._server = ControlCenterServer(center, host=host, port=port)
                except LeaseHeld as exc:
                    raise AlreadyWatching("Argus is already watching from another window on this PC.") from exc
                self.center = center
                try:
                    if web_view:
                        self._view = ObserverServer(FleetObserver(self._root), port=view_port)
                    self.include_this_pc()
                except OSError as exc:
                    self.stop_watching()
                    raise FleetChannelError(f"The watching page could not start: {exc}") from exc
                except BaseException:
                    self.stop_watching()
                    raise
            if remember:
                self.center.update_settings(watch=True)
            return self.center

    def include_this_pc(self) -> None:
        """Report this PC's own runs to its own Control Center, unless it reports elsewhere."""
        member = Membership.load(self._root)
        if member is not None and member.active and not member.is_self:
            return  # This PC reports to somebody else; that stays as it is.
        if member is None or not member.active:
            code, _ = self.center.issue_join_code(addresses=("127.0.0.1",))
            join(code, share_details=True, root=self._root)
        elif member.record.get("port") != self.center.port:
            member.save(port=self.center.port)
        self.report()

    def report(self) -> Optional[NodeAgent]:
        """Keep reporting this PC's runs, unless another process already does."""
        with self._lock:
            member = Membership.load(self._root)
            if member is None or not member.active:
                return None
            if self._agent is None or self._agent.finished:
                try:
                    self._agent = NodeAgent(member).start()
                except LeaseHeld:
                    self._agent = None
            return self._agent

    def stop_reporting(self) -> None:
        with self._lock:
            agent, self._agent = self._agent, None
        if agent is not None:
            agent.stop()

    def stop_watching(self, *, forget: bool = False) -> None:
        with self._lock:
            member = Membership.load(self._root)
            if member is not None and member.is_self:
                self.stop_reporting()
            view, self._view = self._view, None
            server, self._server = self._server, None
            center, self.center = self.center, None
        if view is not None:
            view.stop()
        if server is not None:
            server.stop()
        if center is not None and forget:
            center.update_settings(watch=False)

    def resume(self) -> list[str]:
        """Pick up what this PC did last time; returns what could not be resumed."""
        problems = []
        settings = read_json(control_center_dir(self._root) / "settings.json") or {}
        if settings.get("watch") is True:
            try:
                self.watch(web_view=False)
            except AlreadyWatching:
                pass
            except (FleetChannelError, OSError) as exc:
                problems.append(str(exc))
        member = Membership.load(self._root)
        if member is not None and member.active and not member.is_self:
            try:
                self.report()
            except (FleetChannelError, OSError) as exc:
                problems.append(str(exc))
        return problems

    def stop(self) -> None:
        self.stop_reporting()
        self.stop_watching()
