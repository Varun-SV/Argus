"""The image builder's network check, read from the real libvirt command line."""

import shutil

import pytest

from argus.provisioning import providers

pytestmark = pytest.mark.skipif(
    shutil.which("virsh") is None, reason="needs the libvirt command line"
)


def test_the_image_builder_accepts_an_active_isolated_network(tmp_path, monkeypatch):
    # libvirt's own test driver starts with the networks this file names.
    node = tmp_path / "node.xml"
    node.write_text(
        "<node><network><name>argus-build</name><bridge name='virbr9'/>"
        "<ip address='192.168.240.1' netmask='255.255.255.0'/></network></node>",
        encoding="utf-8",
    )
    real = providers._command

    def run(argv, timeout, env=None):
        return real(["virsh", "-c", f"test://{node}", *argv[3:]], timeout, env)

    monkeypatch.setattr(providers, "_command", run)
    providers.LibvirtProvisioner(network_name="argus-build")._network()
