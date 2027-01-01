"""The desktop app's own way to an Ubuntu Capsule: build the image, choose it, use it.

Needs KVM, an isolated libvirt network with a package mirror, and the official installer.
"""

from __future__ import annotations

from hashlib import sha256
import os
from pathlib import Path
import tempfile
import time

import pytest
import yaml

from argus.config import config_from_mapping
from argus.gui import iso_images, project_settings

ISO = Path(os.environ.get("ARGUS_NATIVE_UBUNTU_ISO") or "missing")

pytestmark = pytest.mark.skipif(
    not ISO.is_file(), reason="needs KVM and ARGUS_NATIVE_UBUNTU_ISO, see capsule-native.yml"
)


def test_an_image_built_from_the_installer_runs_a_command():
    root = Path(tempfile.mkdtemp(prefix="argus-native-", dir=ISO.parent))
    root.chmod(0o755)
    for name in ("library", "machines", "project/.argus/environments"):
        (root / name).mkdir(parents=True)
    runtime = Path(os.environ["ARGUS_NATIVE_RUNTIME"])
    started = time.monotonic()
    provider, definition, data, plan, binding = iso_images.prepare_build({
        "os": "ubuntu", "name": "ubuntu-server", "release": "24.04", "flavor": "server",
        "cpu_count": 4, "memory_mb": 6144, "disk_size_gib": 20,
        "network": os.environ["ARGUS_NATIVE_NETWORK"], "qemu_group": "kvm",
        "mirror": os.environ["ARGUS_NATIVE_MIRROR"],
        "cache_root": str(root / "library"), "vm_root": str(root / "machines"),
        "iso": str(ISO), "iso_sha256": os.environ["ARGUS_NATIVE_UBUNTU_SHA256"],
        "runtime": str(runtime), "runtime_sha256": sha256(runtime.read_bytes()).hexdigest(),
        "runtime_version": "0.1.0",
    }, on_stage=lambda name: print(f"{time.monotonic() - started:6.0f}s {name}", flush=True),
        sleeper=time.sleep)
    provider.install_timeout_seconds = 1200
    provider.provision(definition, plan)

    # What "Use this image" does.
    project = root / "project"
    path = project / ".argus" / "environments" / f"{definition.environment_id}.yaml"
    path.write_text(yaml.safe_dump(data, sort_keys=False), encoding="utf-8")
    settings = project_settings.new_project_settings()
    project_settings.select_published_image(
        settings, {**binding, "environment_definition": str(path)}, project,
    )
    environment = config_from_mapping(project, settings).make_execution_environment("cli", "capsule")
    environment._validate_provisioned_security()
    environment.prepare()
    try:
        environment.launch("sh -c 'nproc; id -un'")
        seen = environment.observe(False)
        assert seen.exit_code == 0 and (seen.stdout or "").split() == ["4", "argus"], seen.stdout
    finally:
        environment._failure_reason = ""
        environment.close()
    assert not list((root / "machines").iterdir()), "a Capsule left its storage behind"
