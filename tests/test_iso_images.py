"""The desktop app's own image build, from an image library that was just created."""

from hashlib import sha256
import sys
import time

import pytest

from argus.gui import iso_images
from argus.provisioning.evidence import AtesProvisioningRecorder


@pytest.mark.skipif(sys.platform != "linux", reason="Ubuntu images are built on Linux")
def test_a_build_in_a_new_image_library_records_evidence_and_checks_the_chosen_machine(
    tmp_path, monkeypatch,
):
    monkeypatch.setattr(iso_images, "host_blocker", lambda _profile: "")
    library = tmp_path / "library"
    machines = tmp_path / "machines"
    library.mkdir()
    machines.mkdir()
    (tmp_path / "ubuntu.iso").write_bytes(b"iso")
    (tmp_path / "runtime.zip").write_bytes(b"zip")
    provider, definition, _data, plan, binding = iso_images.prepare_build({
        "os": "ubuntu", "name": "Ubuntu", "release": "24.04", "flavor": "server", "cpu_count": "4",
        "memory_mb": "6144", "disk_size_gib": "20", "network": "argus-build", "qemu_group": "kvm",
        "mirror": "http://192.168.240.1/ubuntu", "cache_root": str(library), "vm_root": str(machines),
        "iso": str(tmp_path / "ubuntu.iso"), "iso_sha256": sha256(b"iso").hexdigest(),
        "runtime": str(tmp_path / "runtime.zip"), "runtime_sha256": sha256(b"zip").hexdigest(),
        "runtime_version": "0.1.0",
    }, on_stage=lambda _name: None, sleeper=time.sleep)
    evidence = library / "evidence"
    assert binding["provisioning_evidence_root"] == str(evidence)
    AtesProvisioningRecorder(evidence, definition, plan)
    # The check after the installation refuses a machine other than the one that was built.
    checked = provider._baseline_settings
    assert (checked.cpu_count, checked.memory_mb) == (4, 6144)
