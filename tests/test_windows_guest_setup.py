"""Build Windows support files without a VM, ISO mount, model or license."""
import hashlib
import io
import json
import re
import struct
import time
from dataclasses import replace
from pathlib import Path

import pytest

from argus.gui import capsule_checks, windows_media
from argus.gui import windows_guest as guest
from argus.gui.app import ArgusAPI
from argus.provisioning.baseline import _attest_installed_profile
from argus.provisioning.model import ProvisioningError
from argus.provisioning.providers import HyperVProvisioner
from tests.test_windows_unattended import _definition


class WIM(io.BytesIO):
    def length(self):
        return len(self.getvalue())


def image(edition="Core", title="Windows 11 Home", release="26100", architecture=9):
    return (f'<IMAGE INDEX="1"><NAME>{title}</NAME><WINDOWS><ARCH>{architecture}</ARCH>'
            f'<VERSION><BUILD>{release}</BUILD></VERSION><EDITIONID>{edition}</EDITIONID>'
            '<LANGUAGES><DEFAULT>en-US</DEFAULT></LANGUAGES></WINDOWS></IMAGE>')


def wim(entries, count=1):
    xml = ('\ufeff<WIM>' + entries + '</WIM>').encode('utf-16-le')
    data = bytearray(208)
    struct.pack_into("<8sII", data, 0, b"MSWIM\0\0\0", 208, 0x10D00)
    struct.pack_into("<HHI", data, 40, 1, 1, count)
    struct.pack_into("<QQQ", data, 72, (2 << 56) + len(xml), 208, len(xml))
    return WIM(data + xml)


def test_only_exact_install_profiles():
    assert windows_media.windows_profiles(wim(image())) == [
        {"edition": "core", "name": "Windows 11 Home", "index": 1, "release": "24H2"}]
    enterprise = image("EnterpriseEval", "Windows 11 Enterprise Evaluation")
    assert windows_media.windows_profiles(wim(enterprise))[0]["edition"] == "enterpriseeval"
    for wrong in [image("CoreN"), image(title="Windows 11 Home N"), image(release="19045"),
                  image(architecture=12), image("Professional"), '<!DOCTYPE bad>', '<IMAGE/>']:
        assert not windows_media.windows_profiles(wim(wrong))
    assert not windows_media.windows_profiles(wim(image() + image().replace('"1"', '"2"'), 2))


@pytest.mark.parametrize("at", [0, 8, 40, 44, 72, 80, 88])
def test_bad_wim_does_not_select_an_edition(at):
    stream = wim(image())
    stream.seek(at)
    stream.write(bytes([255]) * 4)
    stream.seek(0)
    assert not windows_media.windows_profiles(stream)


def test_actual_udf_file_and_installer_metadata(tmp_path):
    pycdlib = pytest.importorskip("pycdlib")
    path = tmp_path / "sample.iso"
    disc = pycdlib.PyCdlib()
    disc.new(udf="2.60")
    disc.add_directory(iso_path="/SOURCES", udf_path="/sources")
    content = wim(image())
    disc.add_fp(content, content.length(), iso_path="/SOURCES/INSTALL.WIM;1", udf_path="/sources/install.wim")
    disc.write(str(path))
    disc.close()
    data = guest.inspect_media(str(path))
    assert data["ok"] and data["windows_profiles"][0]["edition"] == "core"


def test_group_access_pending_sign_in(monkeypatch):
    monkeypatch.setattr(capsule_checks, "hyperv_host", lambda: {
        "access": "pending", "hypervisor": True, "service": True, "tools": True, "switches": []})
    rows = {}
    capsule_checks._windows_checks(lambda name, ok, yes, no: rows.update({name: yes if ok else no}), "")
    assert "sign out of Windows" in rows["Account access"]
    assert "Ask an administrator" not in rows["Account access"]


def setup_values(tmp_path, monkeypatch):
    base = _definition(tmp_path)
    monkeypatch.setattr(guest, "bundled_runtime", lambda: base.guest_runtime)
    monkeypatch.setattr(guest, "inspect_media", lambda path: {
        "ok": True, "size": 14, "sha256": base.source.sha256,
        "windows_profiles": windows_media.windows_profiles(wim(image()))})
    return {"iso": base.source.path, "inspected_sha256": base.source.sha256, "edition": "core",
            "storage": str(tmp_path), "memory_mb": 4096, "cpu_count": 2, "disk_size_gib": 64,
            "operation": "files"}


def test_offline_setup_contains_no_answer_media_or_consent(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    values = setup_values(tmp_path, monkeypatch)
    monkeypatch.setattr(guest, "_host", lambda: pytest.fail("unexpected VM check"))
    monkeypatch.setattr(HyperVProvisioner, "_install", lambda *a: pytest.fail("unexpected install"))
    api = ArgusAPI(tmp_path)
    before = Path(values["iso"]).read_bytes()
    assert api.prepare_windows_guest(values)["ok"]
    for _ in range(200):
        result = api.image_build_status()
        if result["state"] != "running":
            break
        time.sleep(.02)
    assert result["state"] == "files_ready", result
    assert not api.select_image(api.desktop_settings()["revision"])["ok"]
    output = Path(result["output"])
    assert {p.name for p in output.parent.iterdir()} == {"windows-build-payload.iso", "profile.json"}
    assert b"ARGUS_BUILD" in output.read_bytes() and b"AcceptEula" not in output.read_bytes()
    assert json.loads((output.parent / "profile.json").read_text())["installation"]["edition"] == "core"
    assert before == Path(values["iso"]).read_bytes() and not api._jobs


def test_saved_settings_are_project_local_and_never_store_approval(tmp_path, monkeypatch):
    monkeypatch.setenv("ARGUS_GUI_STATE_DIR", str(tmp_path / "state"))
    monkeypatch.setattr(guest, "_host", lambda: ("needs sign-in", []))
    api = ArgusAPI(tmp_path)
    assert api.save_windows_guest_setup({"iso": "media.iso", "edition": "core", "license_confirmed": True,
        "approved_sha256": "not stored", "install_confirmed": True, "guest_token": "not stored"})["ok"]
    assert ArgusAPI(tmp_path).windows_guest_setup()["settings"] == {"iso": "media.iso", "edition": "core"}
    assert not ArgusAPI(tmp_path / "state").windows_guest_setup()["settings"]


@pytest.mark.parametrize("changes", [
    {"license_confirmed": False}, {"license_confirmed": "yes"}, {"install_confirmed": False},
    {"approved_sha256": "b" * 64}, {"operation": "anything"}, {"edition": "professional"},
    {"disk_size_gib": 40}, {"memory_mb": 2048}, {"cpu_count": 1}, {"switch_name": "wrong"},
    {"inspected_sha256": "b" * 64, "approved_sha256": "b" * 64},
])
def test_backend_rejects_invalid_install_before_vm(tmp_path, monkeypatch, changes):
    values = setup_values(tmp_path, monkeypatch)
    values.update(operation="install", approved_sha256=values["inspected_sha256"],
                  license_confirmed=True, install_confirmed=True, switch_name="internal")
    values.update(changes)
    monkeypatch.setattr(guest, "_host", lambda: ("", ["internal"]))
    monkeypatch.setattr(HyperVProvisioner, "_install", lambda *a: pytest.fail("unexpected VM"))
    with pytest.raises(ProvisioningError):
        guest.run(values, stage=lambda _: None, sleeper=lambda _: None)
    assert not list(tmp_path.glob("Argus-install-*"))


def test_installer_is_quarantined_and_never_published(tmp_path, monkeypatch):
    # The runner stands in for Hyper-V, so the check of the host has to see Windows too.
    monkeypatch.setattr("argus.provisioning.planner.platform.system", lambda: "Windows")
    definition = _definition(tmp_path)
    definition = replace(definition, installation=replace(definition.installation, edition="core"))
    seen = []

    def runner(script, timeout):
        seen.append(script)
        if script.startswith("New-VHD"):
            target = Path(re.search(r"-Path '([^']+)'", script)[1])
            target.write_bytes(b"fixture disk")
            assert (target.parent / "windows-answer.iso").is_file()
            assert (target.parent / "windows-build-payload.iso").is_file()
        if "Get-VMSwitch" in script:
            return "Internal"
        if "Get-VHD" in script:
            return "Dynamic:68719476736"
        if ".State.ToString()" in script:
            return "Off"
        return ""

    provider = HyperVProvisioner(switch_name="internal", runner=runner)
    with pytest.raises(ProvisioningError):
        provider.install_candidate(definition, tmp_path, terms_accepted=False)
    assert not seen
    disk = provider.install_candidate(definition, tmp_path, terms_accepted=True)
    assert any("Remove-VM" in script for script in seen)
    assert disk.name == "guest.vhdx.pending" and disk.read_bytes() == b"fixture disk"
    assert {p.name for p in disk.parent.iterdir()} == {"guest.vhdx.pending", "profile.json"}
    assert not capsule_checks._disk(str(disk), True)
    assert not list(tmp_path.rglob("manifest.json"))
    assert hashlib.sha256(Path(definition.source.path).read_bytes()).hexdigest() == definition.source.sha256
    health = {"os_id": "windows-11", "os_build": 26100, "os_release": "24H2", "os_edition": "core",
              "target_user": "argus-target", "target_user_present": True, "target_user_non_admin": True}
    _attest_installed_profile(definition, health, object())
    with pytest.raises(ProvisioningError):
        _attest_installed_profile(definition, dict(health, os_edition="professional"), object())
