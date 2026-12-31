"""Build small Ubuntu guests for the native Capsule checks on a Linux KVM host.

    python tests/native/build_guest.py OUT --base noble-server-cloudimg-amd64.img \
        --runtime dist/argus-guest-linux.zip

``OUT/prepared.qcow2`` carries its own certificate and one-time token, like an image an
operator prepares by hand. ``OUT/built.qcow2`` has the offline guest runtime and start-up
service that Argus installs when it builds an image, and holds no credentials. The base is
Ubuntu's own cloud image; it is started once with network access to install packages.
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
import hashlib
import io
import json
import os
from pathlib import Path
import secrets
import ssl
import subprocess
import tarfile

import yaml

from argus.provisioning.windows_unattended import _write_root_files_iso

REPOSITORY = Path(__file__).resolve().parents[2]
READY = "ARGUS-GUEST-READY"
RUNTIME_IDENTITY = "runtime-sha256-" + "c" * 64
HYPERV_GUEST_IP = "192.168.231.20"

NETWORK = {"network": {"version": 2, "ethernets": {
    "kvm": {"match": {"driver": "virtio_net"}, "dhcp4": True, "optional": True},
    # An Internal Hyper-V switch has no DHCP server unless it is the Default Switch.
    "hyperv": {"match": {"driver": "hv_netvsc"}, "addresses": [HYPERV_GUEST_IP + "/24"], "optional": True},
}}}

PREPARED_UNIT = """[Unit]
Description=Argus Capsule guest agent
After=network.target

[Service]
User=argus
WorkingDirectory=/home/argus
Environment=PYTHONPATH=/opt/argus-src PYTHONDONTWRITEBYTECODE=1
ExecStart=/usr/bin/python3 -m argus.capsule.secure_guest_agent --host 0.0.0.0 --port 8765 \
--token-file /var/lib/argus-guest/guest-token.once --tls-cert /var/lib/argus-guest/guest-cert.pem \
--tls-key /var/lib/argus-guest/guest-key.pem

[Install]
WantedBy=multi-user.target
"""

# Publishes the certificate's fingerprint through Hyper-V Data Exchange, the channel that the
# ADR-002 recommendation uses. A record is a 512-byte name and a 2048-byte value.
PUBLISH_UNIT = """[Unit]
Description=Publish the guest certificate fingerprint to the Hyper-V host
After=hv-kvp-daemon.service
ConditionVirtualization=microsoft

[Service]
Type=oneshot
ExecStart=/usr/bin/python3 /usr/local/lib/argus-publish.py

[Install]
WantedBy=multi-user.target
"""
PUBLISH = """import os, time
pool = "/var/lib/hyperv/.kvp_pool_1"
for _ in range(120):
    if os.path.exists(pool):
        break
    time.sleep(0.5)
with open(pool, "ab") as records:
    records.write(b"ArgusEnrolment".ljust(512, b"\\0") + b"{fingerprint}".ljust(2048, b"\\0"))
"""

# Same service and device rule as argus.provisioning.ubuntu_unattended installs.
BUILT_UNIT = """[Unit]
Description=Argus Capsule Bootstrap
After=local-fs.target

[Service]
Type=simple
ExecStart="/opt/argus/runtime/{entrypoint}" --bootstrap-service \
--runtime-identity-file /etc/argus/runtime-identity.json \
--control-state-file /var/lib/argus/control-state.json
Restart=no
NoNewPrivileges=true

[Install]
WantedBy=multi-user.target
"""
# A desktop runs a user's own start-up programs at login. This server guest has no login, so
# the theft attempt in test_capsule_guest.py gets the same chance from the first moment.
USER_STARTUP_UNIT = """[Unit]
Description=Run the target user's own start-up program
After=local-fs.target

[Service]
User=argus
ExecStart=/bin/sh -c 'if [ -f "$HOME/startup.py" ]; then exec python3 "$HOME/startup.py"; fi'

[Install]
WantedBy=multi-user.target
"""
OPTICAL_RULE = (
    'SUBSYSTEM=="block", ENV{ID_CDROM}=="1", TAG-="uaccess", OWNER="root", GROUP="root", MODE="0600"\n'
    'SUBSYSTEM=="scsi_generic", SUBSYSTEMS=="scsi", ATTRS{type}=="4|5", TAG-="uaccess", '
    'OWNER="root", GROUP="root", MODE="0600"\n'
)

COMMON = """set -eux
mkdir -p /run/argus-seed
mount -o ro /dev/disk/by-label/cidata /run/argus-seed
apt-get install -y "linux-cloud-tools-$(uname -r)" || echo no Hyper-V tools for this kernel
systemctl disable ssh.socket ssh.service snapd.socket snapd.service unattended-upgrades \
  apt-daily.timer apt-daily-upgrade.timer || true
rm -f /etc/netplan/*.yaml
install -m 600 /run/argus-seed/netplan.yam /etc/netplan/60-argus.yaml
usermod -G users argus
"""
PREPARED = """mkdir -p /opt/argus-src
tar xzf /run/argus-seed/argus.tgz -C /opt/argus-src
install -d -o argus -g argus -m 700 /var/lib/argus-guest
for f in guest-token.once guest-cert.pem guest-key.pem; do
  install -o argus -g argus -m 600 "/run/argus-seed/$f" "/var/lib/argus-guest/$f"
done
install -m 644 /run/argus-seed/unit.txt /etc/systemd/system/argus-agent.service
systemctl enable argus-agent.service
install -m 644 /run/argus-seed/publish.py /usr/local/lib/argus-publish.py
install -m 644 /run/argus-seed/publish.txt /etc/systemd/system/argus-publish.service
systemctl enable argus-publish.service
"""
BUILT = """mkdir -p /opt/argus/runtime /etc/argus /var/lib/argus
python3 -m zipfile -e /run/argus-seed/runtime.zip /opt/argus/runtime
chmod 0755 "/opt/argus/runtime/{entrypoint}"
chmod 0700 /var/lib/argus
install -m 644 /run/argus-seed/identity.jsn /etc/argus/runtime-identity.json
install -m 644 /run/argus-seed/optical.txt /etc/udev/rules.d/72-argus-optical.rules
install -m 644 /run/argus-seed/unit.txt /etc/systemd/system/argus-bootstrap.service
install -m 644 /run/argus-seed/startup.txt /etc/systemd/system/argus-user-startup.service
systemctl enable argus-bootstrap.service argus-user-startup.service
"""
FINISH = f"""umount /run/argus-seed
touch /etc/cloud/cloud-init.disabled
truncate -s 0 /etc/machine-id
sync
echo {READY} > /dev/ttyS0
"""


def _run(*argv: object, timeout: float = 600) -> str:
    done = subprocess.run([str(item) for item in argv], capture_output=True, text=True, timeout=timeout)
    if done.returncode:
        raise SystemExit(f"{argv[0]} failed: {done.stderr[-2000:]}")
    return done.stdout


def _credentials() -> tuple[bytes, bytes, bytes]:
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import NameOID

    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "argus-native-guest")])
    now = datetime.now(timezone.utc)
    certificate = (
        x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - timedelta(days=1)).not_valid_after(now + timedelta(days=30))
        .add_extension(x509.BasicConstraints(ca=True, path_length=0), critical=True)
        .add_extension(x509.KeyUsage(True, False, False, False, False, True, False, False, False), critical=True)
        .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
        .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(key.public_key()), critical=False)
        .sign(key, hashes.SHA256())
    )
    return (
        secrets.token_urlsafe(48).encode(),
        certificate.public_bytes(serialization.Encoding.PEM),
        key.private_bytes(
            serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption(),
        ),
    )


def certificate_fingerprint(pem: bytes) -> str:
    return hashlib.sha256(ssl.PEM_cert_to_DER_cert(pem.decode())).hexdigest()


def _source_archive() -> bytes:
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        archive.add(
            REPOSITORY / "argus", "argus",
            filter=lambda item: None if "__pycache__" in item.name or "/gui/" in item.name else item,
        )
    return buffer.getvalue()


def _seed(out: Path, kind: str, script: str, files: dict[str, bytes]) -> Path:
    user_data = "#cloud-config\n" + yaml.safe_dump({
        "users": [{"name": "argus", "lock_passwd": True, "shell": "/bin/bash"}],
        "package_update": True,
        "packages": ["python3-pil", "python3-click", "python3-cryptography", "python3-requests", "python3-yaml"],
        "runcmd": [["sh", "-c", script + FINISH]],
        "power_state": {"mode": "poweroff", "delay": "now", "timeout": 30, "condition": True},
    }, sort_keys=False)
    # The kernel shows level-2 names in lower case, which is what cloud-init looks for.
    members = {
        "META-DATA": f"instance-id: argus-{kind}\nlocal-hostname: argus-{kind}\n".encode(),
        "USER-DATA": user_data.encode(), "NETPLAN.YAM": yaml.safe_dump(NETWORK).encode(),
    } | {name.upper(): data for name, data in files.items()}
    return _write_root_files_iso(
        out / f"{kind}-seed.iso", volume_label=b"cidata",
        files=[(name.encode() + b";1", data) for name, data in sorted(members.items())],
    )


def _customize(out: Path, base: Path, kind: str, script: str, files: dict[str, bytes], accel: str) -> None:
    image, console = out / f"{kind}.building.qcow2", out / f"{kind}-console.log"
    _run("qemu-img", "convert", "-O", "qcow2", base, image)
    _run("qemu-img", "resize", image, "8G")
    seed = _seed(out, kind, script, files)
    _run(
        "qemu-system-x86_64", "-machine", f"q35,accel={accel}", "-cpu", "host" if accel == "kvm" else "max",
        "-m", "2048", "-smp", "2", "-display", "none", "-no-reboot", "-serial", f"file:{console}",
        "-drive", f"file={image},if=virtio", "-drive", f"file={seed},media=cdrom,readonly=on",
        "-nic", "user,model=virtio-net-pci", timeout=1200,
    )
    if READY not in console.read_text(errors="replace"):
        raise SystemExit(f"{kind} guest setup did not finish; see {console}")
    seed.unlink()  # held the prepared guest's private key
    image.replace(out / f"{kind}.qcow2")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("out", type=Path)
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--runtime", type=Path, help="bundle from argus-guest-runtime-build, for built.qcow2")
    parser.add_argument("--accel", default="kvm")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)

    token, certificate, key = _credentials()
    (out / "guest-ca.pem").write_bytes(certificate)
    (out / "guest-token").write_bytes(token)
    os.chmod(out / "guest-token", 0o600)
    jobs = [("prepared", COMMON + PREPARED, {
        "argus.tgz": _source_archive(), "unit.txt": PREPARED_UNIT.encode(),
        "guest-token.once": token, "guest-cert.pem": certificate, "guest-key.pem": key,
        "publish.txt": PUBLISH_UNIT.encode(),
        "publish.py": PUBLISH.format(fingerprint=certificate_fingerprint(certificate)).encode(),
    })]
    if args.runtime:
        import zipfile

        with zipfile.ZipFile(args.runtime) as bundle:
            entrypoint = json.loads(bundle.read("argus-runtime-manifest.json"))["entrypoint"]
        jobs.append(("built", COMMON + BUILT.format(entrypoint=entrypoint), {
            "runtime.zip": args.runtime.read_bytes(), "optical.txt": OPTICAL_RULE.encode(),
            "startup.txt": USER_STARTUP_UNIT.encode(),
            "unit.txt": BUILT_UNIT.format(entrypoint=entrypoint).encode(),
            "identity.jsn": json.dumps({"runtime_identity": RUNTIME_IDENTITY}).encode(),
        }))
    with ThreadPoolExecutor() as pool:
        for result in [pool.submit(_customize, out, args.base, *job, args.accel) for job in jobs]:
            result.result()
    print(json.dumps({"guests": [job[0] + ".qcow2" for job in jobs], "folder": str(out)}))


if __name__ == "__main__":
    main()
