# Argus Documentation

Argus is evolving from a single-host autonomous testing tool into a production-oriented testing platform with explicit execution boundaries, disposable virtual-machine Capsules, auditable evidence, and distributed execution.

This directory separates **implemented behavior** from **planned architecture** so users can tell what is available today and what is being designed next.

## Start here

- [Desktop app: project setup, chat, model configuration, and recovery](desktop-app.md)
- [Desktop app: rules for sign-in, history, memory and guest preparation](desktop-app-rules.md)
- [ISO-backed OS provisioning: supported contracts and native validation gates](os-environment-provisioning.md)
- [What Argus is missing: comparison with other tools and ranked gaps](gap-analysis.md)

### Execution environments

Argus separates **how a target is driven** from **where the test executes**.

| Layer | Purpose | Current options |
|---|---|---|
| Adapter | How Argus interacts with the target | `desktop-gui`, `browser`, `cli` |
| Execution environment | Where the adapter and target execute | `local`, `capsule` |

### Recommended production mode: Capsules

For production, destructive, exploratory, or otherwise high-risk testing, use an **Argus Capsule**. A Capsule runs the test inside a disposable VM rather than directly on the operator's interactive host.

> **Current state (2027-01-01):** no Capsule can start in the released Python version, on Windows or on Linux (checked on 0.1.8), and that stays so until a release says otherwise. The test stops with an error; it never runs without the isolation it asked for. The causes are known, and the repairs pass on real Hyper-V and KVM hosts in [draft PR #47](https://github.com/Varun-SV/Argus/pull/47), which is not merged. The Capsule pages of the desktop app on `main` can prepare settings and files, but don't change this. See the [issue register](usability-issues.md#added-on-2026-12-31).

Current providers:

| Provider | Host | Guest | Status |
|---|---|---|---|
| Hyper-V | Windows | Windows | In the code, but cannot start ([ARG-24](usability-issues.md#added-on-2026-12-31)); images built by Argus are also blocked by design ([ADR-002](rearchitecture/adr-002-hyperv-protected-bootstrap.md)); planned for phase P6, unless the operator ships the repairs earlier |
| libvirt/QEMU/KVM | Linux | Linux | In the code, but cannot start ([ARG-19, ARG-20](usability-issues.md#added-on-2026-12-31)); planned for phase P6, unless the operator ships the repairs earlier |
| `auto` | Windows or Linux | matching supported guest | Selects one of the two above |
| Apple Virtualization | macOS | macOS | Not implemented |

Read:

- [Hyper-V Capsules](capsules-hyperv.md)
- [Multi-OS Capsules and Linux libvirt](capsules-multi-os.md)

Capsules provide the production isolation boundary. Their design includes secure guest control, explicit staging and artifact collection, provider capability checks, isolated networking, and optional forensic Failure Capsule retention for supported scripted `argus run` failure paths. Current `argus roam` findings do not trigger the failure-recording lifecycle hook, so roam-triggered Capsule retention is not currently guaranteed.

### Lightweight mode: local execution

`local` remains the compatibility default and is useful for development, quick checks, and environments where virtualization is unavailable.

Local execution is **shared and non-isolated**. On Windows desktop tests, Argus defaults to target-constrained semantic UI Automation rather than intentional host-wide physical mouse/keyboard injection. Legacy physical input exists only as an explicit opt-in and should be treated as a higher-risk mode.

## Architecture shipped through PRs #8–#14

The current execution architecture includes:

1. a centralized action schema and global execution policy;
2. safe semantic Windows desktop input by default;
3. an `ExecutionEnvironment` boundary separating placement from adapters;
4. disposable Hyper-V Capsules;
5. optional forensic Failure Capsule retention for supported scripted `argus run` failure paths;
6. explicit host-to-guest staging and guest-to-host artifact collection;
7. pinned HTTPS control, per-session bearer rotation, network isolation, and Hyper-V side-channel restrictions;
8. provider-aware multi-OS Capsules with Linux libvirt/QEMU/KVM support.

These parts are in the code today, but no Capsule can start (see above), so points 4 to 8 don't work end to end. Failure Capsule retention should not be inferred for execution paths that do not currently call the failure-recording hook, including `argus roam` findings.

## Next architecture

These specifications describe the layers above Capsules. Each one states what is implemented:

### [ATES — Argus Test Evidence Specification](ates.md)

ATES is the **implemented canonical evidence authority** for Argus runs. ATES v0.1 includes durable ordered events, runtime lifecycle evidence, durable action dispatch, evidence privacy, protected artifacts, transactional finalization, manifests/verification, derived reports, requirement traceability, and approval/audit records.

**Status: ATES v0.1 implemented.**

### [Argus Fleet](fleet.md)

Argus Fleet extends the existing Capsule boundary across physical machines. Modules for Node enrollment and identity, signed heartbeats and capability advertisements, clock assessment, durable placement and fencing, Node execution, and ATES transport are implemented and tested. The network channel, the Control Center and Node programs, commands and screens are not.

**Status: building blocks implemented; not usable yet. A read-only view of runs on several PCs ([observed runs](fleet.md#observed-runs)) is proposed to come first, with its [formats and rules](fleet-monitoring.md), as phase [P7a](rearchitecture/specification.md#195-p7a-the-view-of-several-pcs-earlier-than-the-rest-of-fleet) of the Rust version.**

### [Trusted verdicts](trusted-verdicts.md) and [recorded steps](recorded-steps.md)

Up to 0.1.8 a plain-language step passed when the model said so. Since PR #44 such a step is reported as unproven. Trusted verdicts requires an independent check, lets Argus show that a test can fail, treats application content as untrusted, and adds signed result packages. Recorded steps replays a proven step without the model.

**Status: draft specifications for review. The first part fixes a critical defect (ARG-14) and is on `main` (PR #44). The evidence reports show unproven steps too, by Part 1 of the [ATES additive-fields amendment](rearchitecture/ates-additive-fields.md); its Part 2, new fields in the evidence, is proposed.**

### [Environment Matrix and adaptive VM test lab](environment-matrix.md)

Environment Matrix is a **planned** layer that will expand one test plan across multiple immutable OS images and virtual hardware configurations, schedule disposable Capsules according to available local/Fleet capacity, and aggregate one canonical ATES Run per case.

**Status: planning only. PR #27 and PR #28 are merged. Implementation starts after G-SWITCH, on the Rust core, once the stabilization acceptance gates are met and the plan is reconciled with the Rust APIs and Fleet contracts.**

### [Stabilization and operator acceptance](stabilization-spec.md)

The [usability issue register](usability-issues.md) tracks configuration, Capsule, Chrome, interactive CLI, browser/Roam and generated-test gaps. The draft specification defines fixes and acceptance gates before implementing the Environment Matrix, while preserving the approved desktop design and existing isolation/evidence contracts.

The [reproduction results](reproduction-results.md) document confirmed defects, verified evidence and the blocked native acceptance work.

**Status: draft specification and diagnostic results; no runtime behavior added.**

### [Re-architecture: Rust + Tauri 2](rearchitecture/specification.md)

Argus will be rebuilt as a Rust workspace with a Tauri 2 desktop app, keeping every existing capability ([parity inventory](rearchitecture/parity-inventory.md)), the PR #28 design (or the larger app of December 25, which is on `main` since 2027-01-01; decision [D-1](rearchitecture/specification.md#202-decision-d-1-which-app-the-rust-version-keeps) is open), `pip install argus-app-testing` (native binaries in platform wheels plus the documented Python API) and the `.argus/`, ATES and Fleet formats. `argus serve` will use the same UI as the desktop app. The decision, the measurements behind it and the options considered are in [ADR-001](rearchitecture/tech-stack-decision.md). The stabilization issues above become acceptance gates of the new implementation. Linux hosts, adapters, Capsules and packaging are specified in the [Linux platform specification](rearchitecture/linux-platform.md). The first feature planned after the switch is Linux Capsules on Windows hosts through Hyper-V ([specification §17](rearchitecture/specification.md#17-first-feature-after-the-switch-linux-capsules-on-windows-hosts)). Protected bootstrap delivery on Hyper-V, which native Capsule acceptance needs, is an open design in [ADR-002](rearchitecture/adr-002-hyperv-protected-bootstrap.md); it must be decided before Capsule phase P6 starts. The operator's reconciliation decisions are recorded as [Amendment B](rearchitecture/specification.md#18-amendment-b--reconciliation-decisions). Phase P0 status, including what remains blocked, is in the [P0 gate report](rearchitecture/p0-gate-report.md); the wheel layout is in the [P0 packaging findings](rearchitecture/p0-packaging-findings.md).

**Status: accepted direction; specification draft for review. No runtime change yet. The Python release line remains the shipped product until the switch gate and receives only critical fixes: security vulnerabilities and defects that can produce a false pass or wrong verdict. Backported so far: authentication for `argus serve`, the browser typing false success (ARG-06), passes on the model's word alone and checks that don't wait (ARG-14, ARG-15), the redirect of Capsule control to another address (ARG-21), and verdicts on Windows consoles with an older encoding (PR #49). Two exceptions were made by the operator: interactive command-line sessions (PR #38), and the desktop app of December 25 (PR #52 and #53, on `main` and not published yet). The operator decided on 2026-12-31 that new features are built in the Rust version ([Amendment C](rearchitecture/specification.md#19-amendment-c--rust-first)).**

### [Release engineering](releasing.md)

Argus CI now validates Windows, Linux, and macOS across x64/ARM64 where supported. Production releases build Windows portable/EXE/MSI packages, a macOS universal2 app/DMG, Linux AppImage/DEB/RPM/Arch packages, and Python distributions from the same tagged source.

**Status: automated cross-platform packaging/release pipeline.**

## Architectural direction

```text
Argus Control Center
        |
        v
Argus Node Agent                     (Fleet; design, see fleet.md)
        |
        v
ExecutionEnvironment
    |           |
    |           +--> Capsule
    |                  |
    |                  v
    |              Guest Agent
    |                  |
    |                  v
    |               Adapter
    |
    +--------------> Local
                       |
                       v
                    Adapter

Every execution
        |
        +--> ATES canonical evidence
                 |
                 +--> reports / audit
                 +--> Fleet aggregation
                 +--> future read-only Observer
```

## Principle

Argus should make three concerns independent:

1. **Test specification** — what should be tested.
2. **Execution specification** — where and under which isolation policy it may run.
3. **Evidence specification** — what Argus must prove happened.

Keeping those layers separate lets the same test run locally, in a Capsule, or eventually across a Fleet without changing the meaning of the test itself.
