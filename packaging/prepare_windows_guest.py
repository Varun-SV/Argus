"""Build the matching offline x64 guest and embed its digest in the desktop executable."""
from __future__ import annotations

import argparse
import hashlib
import platform
import subprocess
import sys
from pathlib import Path


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    if sys.platform != "win32" or platform.machine().lower() not in ("amd64", "x86_64"):
        parser.error("Build on Windows x64")
    output = args.output.resolve()
    output.mkdir(exist_ok=False, parents=True)
    version = "0.1.0-windows.2"
    bundle = output / "windows-guest.zip"
    subprocess.run([sys.executable, "-m", "argus.provisioning.build_guest_runtime", str(bundle),
                    "--runtime-version", version], check=True)
    checksum = hashlib.sha256()
    with bundle.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(block)
    digest = checksum.hexdigest()
    # Compile the pin into the desktop executable. Do not trust a digest
    # delivered in a mutable file next to a user-selected runtime.
    (output / "_argus_guest_pin.py").write_text(
        f"VERSION = {version!r}\nSHA256 = {digest!r}\n", encoding="ascii")


if __name__ == "__main__":
    main()
