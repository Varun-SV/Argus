"""Temporary experiment: build an Ubuntu image from its ISO the way the desktop app does."""
import json, sys, time, traceback
from pathlib import Path
from argus.gui.iso_images import prepare_build
from argus.provisioning import ProvisioningError

base, sha_iso, sha_rt = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
t0 = time.time()
def stage(name): print(f"[{time.time()-t0:7.0f}s] stage {name}", flush=True)
values = dict(
    os="ubuntu", name="ubuntu-server-try", format="qcow2", cpu_count=4, memory_mb=6144, disk_size_gib=20,
    network="argus-build", qemu_group="kvm", cache_root=str(base / "cache"), vm_root=str(base / "vm"),
    release="24.04", flavor="server", mirror="http://192.168.240.1:3142/archive.ubuntu.com/ubuntu",
    iso=str(base / "ubuntu.iso"), iso_sha256=sha_iso, runtime=str(base / "runtime.zip"),
    runtime_sha256=sha_rt, runtime_version="0.1.0",
)
provider, definition, data, plan, binding = prepare_build(values, on_stage=stage, sleeper=time.sleep)
provider.install_timeout_seconds = 720

# Only to see what the installer does: its console goes to a log on the host.
real_xml = provider._domain_xml
def with_console(*args, **options):
    xml = real_xml(*args, **options)
    xml = xml.replace(">autoinstall<", ">autoinstall console=tty0 console=ttyS0,115200<")
    log = "<serial type='pty'><log file='/var/log/argus-serial.log' append='on'/><target port='0'/></serial>"
    return xml.replace('<console type="pty" />', log)
provider._domain_xml = with_console

# The same for the Capsules that are made from the image.
from argus.capsule.libvirt import LibvirtProvider
from argus.provisioning.ubuntu_unattended import UbuntuAutoinstallProfile
import xml.etree.ElementTree as ET
capsule_xml = LibvirtProvider._domain_xml
def logged(*args, **options):
    root = capsule_xml(*args, **options)
    ET.SubElement(root.find("./devices/serial"), "log", {"file": "/var/log/argus-capsule.log", "append": "on"})
    return root
LibvirtProvider._domain_xml = staticmethod(logged)
late = UbuntuAutoinstallProfile.runtime_late_commands
def verbose(self):
    return late(self) + [
        "echo 'GRUB_CMDLINE_LINUX=\"console=tty0 console=ttyS0,115200 systemd.show_status=1\"' > /target/etc/default/grub.d/99-try.cfg",
        "curtin in-target --target=/target -- update-grub", "ls -R /target/etc/netplan /target/etc/cloud/cloud.cfg.d > /dev/ttyS0 2>&1 || true", "tail -n 20 /target/etc/netplan/*.yaml /target/etc/cloud/cloud.cfg.d/*network* > /dev/ttyS0 2>&1 || true"]
UbuntuAutoinstallProfile.runtime_late_commands = verbose
try:
    result = provider.provision(definition, plan)
except BaseException as exc:
    traceback.print_exc()
    while exc is not None:
        print("cause:", type(exc).__name__, exc); exc = exc.__cause__ or exc.__context__
    raise SystemExit(1)
print(f"[{time.time()-t0:7.0f}s] published", result.manifest.image_sha256, flush=True)
print(json.dumps(binding))

# What "Use this image" does in the app, and then one command in a Capsule made from it.
import yaml
from argus.config import config_from_mapping
from argus.gui import project_settings
project = base / "project"
(project / ".argus" / "environments").mkdir(parents=True)
path = project / ".argus" / "environments" / f"{definition.environment_id}.yaml"
path.write_text(yaml.safe_dump(data, sort_keys=False))
binding["environment_definition"] = str(path)
raw = project_settings.new_project_settings()
project_settings.select_published_image(raw, binding, project)
env = config_from_mapping(project, raw).make_execution_environment("cli", "capsule")
env._validate_provider_host_platform(env.provider)
env._validate_provisioned_security()
print(f"[{time.time()-t0:7.0f}s] selected", flush=True)
env.prepare()
try:
    env.launch("sh -c 'cat /etc/os-release | head -1; id; nproc; free -m | sed -n 2p'")
    seen = env.observe(False)
    print(f"[{time.time()-t0:7.0f}s] in the Capsule:", seen.exit_code, seen.stdout, flush=True)
finally:
    env._failure_reason = ""
    env.close()
print(f"[{time.time()-t0:7.0f}s] closed", flush=True)
