"""Capsule setup must separate host access, agent configuration and an actual boot."""
import json
from types import SimpleNamespace

import pytest
import yaml

from argus.gui import capsule_checks as checks
from argus.gui.app import ArgusAPI
from argus.gui.conversation import local_request
from argus.gui.project_settings import update_capsule


@pytest.fixture
def project(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    for key in tuple(checks.os.environ):
        if key.startswith("ARGUS_CAPSULE_") or key == "ARGUS_EXECUTION_ENVIRONMENT":
            monkeypatch.delenv(key)
    api = ArgusAPI(tmp_path)
    api.init_project()
    monkeypatch.setattr(checks, "sys", SimpleNamespace(platform="win32"))
    return api


def host(access="ok", names=("Internal",)):
    return {"hypervisor": True, "service": True, "tools": True, "access": access,
            "switches": [{"name": value, "kind": value, "addresses": ["192.168.2.1"]} for value in names]}


def test_access_denied_is_distinct_from_missing_disk(project, monkeypatch):
    monkeypatch.setattr(checks, "hyperv_host", lambda: host("denied", ()))
    data = project.capsule_readiness()
    assert data["ok"] and not data["ready"]
    assert "denied" in data["summary"]
    rows = {row["label"]: row["ok"] for row in data["checks"]}
    assert rows["Hypervisor"] and rows["Management tools"] and not rows["Prepared disk"]
    assert not rows["Guest credential"] and not rows["Guest certificate"]
    assert not project._jobs


@pytest.mark.parametrize("ips", [[], ["169.254.1.2"], ["::1", "0.0.0.0"], ["127.0.0.1"]])
def test_switch_must_be_internal_with_a_host_ipv4(project, monkeypatch, ips):
    result = host(names=("Internal", "Private", "External"))
    result["switches"][0]["addresses"] = ips
    monkeypatch.setattr(checks, "hyperv_host", lambda: result)
    monkeypatch.setenv("ARGUS_CAPSULE_SWITCH", "Internal")
    assert not project.capsule_readiness("hyperv")["switches"]


def test_wrong_format_or_invalid_ca_are_not_usable(project, tmp_path, monkeypatch):
    disk = tmp_path / "disk.vhdx"
    disk.write_bytes(b"iso!" * 1024)
    cert = tmp_path / "fake.pem"
    cert.write_bytes(b"not PEM")
    monkeypatch.setattr(checks, "hyperv_host", lambda: host())
    monkeypatch.setenv("ARGUS_CAPSULE_SWITCH", "internal")
    monkeypatch.setenv("ARGUS_CAPSULE_GUEST_TOKEN", "never-display-this")
    monkeypatch.setenv("ARGUS_CAPSULE_IMAGE", str(disk))
    monkeypatch.setenv("ARGUS_CAPSULE_GUEST_CA_CERT", str(cert))
    data = project.capsule_readiness("hyperv")
    assert not data["ready"] and data["switches"] == ["Internal"]
    assert "never-display-this" not in json.dumps(data)
    rows = {row["label"]: row["ok"] for row in data["checks"]}
    assert rows["Internal switch"] and not rows["Guest certificate"] and not rows["Prepared disk"]
    disk.write_bytes(b"vhdxfile" + bytes(1024))
    assert checks._disk(str(disk), True)


@pytest.mark.parametrize("failed", ["", "prepare", "close"])
def test_test_guest_boot_checks_revision_and_cleans_up(project, monkeypatch, failed):
    events = []

    def do(name):
        events.append(name)
        if name == failed:
            raise RuntimeError("sensitive-token")

    env = SimpleNamespace(environment_type="capsule", settings=SimpleNamespace(
        guest_token="x", guest_transport="https", rotate_session_token=True,
        allow_insecure_http=False, allow_external_switch=False),
        _validate_provider_host_platform=lambda p: None, _resolved_guest_os=lambda: "windows",
        provider=SimpleNamespace(_validate_isolation_settings=lambda req: None),
        prepare=lambda: do("prepare"), close=lambda: do("close"))
    cfg = project._config()
    monkeypatch.setattr(cfg, "make_execution_environment", lambda *a, **kw: env)
    monkeypatch.setattr(project, "_config", lambda: cfg)
    monkeypatch.setattr(checks, "hyperv_host", lambda: host())
    monkeypatch.setenv("ARGUS_CAPSULE_SWITCH", "Internal")
    monkeypatch.setattr(checks, "_disk", lambda *a: True)
    monkeypatch.setattr(checks, "_ca", lambda *a: True)
    revision = project.desktop_settings()["revision"]
    assert not project.test_capsule_boot("wrong", "hyperv")["ok"]
    assert project.capsule_readiness()["ready"]
    assert not events
    result = project.test_capsule_boot(revision, "hyperv")
    assert events == ["prepare", "close"] and not project._inspecting_capsule
    assert result["booted"] == (not failed)
    assert "sensitive-token" not in json.dumps(result)
    if failed == "close":
        assert "cleanup" in result["summary"]


def test_disabled_host_never_launches_fallback(project, monkeypatch):
    monkeypatch.setenv("ARGUS_EXECUTION_ENVIRONMENT", "local")
    monkeypatch.setattr(checks, "hyperv_host", lambda: pytest.fail("No host query needed"))
    result = project.test_capsule_boot(project.desktop_settings()["revision"], "hyperv")
    assert not result["ok"] and not project._jobs


def test_auto_provider_rejects_incompatible_disk(tmp_path, monkeypatch):
    from argus.gui import project_settings
    monkeypatch.setattr(project_settings, "sys", SimpleNamespace(platform="win32"))
    image = tmp_path / "guest.qcow2"
    image.touch()
    with pytest.raises(ValueError, match="matching"):
        update_capsule({}, {"provider": "auto", "image": str(image)}, tmp_path, "")


def test_published_image_does_not_reuse_prepared_guest_trust(project, tmp_path, monkeypatch):
    path = tmp_path / ".argus" / "config.yaml"
    raw = yaml.safe_load(path.read_bytes())
    raw["execution"] = {"capsule": {"image": "old.vhdx", "guest_ca_cert": "old.pem",
                                    "guest_token_ref": "secret://argus/old"}}
    path.write_text(yaml.safe_dump(raw))
    revision = project.desktop_settings()["revision"]
    seen = []

    def verify(*args, **kwargs):
        seen.append(True)
        if len(seen) == 1:
            raise ValueError("no")

    def configuration(folder, data):
        candidate = data["execution"]["capsule"]
        assert "image" not in candidate and "guest_ca_cert" not in candidate and "guest_token_ref" not in candidate
        return SimpleNamespace(make_execution_environment=lambda *a: SimpleNamespace(
            environment_type="capsule", provider=None, _validate_provider_host_platform=verify,
            _validate_provisioned_security=lambda: None))

    monkeypatch.setattr("argus.gui.app.config_from_mapping", configuration)
    inputs = {"environment_definition": "guest.yaml", "provider": "hyperv"}
    assert not project.select_image(revision, inputs)["ok"]
    assert yaml.safe_load(path.read_bytes()) == raw
    assert project.select_image(revision, inputs)["ok"]
    capsule = yaml.safe_load(path.read_bytes())["execution"]["capsule"]
    assert "guest_ca_cert" not in capsule and "guest_token_ref" not in capsule


@pytest.mark.parametrize("text,panel", [
    ("check Hyper-V", "capsules"), ("open capsule setup", "capsules"),
    ("What have you learned over time?", "knowledge_map"),
    ("show me the knowledge tree", "knowledge_map"), ("Show my knowledge map", "knowledge_map"),
])
def test_offline_navigation(text, panel):
    assert local_request(text, {}, [])["args"]["panel"] == panel
