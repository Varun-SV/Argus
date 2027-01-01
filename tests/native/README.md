# Prove Capsules on a real machine

One procedure for what a normal test run cannot show. It has two parts, because the second
needs a Windows guest that only exists once [ADR-002](../../docs/rearchitecture/adr-002-hyperv-protected-bootstrap.md)
is decided and built.

GitHub already runs part of this for every pull request that touches the Capsule code
(workflow *Capsule native checks*): a real Hyper-V on Windows Server 2025, real Linux
guests on KVM and Hyper-V, and an Ubuntu image that Argus builds from the official installer.

## Part 1: your Windows PC, about ten minutes

This adds the two things GitHub's machines don't have: Windows 10 or 11 as the host, and its
built-in *Default Switch*. It creates two small virtual machines and a temporary local user
called `argus-native`, and removes them again. It changes no Argus settings.

You need Windows 10 or 11 Pro, Enterprise or Education with Hyper-V turned on, Git and Python 3.10 or newer.

1. Right-click **Start**, choose **Terminal (Admin)**, and check that Hyper-V answers:

   ```powershell
   Get-VMSwitch
   ```

   You should see `Default Switch` with type `Internal`. If the command is unknown, turn on Hyper-V in
   **Turn Windows features on or off** and restart.

2. Get the source and its test tools:

   ```powershell
   git clone https://github.com/Varun-SV/Argus.git argus-check
   cd argus-check
   py -m venv .venv
   .\.venv\Scripts\python -m pip install -e ".[dev,windows]"
   ```

3. Run the checks:

   ```powershell
   $env:ARGUS_NATIVE_CAPSULE = "1"
   $env:ARGUS_NATIVE_SWITCH = "Default Switch"
   .\.venv\Scripts\python -m pytest tests/native/test_hyperv_host.py -v -rA | Tee-Object capsule-check.txt
   ```

4. Read the last line. `5 passed` proves this part. Anything else: keep `capsule-check.txt`, it holds the reason.

If the run is cut off, remove what it left:

```powershell
Get-VM Argus-* | Where-Object Path -like '*argus-native-*' | Stop-VM -TurnOff -Force -Passthru | Remove-VM -Force
Remove-LocalUser argus-native -ErrorAction SilentlyContinue
```

## Part 2: a Windows 11 guest, before the closed gate may open

Gate A04 and CAP-07 need this on a Windows PC, with an image built from your own Windows 11 ISO by
the Rust version. `protected_bootstrap_media` stays false until every line holds, and the results go into the P6 gate report.

1. **Build:** the image builds from the ISO without a key press, and a second build reuses it.
2. **First start:** Windows finishes its own setup before Argus answers. The start is not retried while setup runs.
3. **Two Capsules at once:** different Capsule ids, virtual machine ids, disks and certificates. Neither reaches the other.
4. **Who runs the test:** `whoami /groups` in a test shows `argus-target` without the Administrators group.
5. **Network:** a test cannot open a port on the PC, on your network or on the internet. With one allowed address, only that one opens.
6. **The theft attempt:** a test leaves a program in the user's Startup folder and a scheduled task, then fails. After
   reconnecting, that program ran from the first moment of the next start and tried to list and read the startup disk, its raw
   volume and raw drive, the Argus folder under `ProgramData`, and to write the registry key
   `HKLM\SOFTWARE\Microsoft\Virtual Machine\Guest`. Its log shows attempts, and every one denied.
7. **Old credentials:** the client from before the reconnect is refused.
8. **Clean-up:** after a normal end, a failed start, Ctrl+C and a killed Argus, no virtual machine, disk or mounted drive is left.

`test_capsule_guest.py` already does steps 3 to 7 for Linux guests and is the model for the Windows version.
