# OS environment provisioning

Argus builds immutable OS images from operator-supplied installation media, then
runs the existing Capsule runtime from those images. Provisioning is a host-side
build step; it does not create a second VM execution path. The current providers
are Hyper-V on Windows and system libvirt/QEMU on Linux, both for x86_64 guests.

> **Windows is currently blocked from production publication and Capsule
> startup.** Capsule bootstrap media carries a fresh generation bearer and TLS
> key. A native NTFS VHDX delivery path now replaces the readable bootstrap DVD.
> Its volume root and payload have protected ACLs granting only SYSTEM and
> administrators access, and the guest rejects optical/removable media, broad
> ACLs, and ambiguous media. This boundary has not yet passed the required
> native retained-startup attack test, so the Windows provider's
> `protected_bootstrap_media` capability remains false. Provisioned Windows
> Capsule preparation fails closed before exposing the media, and a Windows
> image build is refused before it installs anything. Do not treat the Windows
> runtime image path as complete or reconnectable. The gate can change only
> after native protected delivery is verified, including the
> retained-startup attack test described below.
>
> **Linux image builds** could not finish up to version 0.1.12, because the
> baseline starts real Capsules and none could start. The repairs are on `main`
> ([state](usability-issues.md#state-of-the-items-on-2027-01-01)).

An environment definition pins the source ISO, virtual hardware, installation
policy, and offline Argus guest runtime. Its content identity includes the ISO
digest, runtime bundle digest and policy versions, and image-construction policy.
Local file paths and secret references are locators and are excluded from that
identity. The derived-image manifest separately binds the environment and
definition digests, provider, image format and digest, and successful ATES
provisioning evidence. Before reuse, Argus verifies the manifest, image bytes,
and evidence. A stale or invalid cache entry is rejected, not silently reused.

## Build the offline guest runtime

Build on a native Windows or Linux x86_64 host with the target platform's
approved Python dependencies and PyInstaller already installed. The script
does not install dependencies or download browser engines. Linux builds should
use a distribution ABI compatible with the target Ubuntu guest. The output path
must not already exist.

```sh
argus-guest-runtime-build dist/argus-guest-win.zip --runtime-version 0.1.0
```

The command is included in installed wheels. Install the `guest-runtime-build`
extra in the approved build environment for PyInstaller. The equivalent module
command is `python -m argus.provisioning.build_guest_runtime`; source checkouts
also retain `python -m scripts.build_guest_runtime` for compatibility.

Run the same command on Linux to build the Ubuntu runtime. The command freezes
the guest driver and installed Argus adapters into an offline bundle and prints
JSON containing its SHA-256, target OS/architecture, runtime version, and
bootstrap policy versions. Copy the digest and bundle path into the matching
environment definition. Runtime bundles are platform-specific; do not reuse a
Windows bundle for Ubuntu or vice versa.

The current bootstrap-service and runtime-installation policies are v2. Rebuild
older bundles and environments; an explicitly pinned v1 policy is rejected,
including when selecting a previously published image. This prevents an older
Ubuntu image without optical-device isolation from being reused under the new
control contract.

## Define and build an environment

This Windows definition documents the intended contract and offline runtime
bundle inputs. It is not currently publishable or usable for Capsule startup
because of the bootstrap-media block above. Use an ISO digest computed from the
exact licensed media you supply.

```yaml
schema_version: argus-environment-v1
name: win11-lab
source:
  kind: installation_media
  media_type: iso
  path: C:/isos/Win11_English_x64.iso
  sha256: <64-character-iso-sha256>
  architecture: x86_64
machine:
  architecture: x86_64
  cpu_count: 4
  memory_mb: 8192
  firmware: uefi
  secure_boot: true
  tpm_version: "2.0"
  disk_size_gib: 64
  disk_bus: scsi
  network_mode: host_only
installation:
  unattended: true
  edition: professional
  update_policy: manual
  target_os: windows-11
  target_release: 24H2
guest_runtime:
  bundle_path: dist/argus-guest-win.zip
  runtime_bundle_sha256: <digest-from-build-script>
  runtime_version: 0.1.0
  target_os: windows-11
  target_architecture: x86_64
```

Load definitions with `load_environment_definition(path)`. The following
shows the provider and plan API shape for a Windows build; with the current
provider security capability it is refused before anything is installed:

```python
from argus.capsule.base import CapsuleSettings
from argus.provisioning import (
    HyperVProvisioner, build_provisioning_plan, load_environment_definition,
)

definition = load_environment_definition("environments/win11.yaml")
baseline = CapsuleSettings(
    provider="hyperv", guest_os="windows", switch_name="Argus-Internal",
    guest_transport="https", network_mode="host_only",
)
provider = HyperVProvisioner(
    switch_name="Argus-Internal", baseline_settings=baseline,
)
plan = build_provisioning_plan(
    definition, provider.capabilities(), output_format="vhdx",
    cache_root="images", evidence_root="provisioning-evidence",
)
# Currently refused: the finished image could not start as a secure Capsule.
result = provider.provision(definition, plan)
```

`HyperVProvisioner` accepts an optional `baseline_settings` argument for a real
secure baseline Capsule, but Windows publication remains blocked until the
protected-media path is natively verified.
`LibvirtProvisioner(network_name=..., qemu_group=...)` has the corresponding API
and accepts `baseline_settings`. Libvirt advertises `protected_bootstrap_media=True` after
the Ubuntu seed removes supplementary target groups and installs a polkit rule
denying udisks2 actions to the `argus` user. The retained-startup attack test passed
on a real KVM host on 2026-12-31 with the repaired provider
([native checks](https://github.com/Varun-SV/Argus/actions/runs/52961272210)). That guest was
Ubuntu's own cloud image with the same runtime, startup service and device rule. The test is
still required on an image that Argus built from an ISO, and on Ubuntu Desktop. A udev rule also removes optical and SCSI-passthrough `uaccess`
tags before logind grants desktop access and fixes their ownership/mode to
root-only. Guest intake rejects exposed block devices before mounting them.
The providers need the matching host, hypervisor tools, private
host-only network, and licensed ISO. Libvirt also requires an active non-forwarding system network, local
`virsh`/`qemu-img`, a QEMU group shared with Argus, and a cache root whose
ancestors that group can traverse. Provider capability checks fail closed on
unsupported firmware, disk bus, network, security, or image format.

Hyper-V installer cleanup distinguishes an absent VM from a failed ownership
query. It enumerates VMs with errors enabled, requires an unambiguous matching
private configuration path before claiming a partially created VM, and verifies
absence after removal. Query failures, unexpected ownership paths, and incomplete
removal retain the private workspace as uncertain and prohibit publication.

Attended installation (`unattended: false`) is rejected before creating an
installer VM. It does not install the verified runtime and bootstrap service
required for publication. Use the supported unattended profiles.
Unattended Windows profiles target Windows 11 23H2/24H2 Home (EditionID
`Core`), Professional, Education, Enterprise or Enterprise Evaluation,
UEFI and the provider's supported Secure Boot/TPM contract. Each profile
requires matching installation media and rights. Home N and Single Language
are distinct images. The desktop app checks the exact image name, edition ID,
release, architecture and default language before guest preparation.

The desktop can save a setup draft and create a guest support ISO without
starting Windows Setup. An installation with explicit consent uses the existing
Hyper-V installer in a separate private workspace. It creates no bootstrap
credentials, publication manifest, cache binding or live Capsule. The
`guest.vhdx.pending` file is unverified and cannot be used as a virtual disk
in the desktop runner. Production publication and control still require the
native validation described above.

The Ubuntu profile selects a pinned server or desktop source, requires a specific
release/flavor, `update_policy: latest`, and an explicit host-reachable apt
mirror. The publishable Ubuntu runtime-backed profile creates a locked target account
and writes a locked password (`!`) in the production seed; it does not require
or embed a reusable account password/hash in the seed or base image.
Compatibility answer-only generation can still use `installation.credential_ref`
with a SHA-512 crypt value. The seed and temporary installer resources are
removed after installation.

The installer gets network settings for any wired card (`en*`), because a Capsule has other
devices than the machine that was installed, so its card has another name.

The unattended installers prepare the OS-specific runtime and generalization
steps. Windows stages the runtime under ProgramData, configures the bootstrap
service and first-Capsule specialization, and invokes Sysprep. These steps do
not make Windows publication or startup production-ready: the provider still
fails the protected-bootstrap-media capability gate. Ubuntu installs a systemd
bootstrap service, locks the target account, strips supplementary target-user
groups, denies that user udisks2 actions with a polkit rule, and removes
clone-specific machine/cloud-init state. Ubuntu Desktop also configures its
target desktop session for the baseline. Runtime bundle verification,
installation, generalization, baseline, or cleanup failure blocks publication.
If provider cleanup cannot be confirmed, Argus retains the private workspace
for recovery rather than publishing an uncertain image.

Provisioned guests currently require `guest_port: 8765`, matching the installed
service and Windows firewall policy. Custom ports are rejected before Capsule
allocation; manually prepared development guests retain their existing options.

For provisioned libvirt Capsules, set `capsule.libvirt_qemu_group` to the trusted
host group containing the system QEMU service account. Only Argus and that
service account should belong to this group. The provisioning baseline inherits
`LibvirtProvisioner.qemu_group` when its Capsule settings omit the group. Install
the host `setfacl` tool. Keep `vm_root` in the provider's system image hierarchy
or operator-prepared equivalent with QEMU-traversable ancestors. The per-Capsule
directory must be owned by Argus and not writable by group/other.

The controller's bootstrap attempt directory remains private. Only the rendered
ISO is placed in the Capsule's `bootstrap-media` directory: Argus has full access,
the QEMU group has traversal and ISO read access, and other host users have none.
Inherited/default ACLs are removed before this grant. These permissions do not
relax the Ubuntu guest's root-only block-device and target-user restrictions.
Native QEMU access and the denial inside the guest passed on a real KVM host in the
same checks, with Argus running as root. Acceptance without root is still open. A cleanup failure must preserve possibly attached media for recovery.

## Use a published image from config

Provisioning and runtime image selection are separate steps. The following
config asks Argus to load a previously published image from its verified cache;
it does not start an installation build. The environment definition, image cache,
and evidence paths are resolved from the project directory. `control_root` is
resolved from the process working directory, so use an absolute path when
Argus may be started from different directories.

```yaml
execution:
  environment: capsule
  capsule:
    provider: libvirt
    libvirt_qemu_group: libvirt-qemu  # use this host's actual system QEMU group
    environment_definition: environments/ubuntu.yaml
    image_cache_root: images
    provisioning_evidence_root: provisioning-evidence
    image_format: qcow2
    control_root: .argus/capsule-control
    default_execution_mode: isolated
    allowed_execution_modes: [isolated, shared_user]
    allow_llm_mode_change: false
    failure_allow_reconnect: true
    failure_allow_llm_reconnect: false
    retain_on_failure: true
```

Argus loads the definition, recreates the deterministic plan, verifies the
published image and its ATES evidence, then binds the verified image, runtime,
and machine contract into `CapsuleSettings`. A missing cache entry or invalid
evidence is an error; run the build API first. In provisioned mode the image is
selected by the definition/cache and cannot be replaced with a per-session
image. `capsule_overrides` in `ArgusConfig.make_execution_environment` permits
only `provider` and `retain_on_failure`; a provider override still has to match
the verified image contract. Keep the host's allowed execution modes and
failure policy authoritative.

Omitted `cpu_count` and `memory_mb` values come from the immutable environment
definition. Explicit configuration or environment-variable values must match
that contract. Manually prepared guests retain the defaults of two CPUs and
4096 MiB when these settings are omitted.

On libvirt, provisioned Capsules use persistent network definitions so retained
VMs can restart after a host or libvirt restart. Reconnect starts an inactive
owned network; final destruction removes its definition. Retained metadata
updates preserve the Capsule directory's QEMU traversal permissions. Before
publication, the image directory loses group write access and both image and
manifest become read-only.

This runtime example is for a Linux/libvirt definition and cache. A Windows
definition can be parsed and its runtime bundle verified, but the current
Hyper-V provider's false protected-media capability prevents secure Capsule
preparation and therefore prevents both real baseline publication and normal
Windows provisioned execution.

Provisioned Capsules use pinned HTTPS bootstrap and per-generation credentials;
they do not read the legacy static guest token or CA settings. The host
`control_root` stores durable Capsule ownership and generation state and should
be writable only by the Argus account. If a retained Failure Capsule must be
reconnected after an Argus process restart, create an idle provisioned
controller and call `restore_failure(metadata_path)` with its retained
`failure-capsule.json`. The durable control registry, provider resource, disk,
environment, and image identities must still agree; metadata alone never
grants ownership.

`reconnect_failure(execution_mode=..., requested_by_llm=...)` reconnects the
same retained VM and disk with a new generation and fresh session/TLS/bearer
material only when the selected provider advertises protected bootstrap media.
`transition_execution_mode(execution_mode, requested_by_llm=...)` has the same
provider requirement. Both operations stop the VM before establishing a new
generation, so the old authority is fenced. Neither operation makes the current
Windows provider usable: its capability gate prevents bootstrap preparation.
Linux worker cleanup signals the process group; a daemon that escapes that
group may survive the signal, so provider VM power-off/destroy is the final
fence on reconnect and mode change.

## Baseline and acceptance status

Before publication, ATES boots two separate disposable child Capsules from the
candidate image and validates the runtime identity, OS release/edition or
flavor, requested packages, generation, and fresh TLS/session/bearer digests.
It also invokes `whoami` on Windows or `id -un` on Ubuntu and checks that the
worker is a non-administrator/non-root user. Ubuntu Desktop additionally must
report desktop readiness. Agent readiness polls for the target desktop within
the configured agent timeout. The two children are torn down before the image
is published; preparation rollback or teardown uncertainty blocks publication,
preserves the recovery workspace, and leaves ATES unfinalized.

An Ubuntu 24.04 server image was built from the official installer in the desktop app's own
way on a real KVM host on 2027-01-01, passed this baseline, and a Capsule made from it ran a
command as the locked `argus` account
([native checks](https://github.com/Varun-SV/Argus/actions/workflows/capsule-native.yml),
job *Ubuntu image from its installer*). An Ubuntu Desktop image has not been built yet.

Static checks and mocked provider tests do not establish live host acceptance.
Release acceptance requires successful installation, generalization, baseline,
and reuse on supported live Hyper-V/Windows and libvirt/QEMU/Ubuntu hosts; a
Windows run remains blocked until protected delivery is natively verified. On both
providers, perform a retained-startup attack test: while bootstrap media is
still attached during startup, execute as the target user and verify it cannot
read the fresh bearer or TLS private key before the host detaches the media.
For Ubuntu, inspect udev tags and effective ACLs after first boot and after media
reattachment: optical `/dev/sr*` and matching SCSI passthrough `/dev/sg*` nodes
must remain root:root with mode 0600 and no active-user read grant. Verify the
root bootstrap service still consumes the media successfully.
Also require Windows foreground-input comparison and CI coverage for the
supported build/runtime paths. Record host/provider, media and runtime digests,
and evidence with each live acceptance run. Operating-system media, licensing,
activation, and network availability remain the operator's responsibility.

### Native Windows media boundary check

On a dedicated elevated Windows host with Hyper-V and the Windows dependencies,
the opt-in test below creates and host-mounts a temporary NTFS VHDX. It checks
privileged access, impersonates an existing dedicated non-admin test account,
and requires file reads/writes and raw volume/disk reads to be denied. It does
not create accounts, persist their passwords, or enable production control.
Supply the account in `ARGUS_BOOTSTRAP_TEST_USER` and its password securely in
`ARGUS_BOOTSTRAP_TEST_PASSWORD`; neither is passed to PowerShell. Set
`ARGUS_NATIVE_BOOTSTRAP_TEST=1`, then run:

```powershell
python -m pytest -q tests/test_windows_bootstrap_media.py -k native_ntfs
```

A passing host-media test is only one gate. Still verify consumption by the
guest's SYSTEM bootstrap service and denial to retained `argus-target` startup
code on the same Hyper-V VM during both initial boot and reconnect, including
fresh credentials, generation fencing, and confirmed disk detachment. Windows
production capability remains disabled until that full native acceptance passes.
