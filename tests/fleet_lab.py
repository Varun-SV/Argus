"""Several simulated PCs on one machine, each with its own Fleet state and project."""
from __future__ import annotations

import io
import json
from pathlib import Path

from PIL import Image

from argus.ates import AtesEventStore, RunId
from argus.engine.runner import run_test
from argus.engine.spec import parse_spec
from argus.fleet.control_center import ControlCenter, ControlCenterServer
from argus.fleet.node_agent import Membership, NodeAgent, join
from argus.fleet.observer import FleetObserver
from tests.conftest import FakeAdapter, FakeProvider

STEP_TEXT = "Open the quarterly payroll sheet"


def png(color: str = "#336699", size: tuple[int, int] = (1600, 1000)) -> bytes:
    out = io.BytesIO()
    Image.new("RGB", size, color).save(out, "PNG")
    return out.getvalue()


class ScreenAdapter(FakeAdapter):
    """The shared fake adapter with real pictures and a look into the run while it is going."""

    def __init__(self, type_name: str = "browser", during=None) -> None:
        super().__init__()
        self.type_name, self._during = type_name, during

    def observe(self, include_screenshot: bool = True):
        seen = super().observe(include_screenshot)
        seen.screenshot_png = png()
        return seen

    def act(self, action: dict) -> str:
        if self._during is not None:
            self._during()
        return super().act(action)


class PC:
    """One simulated PC. ``use`` makes this process act as that PC."""

    def __init__(self, base: Path, name: str, monkeypatch) -> None:
        self.name, self.root, self.project = name, base / name / "fleet", base / name / "project"
        self.project.mkdir(parents=True)
        self._monkeypatch = monkeypatch
        self.agent = None

    def use(self) -> "PC":
        self._monkeypatch.setenv("ARGUS_FLEET_DIR", str(self.root))
        return self

    @property
    def feed(self) -> Path:
        return self.root / "node" / "feed"

    def join(self, code: str, *, details: bool = False):
        return join(code, name=self.name, share_details=details, root=self.root)

    def connect(self) -> NodeAgent:
        """A Node Agent that reports only when the test calls ``step``."""
        self.agent = NodeAgent(Membership.load(self.root))
        return self.agent

    def disconnect(self) -> None:
        agent, self.agent = self.agent, None
        if agent is not None:
            agent.stop()
            agent._link.client.close()
            agent._lease.close()

    def run(self, *, passes: bool = True, adapter: str = "browser", during=None, name: str = "payroll"):
        """Run a real two-step Argus test as this PC."""
        self.use()
        spec = parse_spec(
            f'name: {name}\ntarget: {{adapter: {adapter}, launch: "https://intranet.example/pay"}}\n'
            f'steps:\n  - "{STEP_TEXT}"\n  - assert:\n      text_visible: "{"Fake" if passes else "Paid"}"\n')
        provider = FakeProvider([
            json.dumps({"action": "click", "element_id": 2}),
            json.dumps({"action": "done", "success": True, "note": "ok"})])
        return run_test(spec, provider, ScreenAdapter(adapter, during), project_dir=self.project)

    def events(self, run_id: str) -> tuple:
        with AtesEventStore(self.project, RunId(run_id)) as store:
            return tuple(store.events)

    def evidence(self, run_id: str) -> bytes:
        return b"".join(event.canonical_line() for event in self.events(run_id))


class Watcher(PC):
    """The PC that watches the others."""

    def __init__(self, base: Path, monkeypatch, name: str = "watcher") -> None:
        super().__init__(base, name, monkeypatch)
        self.center = self.server = None

    def start(self, port: int = 0) -> "Watcher":
        self.center = ControlCenter(self.root)
        self.server = ControlCenterServer(self.center, host="127.0.0.1", port=port)
        return self

    def stop(self) -> None:
        server, self.server = self.server, None
        if server is not None:
            server.stop()

    def code(self, **options) -> str:
        return self.center.issue_join_code(addresses=("127.0.0.1",), **options)[0]

    @property
    def observer(self) -> FleetObserver:
        return FleetObserver(self.root)

    def mirrored(self, pc: PC, run_id: str) -> bytes:
        """The evidence this PC holds for a run, exactly as stored."""
        node = json.loads((pc.root / "node" / "membership.json").read_text(encoding="utf-8"))["node_id"]
        found = list((self.root / "control-center" / "observed" / node).rglob("evidence.jsonl"))
        lines = [path.read_bytes() for path in found if run_id.encode() in path.read_bytes()]
        assert len(lines) == 1
        return lines[0]
