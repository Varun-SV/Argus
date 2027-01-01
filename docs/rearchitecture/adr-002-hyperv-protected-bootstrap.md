# ADR-002: Protected bootstrap delivery for Hyper-V Capsules

Status: **PROPOSED / OPEN DESIGN. Decision required before P6 starts.** Date opened: 2026-10-07. Option E, a recommendation and the first results from real hosts were added on 2026-12-31. **Nothing is accepted yet; accepting it is the operator's decision.**

Related: [re-architecture specification](specification.md) (§12 phase P6, §17, [Amendment B R-5](specification.md#18-amendment-b--reconciliation-decisions)), [stabilization specification CAP-07 and gate A04](../stabilization-spec.md#4-capsule-setup-and-preflight--arg-02), [ADR-001](tech-stack-decision.md).

Keywords MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Problem

ISO-provisioned Capsules need secret-bearing bootstrap material in the guest: per-generation credentials and TLS trust for the guest agent. CAP-07 allows ISO-provisioned control only when that material reaches the guest in a way the non-admin target user cannot read. The libvirt provider has such a path. Hyper-V has none that Argus accepts. No document designs one yet, although CAP-07, gate A04 and the Linux-on-Hyper-V feature (specification §17) all depend on it.

Facts from the code at `8e7ebe5`:

- `ProviderCapabilities.protected_bootstrap_media` defaults to `False` (`argus/capsule/base.py`, line 51).
- Only the libvirt provider sets it to `True` (`argus/capsule/libvirt.py`, line 63).
- The Hyper-V provider does not advertise it. The guard in `argus/execution/secure_capsule.py` (line 286) therefore rejects ISO-provisioned control on Hyper-V: "ISO-provisioned control is disabled until a protected delivery path is implemented and verified".
- The current Hyper-V bootstrap medium is an NTFS VHDX on a fixed SCSI disk with an ACL that grants access only to SYSTEM and Administrators (`argus/capsule/windows_bootstrap.py`). Nothing verifies on the guest that the target user can read neither the secret files nor the raw medium. For that reason it is **not** accepted as protected.

At `316be2a` (version 0.1.8) these facts are unchanged. Versions up to 0.1.12 cannot start any Hyper-V Capsule at all, for a reason that has nothing to do with this decision ([ARG-24](../usability-issues.md#added-on-2026-12-31), repaired in [PR #57](https://github.com/Varun-SV/Argus/pull/57)).

## 2. Requirements

Any accepted design MUST meet all of these:

1. **CAP-07 access rule.** The non-admin target user cannot read the secret files, and cannot read the raw medium or the block device that carries it.
2. **Guest-side verification.** The guest proves the rule in requirement 1 by attempting the reads as the target user, and the result is recorded in the provisioning or runtime evidence. A host-side assertion alone does not count.
3. **Cleanup fencing.** A failed or uncertain detachment of the medium keeps the existing cleanup uncertainty fencing (CAP-05, CAP-07).
4. **No per-image secrets.** No secret is baked into a golden image; images stay reusable and immutable (PR #27).
5. **Per-generation credentials unchanged.** Fresh credentials and TLS material per Capsule generation, with bearer rotation, exactly as today.
6. **Both guest families.** The design works for Windows guests and for Linux guests on Hyper-V, because [specification §17](specification.md#17-first-feature-after-the-switch-linux-capsules-on-windows-hosts) reuses it.
7. **No early capability flag.** `protected_bootstrap_media` MUST NOT be set for Hyper-V before the guest-side verification of requirement 2 exists and passes natively. Setting the flag, mocking the baseline or bypassing the guard does not count as implementation (CAP-07).

## 3. Candidate options

These are candidates to evaluate. Options MAY be combined. The table is not a ranking; the recommendation is in §3.1.

| Option | How it works | Strengths | Weaknesses and open points |
|---|---|---|---|
| A. Boot-service-only medium, detached before the target session | The medium is attached at boot. A boot-time service running as SYSTEM or root reads it, the host detaches it, and only then does the target session start. The guest then proves the medium and any copied secret files are not readable by the target user. | Closest to today's flow and to the libvirt path. Small change on the host. | Relies on ordering between detachment and target logon. Secrets copied inside the guest still need protection there. Detachment can fail, which triggers fencing (requirement 3). |
| B. One-time enrollment nonce | The medium carries only a short-lived, single-use nonce. The guest agent exchanges it over the control channel for its per-generation credentials, and the host invalidates it on first use. | A leaked medium is worth little once the nonce is used. Combines well with A. | Window between boot and enrollment. Replay and race handling must be designed. The exchange needs a trust anchor for the host. |
| C. vTPM-sealed material | Bootstrap secrets are sealed to the guest's virtual TPM, so only the measured boot path can unseal them. | Strong binding to the VM instance. | Needs a vTPM for every guest, including Linux guests on Hyper-V. Sealing policy and PCR choice per guest OS. More complex provisioning. |
| D. Guest-initiated enrollment over the isolated switch with a pinned host key | The guest agent starts with no secret, connects to the host over the internal switch, and verifies a pinned host public key from the image or the medium. The host then issues per-generation credentials. | No secret on any medium. | The pinned key must itself be delivered with integrity. Network isolation and the extended port ACLs must allow exactly this exchange. Needs an identity proof from the guest. |
| **E. No secret on the medium, guest identity through Hyper-V (recommended, added 2026-12-31)** | B and D combined. The medium carries only public data. The guest makes its own key and publishes the certificate fingerprint through Hyper-V Key-Value Pair Exchange (KVP), which the host reads from that exact VM. Details in §3.1. | Reading the medium gives the target user nothing to steal. Supplies the guest identity that D lacks. No vTPM. One design for Windows and Linux guests. | KVP must stay on until enrollment ends, some seconds longer than today. Needs `hv_kvp_daemon` in Linux guests. TLS in both directions is new code on both sides. The bootstrap schema and the policy version of the runtime bundle go up, so Hyper-V refuses bundles from before the change. Relies on integrity instead of secrecy, so requirement 1 has to be reworded. |

### 3.1 Option E in detail — recommended, not accepted

Option E changes Hyper-V only. The libvirt delivery path stays as it is, so existing Ubuntu images keep working (C-05). No image built by Argus can start on Hyper-V today, so refusing older bundles there takes nothing away.

For each Capsule generation:

1. The host creates a key pair and keeps the private key. The bootstrap medium carries only the Capsule id, the generation, the execution mode, the runtime identity, a random challenge and the host's public certificate.
2. The guest's SYSTEM or root service creates its own TLS key inside the guest. The private key never leaves that service.
3. The service publishes the fingerprint of its certificate, bound to the Capsule id, the generation and the challenge, as a KVP value. On Windows guests that is `HKLM\SOFTWARE\Microsoft\Virtual Machine\Guest`; on Linux guests it is `/var/lib/hyperv/.kvp_pool_1`. The host reads it through WMI from the VM with that exact id.
4. The host connects, accepts only that fingerprint, and proves itself with its own certificate. The guest accepts only the certificate from the medium.
5. The host installs the per-generation session bearer as today, commits the generation, removes the KVP value, turns KVP off and detaches the medium.

What Microsoft's documentation supports ([data exchange](https://learn.microsoft.com/en-us/windows-server/virtualization/hyper-v/integration-services-data-exchange), read 2026-12-31): only an administrator in the guest can change the guest's registry location, and the data travels over the VMBus, not over a network. It also says that values remain until they are deleted. The host therefore MUST reject a value whose challenge or generation does not match, and step 5 removes it. The page states no access rule for the Linux pool files, so on Linux the rule rests on the guest-side test below.

What real hosts have shown so far, in the [native checks](https://github.com/Varun-SV/Argus/actions/runs/52961272210) of [draft PR #47](https://github.com/Varun-SV/Argus/pull/47) on 2026-12-31:

| Shown | Where | Limits |
|---|---|---|
| The host read a certificate fingerprint over KVP from the VM with that exact id, and it was the right one. The guest's standard user could not write the KVP pool. | Hyper-V on Windows Server 2025, Ubuntu guest | A root service in the guest published a fingerprint that was put into the image beforehand. The guest did not make its own key yet, and there was no challenge. |
| A standard user was refused all eight attempts: list the startup disk, read the token, read the key, write to the disk, read the raw volume, read the raw drive, read the service's staged key, write the registry location of KVP. An administrator could open the same raw drive, so the refusals mean something. | Windows Server 2025, with today's startup disk mounted on the host | Not inside a guest, and not from the first moment of a start. |
| The retained-startup attack was refused inside a real guest, while the startup disc was inserted ([details](linux-platform.md#9-testing-and-gates)). | Linux KVM, Ubuntu guest | This is the libvirt delivery path, not option E. It is the Linux half of CAP-07. |

What still has to be proved on a real host:

- The same attack inside a **Windows 11 guest**. This is the open half of CAP-07, and the block on Hyper-V stays until it passes.
- The target user cannot write the medium, the KVP location, or the state and key files of the service, and cannot read the service's private key. The guest tries each of these as the target user, and the result goes into the evidence (requirement 2).
- KVP is off after enrollment, as it is today once the address is known.
- An interrupted enrollment leaves no usable value behind.

A guest administrator could impersonate the agent. That is outside the model today as well, because the target user is never an administrator.

**Wording that would change if E is accepted.** Requirement 1 and CAP-07 ask that the target user cannot read the medium. With E there is no secret to read, so the rule would become: "The bootstrap medium MUST NOT carry a secret, or, if it does, the non-admin target user MUST NOT be able to read it. In both cases the guest MUST prove, by attempting the operations as the target user, that the user cannot write the medium, the control state or the enrollment channel, and cannot read the agent's key material." Until acceptance the present wording stays in force.

**Compared with the others.** A depends on winning a race between detachment and logon. B still puts a usable secret on the medium for a short time. C needs a vTPM and a sealing policy for each guest OS. D leaves open how the host knows that it is talking to the right guest.

## 4. Decision procedure

1. The design is written up from these options and reviewed by the operator.
2. The decision is recorded in this ADR, which changes status from PROPOSED to ACCEPTED, before phase P6 starts.
3. It is implemented and **natively accepted** on a real Hyper-V host, with Windows guests, as part of gate P6 (A04, CAP-07). Linux guests on Hyper-V are accepted with specification §17.5.
4. No capability flag is set before guest-side verification exists (requirement 7).

## 5. Status

**PROPOSED. Decision required before P6 starts. Recommended: option E (§3.1).** Until a design is accepted by the operator, ISO-provisioned control on Hyper-V stays disabled, exactly as today. Accepting option E would settle the design; it would not set `protected_bootstrap_media`, which also needs the proof in a Windows 11 guest.
