# Multi-OS Argus Capsules

> **Current state (2027-01-01):** up to version 0.1.12 no Capsule can start, on Windows or on Linux. The repairs are on `main` and come with the next release. They pass on real Hyper-V and KVM hosts with Linux guests ([native checks](https://github.com/Varun-SV/Argus/actions/workflows/capsule-native.yml)). Not tried yet: a Windows guest, and Windows 10 or 11 as the host. See the [issue register](usability-issues.md#state-of-the-items-on-2027-01-01).

PR7 extends the Capsule provider boundary beyond Windows/Hyper-V while keeping the security and transfer invariants established by PR5 and PR6.

## Provider matrix

| Provider | Host | Guest | Isolation | Egress allowlist | Failure retention |
|---|---|---|---|---|---|
| `hyperv` | Windows | Windows | Hyper-V extended ACL + integration-service policy | Yes | Forensic disk/config |
| `libvirt` | Linux | Linux | isolated libvirt network + per-session nwfilter | No (fail closed) | Forensic disk/config |
| `auto` | Windows/Linux | same family as host | selects the matching provider | provider-specific | provider-specific |

For backwards compatibility, omitting `provider` still means `hyperv`. Use `provider: auto` when the same project configuration should choose Hyper-V on Windows and libvirt/QEMU on Linux.

macOS/Apple Virtualization is intentionally **not** implemented in this PR. Unsupported host/provider/guest combinations fail closed rather than silently falling back to local execution.

## Linux provider prerequisites

The first Linux Capsule provider targets local KVM/QEMU managed through libvirt:

- Linux host with hardware virtualization/KVM available;
- `virsh`, `qemu-img`, and the iproute2 `ip` command installed;
- access to the local `qemu:///system` libvirt connection;
- a kernel that hands bridged packets to its packet filter (`net.bridge.bridge-nf-call-iptables=1`). Without it a guest would not be isolated, so Argus stops the Capsule and says so;
- a Linux qcow2 or raw golden image whose architecture matches the KVM host;
- a system-accessible Capsule storage root usable by both the Argus host process and the system QEMU account;
- the secure Argus guest agent configured to start automatically in the test-user session;
- a dedicated guest TLS certificate/private key and one-time bootstrap bearer, as with the Windows secure guest-agent design.

PR7 does not use the Python `libvirt` binding. Host commands are argv-based `virsh`, `qemu-img`, and `ip` invocations and are never composed through a shell.

## Linux configuration

```yaml
execution:
  environment: capsule
  capsule:
    provider: libvirt
    guest_os: linux
    image: /var/lib/libvirt/images/ubuntu-24.04.qcow2
    # Optional. If omitted, libvirt uses:
    # /var/lib/libvirt/images/argus-capsules
    vm_root: /var/lib/libvirt/images/argus-capsules

    guest_transport: https
    guest_ca_cert: /etc/argus/certs/linux-capsule-ca.pem
    guest_port: 8765
    rotate_session_token: true

    network_mode: host_only
    allow_dhcp: true

    libvirt_uri: qemu:///system
    # Optional RFC1918 allocation pool. Argus allocates one free /24 per session.
    # A /24 supports one concurrent Capsule; use a larger pool for concurrency.
    # libvirt_network_cidr: 10.250.64.0/20
    # Optional architecture/machine pins. libvirt_arch must match the host
    # because PR7 domains use KVM rather than cross-architecture emulation.
    # libvirt_arch: x86_64
    # libvirt_machine: pc-q35-9.0
    # On an aarch64 host, Argus defaults the machine to virt and requests EFI.
```

`guest_os`, `libvirt_uri`, `libvirt_network_cidr`, `libvirt_arch`, and `libvirt_machine` are propagated through the normal `.argus/config.yaml` → `load_config()` → execution-environment path. Matching `ARGUS_CAPSULE_GUEST_OS`, `ARGUS_CAPSULE_LIBVIRT_URI`, `ARGUS_CAPSULE_LIBVIRT_NETWORK_CIDR`, `ARGUS_CAPSULE_LIBVIRT_ARCH`, and `ARGUS_CAPSULE_LIBVIRT_MACHINE` environment overrides are also supported.

The bootstrap bearer still comes from `ARGUS_CAPSULE_GUEST_TOKEN`; it should not be stored in project YAML.

### System libvirt storage

`qemu:///system` normally starts QEMU under a dedicated service account such as `qemu` or `libvirt-qemu`. A user-home default like `~/.argus/capsules` is therefore unsafe as a default because home-directory permissions commonly prevent that account from traversing to the overlay.

When `vm_root` is omitted, PR7 uses:

```text
/var/lib/libvirt/images/argus-capsules
```

This keeps Capsule overlays under the system libvirt image hierarchy. The host must provision that directory so the Argus invoking process can create session files and the system QEMU process can traverse/read/write the disk through the host's libvirt ownership, DAC/ACL, and MAC policy. If Argus cannot create the root/session directory it fails before defining a domain and reports a setup error rather than falling back to the user's home directory.

A custom `vm_root` is allowed for sites that intentionally provision equivalent access. In particular, do not point it beneath a mode-0700 user home unless the system QEMU identity has an explicit safe access path.

### Session identifiers

A Capsule `session_id` is part of the provider ownership boundary, not an arbitrary filesystem path. The libvirt provider applies the same shared safe-character policy used by Capsule transfers before it derives resource names or joins the ID beneath `vm_root`:

```text
[A-Za-z0-9_-]{1,64}
```

The value must already be canonical; surrounding whitespace, absolute paths, `/` or `\` separators, `.`/`..` traversal, and other characters outside that set are rejected before provider commands or mutable session storage are created. This prevents a caller-supplied session ID from redirecting creation or recursive cleanup outside the configured Capsule root.

## Disk lifecycle

Argus first asks `qemu-img info --output=json` for the golden image format and accepts `qcow2` or `raw`. Every session then creates:

```text
golden.qcow2 / golden.raw       (read-only authority)
           ↓ backing file
session.qcow2                   (all guest writes)
```

The session overlay, provider XML, and retained forensic metadata live beneath `vm_root/<session-id>`.

Before allocating that session directory, PR7 validates the canonical session ID, requested RFC1918 network pool, any explicitly pinned guest address, host/guest architecture compatibility, golden-image format, and provider resource names. Invalid deterministic configuration is therefore retryable with the same session id and cannot leave an empty session directory that blocks the next attempt.

The golden image is never attached as the writable domain disk. Normal teardown undefines the libvirt domain/network filter, destroys the transient network, and removes the session directory. Failure retention powers the domain off, destroys the transient network, and preserves the defined domain, qcow2 overlay, nwfilter definition, XML files, and `failure-capsule.json` for forensic inspection.

As with secure Hyper-V retention, no new restart bearer or TLS private key is persisted merely to make a failed guest remotely restartable.

### Architecture and aarch64 firmware

PR7 uses libvirt domains with `type="kvm"`; it is not a cross-architecture QEMU emulation provider. `platform.machine()` is normalized independently from `libvirt_arch`, and an explicit architecture pin is accepted only when it resolves to the actual host architecture. A mismatch fails before session storage or VM allocation.

On an aarch64 host, PR7 generates a libvirt domain with EFI firmware autoselection (`<os firmware="efi">`). If no machine is explicitly configured, the provider also selects the QEMU ARM `virt` machine. This avoids pretending that an ARM guest can fall back to PC-style firmware and avoids hard-coding distribution-specific AAVMF/UEFI loader paths into Argus configuration.

Firmware autoselection can create managed libvirt NVRAM. Normal destruction and failed-create rollback therefore use `virsh undefine <domain> --nvram` for aarch64 Capsules so managed EFI state cannot keep the domain defined after teardown. x86_64 domains keep the ordinary `undefine` path.

The host still needs a libvirt/QEMU installation whose domain capabilities provide a suitable EFI firmware implementation for the requested architecture. If firmware cannot be selected, libvirt fails the domain definition/start rather than Argus silently weakening the architecture contract.

## Provider-resource ownership and rollback

Libvirt resource names are derived from a strong hash of the complete Capsule session id rather than a short shared prefix. Before storage allocation, Argus checks that the generated domain, transient network, and nwfilter names do not already exist. A collision is a hard failure; Argus never redefines the existing object.

Creation records ownership after each successful `nwfilter-define`, `net-create`, and domain `define`. PR7 also handles the harder response-loss case: if `virsh` reports an error or timeout after libvirt may have committed the operation, Argus probes the exact generated resource name. A resource that is now present is treated as owned and is included in rollback.

If the reconciliation probe itself fails, ownership is unknowable. Argus then fails closed and **preserves the session storage** rather than deleting XML/overlay files that a possibly-live provider object may still reference. Known-owned earlier resources can still be cleaned up. This trades an explicit manual-recovery condition for avoiding destructive cleanup under uncertainty.

## Network boundary

PR7 creates one transient libvirt virtual network per Capsule. The network XML contains **no `<forward>` element**, which makes it isolated from the physical LAN. Each session receives its own non-overlapping `/24`; inside that `/24`, a fixed DHCP lease uses `.1` for the host bridge and `.2` for the guest:

```text
Linux host
   │
   │ host bridge address (.1)
   ▼
per-session isolated libvirt /24
   │
   ├─ ARP
   ├─ DHCP only
   └─ Argus HTTPS control only
          │
          ▼
      Linux guest (.2)
```

`libvirt_network_cidr` is an **allocation pool**, not one shared per-project guest subnet. The pool must be canonical IPv4 and wholly contained in RFC1918 address space (`10.0.0.0/8`, `172.16.0.0/12`, or `192.168.0.0/16`). Loopback, unspecified, link-local, multicast, carrier-grade NAT, reserved, and other special-use ranges are rejected even when Python's broad `is_private` property would classify some of them as non-global.

Argus divides the pool into `/24` session networks. A configured `/24` therefore allows exactly one concurrent Capsule; a `/23` provides two slots, a `/20` provides sixteen, and the default `10.240.0.0/12` provides 4096. Candidate selection starts at a deterministic session-hash position and probes the rest of the pool if that slot is occupied.

### Host-route exclusion

A free libvirt network name is not enough to prove an address range is safe on the host. Before selecting a Capsule `/24`, Argus also reads `ip -4 route show table all` and treats every explicit IPv4 route except the default route as occupied. This includes physical-LAN prefixes, VPN/tunnel routes, local-address routes, and policy-routing-table prefixes.

A candidate that overlaps any such route is skipped. The host-route set is read again during the final under-lock occupancy check immediately before provider creation. This prevents an Argus connected `/24` from becoming a more-specific route that hijacks traffic which previously followed a corporate/VPN/LAN route. If the configured pool is entirely covered by host routes, allocation fails closed.

Operators should still choose a pool reserved for Argus. The route check is a safety boundary, not a substitute for intentional address planning.

### Atomic Argus subnet allocation

Subnet discovery alone is not a reservation. To prevent two concurrent Argus sessions from both observing the same `/24` as free, the libvirt provider serializes the allocation critical section:

```text
acquire Argus allocation lock
        ↓
scan libvirt networks + host routes
        ↓
choose free /24
        ↓
final occupancy/name checks
        ↓
nwfilter-define
        ↓
virsh net-create
        ↓
release lock
```

A process-local mutex closes thread races. On Linux, a URI-derived lock file in `/tmp` is additionally protected with `fcntl.flock`, so separate Argus processes using the same host account serialize as well. The file is opened without following symlinks when supported and must be a regular file owned by the invoking account with no group/other write bits. If a different account owns that well-known lock file, Argus fails closed instead of proceeding without coordination.

The lock is held until `net-create` succeeds. At that point the live libvirt network itself is the durable reservation visible to the next allocator. If Argus crashes before that point, the operating system releases the advisory lock automatically, so no separate stale subnet-reservation record is required.

While holding the lock Argus enumerates every defined libvirt network with `virsh net-list --all --name`, reads its XML using `virsh net-dumpxml`, and rejects overlapping candidates. A final occupancy check also detects an unmanaged libvirt network or host route that appeared during preparation. Operators should reserve the configured pool for Argus; arbitrary external libvirt actors are outside the Argus allocator lock and must not concurrently allocate from the same address pool.

A full pool fails closed rather than reusing an endpoint.

A per-session libvirt `nwfilter` is attached directly to the guest interface. It allows:

1. ARP in both directions so the isolated bridge can resolve peers;
2. DHCP client/server UDP traffic;
3. host → guest TCP on the configured Argus control port (`NEW,ESTABLISHED`);
4. only the corresponding established guest → host TCP response flow;
5. drops everything else in both directions.

No VNC or SPICE graphics channel is defined by PR7, avoiding a second host→guest control surface.

### Egress

`network_mode: allowlist` and `egress_allowlist` are **not yet supported by the libvirt provider**. Requesting either fails before VM allocation.

This is deliberate: an isolated network plus nwfilter has a clear default-deny contract. PR7 does not approximate Hyper-V's CIDR egress policy with a weaker NAT configuration.

## Guest address attestation

The allocated `/24` gives the guest a fixed DHCP reservation at `.2`. After the domain starts, Argus queries `virsh domifaddr --source lease --full` and waits until libvirt reports that exact reserved IPv4 address before exposing the secure guest client.

If `guest_address` is explicitly configured, it pins the `.2` address of that session's deterministic first `/24` candidate. A mismatched address is rejected before image inspection or mutable storage creation. The selected live subnet is checked again while the allocation lock is held; if the pinned first subnet is occupied, Argus fails rather than silently moving an explicitly pinned endpoint to another `/24`.

Without an explicit `guest_address`, Argus may probe later free `/24`s in the configured pool. In either mode the attested endpoint cannot be redirected to an unrelated host.

## Linux GUI and staged executable testing

Argus's Linux GUI adapter is X11-based. A Linux Capsule intended for desktop GUI tests should run its interactive test session under **Xvfb** (or another intentionally configured local X server) inside the guest.

The libvirt domain itself does not expose VNC/SPICE. The guest agent and the application-under-test share the guest's local display, so screenshots and input stay inside the Capsule.

A golden image can, for example, start an Xvfb-backed user service and then launch:

```bash
python -m argus.capsule.secure_guest_agent \
  --host 0.0.0.0 \
  --port 8765 \
  --token-file /var/lib/argus/guest-token.once \
  --tls-cert /var/lib/argus/tls/guest-cert.pem \
  --tls-key /var/lib/argus/tls/guest-key.pem
```

The bootstrap token and TLS private-key file are consumed from the writable session layer when the secure guest agent starts, matching the PR6 control-plane model.

The transfer protocol intentionally does **not** copy arbitrary host Unix mode bits into the guest. When an authenticated `stage://` target is launched literally on a POSIX guest, the guest agent first resolves the existing target, requires it to remain within the bound Argus workspace and be a regular file, then adds only the owner execute bit (`u+x`). Group/other permissions, setuid, and setgid are not imported. Generic literal adapter targets that do not exist as local POSIX files are passed through unchanged for adapter-specific handling.

## Transfer semantics

The PR5 `staging:` and `collect:` protocol remains provider-neutral. Specs continue to use forward-slash relative paths.

Declarative specs use a conservative portable path subset so a test can move between Windows and Linux without becoming ambiguous. Runtime path helpers also expose explicit Linux/POSIX semantics for provider/guest code where case-sensitive names are required.

All existing transfer properties remain in force:

- project-rooted race-safe source handles;
- bounded 256 KiB chunks;
- 64 MiB per file;
- 256 MiB aggregate transfer/snapshot limit;
- stable guest-side collection snapshots;
- host output-tree pinning;
- transactional collection rollback.

### POSIX artifact output authority

An open POSIX directory descriptor does not prevent another process with sufficient directory permissions from renaming that directory and replacing its old pathname. PR7 therefore does not treat an end-of-transaction inode comparison as the write barrier.

For Linux Capsule collection, Argus first creates/opens every output-directory component relative to an already pinned parent descriptor. The production `GuestAgentClient` path—including `SecureGuestAgentClient`, which subclasses it—then performs every mutable artifact operation relative to those opened descriptors:

```text
pinned parent directory fd
        ↓
os.open(temp, O_EXCL|O_NOFOLLOW, dir_fd=parent_fd)
        ↓
stream + checksum + snapshot recheck
        ↓
os.rename(temp, final, src_dir_fd=parent_fd, dst_dir_fd=parent_fd)
```

Failed temporary writes use `os.unlink(..., dir_fd=parent_fd)`, and transaction rollback removes already committed artifacts through the same pinned parent descriptor. A same-user rename/replacement can therefore make the lexical path fail the final identity check, but it cannot redirect artifact bytes or rollback operations into the replacement tree.

Windows keeps its existing rename-denying handle strategy. Injected non-`GuestAgentClient` compatibility clients retain the historical `Path` API; the secure built-in Linux path never relies on that compatibility fallback.

## Provider capabilities

`CapsuleProviderCapabilities` makes provider differences explicit rather than encoding them in scattered platform conditionals. A provider advertises:

- supported host platforms;
- supported guest OS families;
- secure transport support;
- network-isolation support;
- explicit staging/collection support;
- failure-retention support;
- whether destination-CIDR egress allowlists are implemented.

`SecureCapsuleExecutionEnvironment` treats this descriptor as a security contract, including for an injected extension provider. Injected providers have their advertised host platform checked immediately when the secure environment is constructed. Built-in providers may be constructed on a non-native host for configuration/factory inspection, but **every provider is checked again immediately before `provider.create()`**, so no VM allocation can cross an unadvertised host boundary.

Before allocation, secure transport, network isolation, and explicit staging/collection must all be advertised. If the run requests failure retention, the provider must advertise retention. If the configuration requests egress allowlisting, the provider must advertise egress-allowlist support. A provider with missing or mismatched capabilities is rejected before `create()` is called.

The secure environment also uses the provider contract to resolve `guest_os: auto` and rejects explicit unsupported guest OS selections.

## Validation boundary

Hosted CI can validate provider selection, XML generation, ordering, rollback behavior, path semantics, network-pool and host-route allocation, same-process concurrent allocation, ambiguous-create reconciliation, capability enforcement, staged POSIX execute authorization, descriptor-relative POSIX collection/rollback under directory replacement, aarch64 NVRAM teardown, and simulated libvirt command flows on Ubuntu and Windows runners. The regular CI does not start a real Capsule.

GitHub's `ubuntu-24.04` runners do have KVM. The [native checks](https://github.com/Varun-SV/Argus/actions/workflows/capsule-native.yml) start real Ubuntu guests there whenever a change touches the Capsule code. They cover isolation from the host and the internet, two Capsules side by side, a failed Capsule that is kept and reconnected, and an attempt by the test user to read the new credentials. They run Argus as root and use no desktop guest.

Before claiming hardware-backed Linux isolation, verify the whole list on a real host:

1. the qcow2 overlay boots and the golden image remains unchanged;
2. the system QEMU account can access the configured/default Capsule storage without broadening access to the user's home;
3. concurrent Argus processes using the supported host account receive non-overlapping `/24`s and distinct guest endpoints;
4. a second host account fails closed rather than bypassing the allocator lock;
5. physical, VPN, local, and policy routes overlapping the candidate pool are excluded;
6. special-use/non-RFC1918 pools are rejected before network creation;
7. the isolated network has no physical forwarding;
8. the nwfilter blocks arbitrary guest → host and guest → LAN traffic;
9. only the host can reach the secure guest-agent control port;
10. staging/collection work through the existing guest protocol and staged Linux targets execute after bounded `u+x` authorization;
11. renaming/replacing a Linux artifact parent during collection cannot redirect bytes or rollback into the replacement tree;
12. Linux CLI and Xvfb desktop tests execute inside the guest;
13. an aarch64 golden image boots through libvirt-selected EFI firmware on an aarch64 host;
14. aarch64 teardown removes managed NVRAM with the domain;
15. a mismatched `libvirt_arch` pin fails before VM allocation;
16. normal teardown removes domain/network/filter/session storage;
17. a forced mid-create response loss is reconciled by exact resource name and cleaned up;
18. failed ownership reconciliation preserves session storage for manual recovery;
19. a forced mid-create failure never deletes a pre-existing domain/network/filter;
20. path-like or traversal session IDs are rejected before storage creation;
21. failure retention powers off and preserves forensic disk/config state.
