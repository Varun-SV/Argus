# Argus

[![CI](https://github.com/Varun-SV/Argus/actions/workflows/tests.yml/badge.svg)](https://github.com/Varun-SV/Argus/actions/workflows/tests.yml)
[![Release](https://img.shields.io/github/v/release/Varun-SV/Argus?display_name=tag)](https://github.com/Varun-SV/Argus/releases/latest)

**Argus** is an autonomous application testing tool that uses multimodal LLMs to test desktop GUIs, web applications, CLI tools, and scripts the way a real user would: observe the application, decide what to do, act, and verify the result.

**No brittle selectors. No test scripts for every interaction. Describe the behavior you want to validate.**

**Latest packaged release:** [download desktop apps and installers](https://github.com/Varun-SV/Argus/releases/latest). The release badge above always reflects GitHub's current published release.

```text
$ argus run checkout.test.yaml

Argus v0.1.0 · provider: ollama:gemma3:4b

Running checkout.test.yaml…
  ✓  Type 'hello from argus' into the editor          2.31s
  ✓  text_visible: 'hello from argus'                  0.12s
  ✓  Open the File menu                                1.08s
  ✓  element_exists: {name: Save, control_type: MenuItem}  0.09s

4 passed · 0 failed · 0 skipped · 3.6s · 1840 tokens · exit 0
```

## Production architecture: Argus Capsules

Argus now separates **how a target is driven** from **where it executes**.

```text
Runner / Roam
     |
     v
ExecutionEnvironment
   |            |
   |            +---- CapsuleExecutionEnvironment
   |                       |
   |                       v
   |                  Capsule provider
   |                  (Hyper-V/libvirt)
   |                       |
   |                       v
   |                  Guest adapter
   |
   +---- LocalExecutionEnvironment
                |
                v
             Adapter
```

### Capsules — recommended for production

Use a **Capsule** for production, destructive, exploratory, or otherwise high-risk testing. Capsules execute inside disposable virtual machines and preserve the isolation boundary between Argus-driven input and the operator's desktop.

> **Current state (2027-01-01):** up to version 0.1.12 no Capsule can start, on Windows or on Linux. The repairs are on `main` and come with the next release. They pass on real Hyper-V and KVM hosts with Linux guests ([native checks](https://github.com/Varun-SV/Argus/actions/workflows/capsule-native.yml)). Not tried yet: a Windows guest, and Windows 10 or 11 as the host. See the [issue register](docs/usability-issues.md#state-of-the-items-on-2027-01-01).

Capsule providers in the code:

| Provider | Host | Guest | Notes |
|---|---|---|---|
| Hyper-V | Windows | Windows | Secure disposable Generation-2 VM sessions |
| libvirt/QEMU/KVM | Linux | Linux | Isolated KVM sessions with qcow2 overlays |
| `auto` | Windows/Linux | supported matching guest | Selects the host-appropriate provider |

Current Capsule architecture includes:

- pinned HTTPS guest control for production mode;
- bootstrap-to-random per-session bearer rotation;
- isolated networking and fail-closed provider capabilities;
- explicit host-to-guest staging and guest-to-host artifact collection;
- optional forensic **Failure Capsule** retention on supported scripted `argus run` failure paths;
- no silent fallback to local execution when Capsule requirements cannot be met;
- Hyper-V and Linux libvirt/QEMU/KVM providers.

See the [Argus documentation hub](docs/README.md), [Hyper-V Capsule guide](docs/capsules-hyperv.md), and [multi-OS Capsule guide](docs/capsules-multi-os.md).

### Local — lightweight mode

`local` remains the compatibility default. It is useful for development, quick checks, and machines where virtualization is unavailable, but it is a **shared, non-isolated execution environment**.

On Windows desktop tests, Argus defaults to target-constrained semantic UI Automation rather than intentionally injecting host-wide physical mouse and keyboard input. Legacy physical input is available only through explicit opt-in and should be treated as a higher-risk mode.

> **Important:** "Capsules are recommended for production" is product guidance. Existing configurations continue to default to local execution for compatibility.

---

## Why Argus?

| Traditional automation | Argus |
|---|---|
| Brittle XPath/CSS selectors | Natural language + structured observations |
| Breaks on ordinary UI changes | Can adapt based on what the application currently shows |
| Platform-specific interaction code | One test format across supported adapters |
| Exploratory testing is mostly manual | `argus roam` autonomously explores and records findings |
| Test driver often shares the operator environment | Production tests can run inside disposable Capsules |
| Remote AI action can become host-wide input | Windows local desktop mode defaults to semantic, target-constrained execution |

---

## Install

### Desktop downloads

Each production release publishes native desktop packages from the same tagged source tree.

| Platform | Architectures | Packages |
|---|---|---|
| Windows | x64, ARM64 | portable ZIP, setup EXE, MSI |
| macOS | universal2 (Intel + Apple Silicon) | app ZIP, DMG |
| Linux | x86_64, ARM64 | AppImage, DEB, RPM, Arch `.pkg.tar.zst` |

[**Download the latest packaged release →**](https://github.com/Varun-SV/Argus/releases/latest)

> **Windows on ARM:** the desktop app in the ARM64 packages does not open up to version 0.1.12 ([ARG-34](docs/usability-issues.md#added-on-2027-01-01)). The command line in them works.

> **Portable ZIP for Windows, up to version 0.1.12:** after a normal download the app shows only an error ([ARG-35](docs/usability-issues.md#added-on-2027-01-01)). Use the setup EXE or the MSI, or open the properties of the ZIP and tick **Unblock** before you unpack it. This is repaired on `main`.

> **Signing status:** Windows packages are not yet Authenticode-signed. The macOS app is ad-hoc signed but is not Apple Developer ID signed or notarized because the project does not currently have those signing credentials. Release workflows still publish SHA-256 checksums and GitHub build-provenance attestations.

### Python package

```bash
# Core
pip install argus-app-testing

# Windows desktop GUI
pip install "argus-app-testing[windows]"

# Browser (Playwright)
pip install "argus-app-testing[browser]"
playwright install chromium

# Linux GUI (X11/Xvfb)
pip install "argus-app-testing[linux]"

# Web dashboard
pip install "argus-app-testing[serve]"

# Everything
pip install "argus-app-testing[all]"
```

Requires **Python 3.10+**. For local LLM inference, install [Ollama](https://ollama.com) and pull a compatible model, for example:

```bash
ollama pull gemma3:4b
```

Capsule execution additionally requires a prepared virtualization host and golden guest image. Start with the [Capsule documentation](docs/README.md#recommended-production-mode-capsules) rather than assuming a VM can be created from the Python package alone.

---

## Quick start

```bash
argus init                               # scaffold .argus/
argus providers                          # check provider and vision support
argus run                                # run every .argus/*.test.yaml
argus run checkout.test.yaml --dry-run   # preview without execution
argus watch                              # re-run on test-file changes
argus roam "notepad.exe" --minutes 5
argus roam "http://localhost:3000" --adapter browser --minutes 10
argus roam "my-script.sh" --adapter cli
argus serve                              # dashboard
argus tokens                             # cumulative token usage
argus report                             # run history
argus gui                                # native desktop app
```

In the desktop app, open a project folder and choose **Set up this project**, then **Run smoke test** to check local execution and evidence without a model call. Use **Tests** to create and edit tests, **Roam** to explore a target, and **Settings** to configure providers, Chromium, project defaults, and Capsule images.

Ask in your own words ("run checkout in a Capsule", "roam http://localhost:3000 for 5 minutes", "write a test for the login page") or use slash commands such as `/run`, `/roam`, `/write`, `/evidence` and `/help`. Slash commands skip the model-based intent routing that free text goes through. Commands that need a model still use it: `/write` and `/explain` call your provider, and `/run` and `/roam` use it for natural-language steps. Run settings in free text (Local or a Capsule, memory, duration) are read from your own words; to roam a command that has arguments, quote it: `roam "python tool.py --flag" in a Capsule for 5 minutes`.

See the [desktop app guide](docs/desktop-app.md) for the test editor, project settings, and recovery. Building ISO-derived images requires the host resources listed in the [OS provisioning guide](docs/os-environment-provisioning.md). Windows ISO builds remain blocked pending native validation of protected Hyper-V bootstrap.

---

## Adapters versus execution environments

These concepts are intentionally separate.

### Adapter = how Argus interacts

- `desktop-gui`
- `browser`
- `cli`

### Execution environment = where it runs

- `local` — lightweight/shared
- `capsule` — isolated VM execution; recommended for production

That separation lets the runner and test specification stay mostly independent of the virtualization provider.

---

## Writing tests

Tests are YAML files in `.argus/`, mixing **natural-language steps** with **structured assertions**. Natural-language actions use the model; supported assertions execute deterministically.

### Desktop GUI

```yaml
name: Notepad smoke test
target:
  adapter: desktop-gui
  launch: notepad.exe
retries: 1

steps:
  - "Type 'hello from argus' into the editor"
  - assert:
      text_visible: "hello from argus"
  - "Open the File menu"
  - assert:
      element_exists:
        name: "Save"
        control_type: MenuItem
  - assert:
      window_title_contains: "Notepad"

teardown:
  - close
```

### Browser

```yaml
name: Homepage loads
target:
  adapter: browser
  launch: "https://example.com"

steps:
  - "Check that the page loaded"
  - assert:
      page_title_contains: "Example"
  - assert:
      url_contains: "example.com"
  - "Click the first link"
  - assert:
      url_contains: "iana.org"

teardown:
  - close
```

### CLI / shell

```yaml
name: Script returns zero
target:
  adapter: cli
  launch: "python my_script.py --check"

steps:
  - assert:
      exit_code_is: 0
  - assert:
      stdout_contains: "OK"
```

Supported assertions include `text_visible`, `window_title_contains`, `element_exists`, `process_running`, `dialog_open`, `stdout_contains`, `stderr_contains`, `exit_code_is`, `url_contains`, and `page_title_contains`.

### What a pass means

The model that carries out a sentence also says whether it worked. Argus does not take its word for it:

- **Proven:** one or more asserts directly after the sentence, and all of them held.
- **Unproven:** nothing but the model's own report says the sentence worked.

`verdicts.policy` in `.argus/config.yaml` decides what an unproven sentence does to the run:

| Policy | A run with an unproven sentence |
|---|---|
| `strict` | Does not pass. It ends as an error, exit code 2, and says how many sentences are unproven. New projects start with this. |
| `report` | Can still pass, and the unproven sentences are counted beside the result. |

The evidence reports of a run count them too. Under `report` a build server still sees a pass in `junit.xml`, with the number of unproven steps in the test case's output and in the properties `ates.steps.*`.

A project without the setting gets `report` with a warning until Argus 0.2.0, and `strict` from then on. Set it yourself to start earlier, or to keep `report`.

A proven sentence is only as good as its assert, so assert what should have changed. In a command-line test, `process_running` and the window title say nothing about what the command did, so they prove no sentence, and `text_visible` looks only at what the command printed. A program that is missing or runs out of time counts as having printed nothing. In a browser test, `text_visible` looks at all the text the page shows, also where it needs scrolling, but not inside frames and not at text that only a stylesheet adds.

### Waiting for the app

An assert waits up to 5 seconds for its condition. `within` changes that, and `within: 0` looks exactly once:

```yaml
  - assert:
      text_visible: "Export finished"
      within: 60
```

A test does not start if one of its asserts could never work: no text to look for, an unknown `element_exists` field, `process_running` in quotes, or something the adapter can't see, such as program output in a browser test.

**Exit codes:** `0` all pass · `1` failure · `2` error/crash, or unproven under `strict`

---

## Free-roam mode

```bash
argus roam "your-app.exe" --minutes 10
argus roam "http://localhost:3000" --adapter browser --minutes 5
argus roam "./my-cli.sh" --adapter cli --minutes 2
```

The model explores the application without a pre-authored interaction script. Argus can detect crashes/error dialogs, record findings, retain cross-session exploration memory, and create roam reports/regression stubs.

For invasive roaming, **Capsule execution is the recommended production boundary**.

> **Current retention limitation:** roam findings do not currently invoke the Capsule failure-retention hook before teardown. `retain_on_failure: true` must therefore not be relied on to preserve a Failure Capsule for `argus roam` findings yet. Failure Capsule retention described below applies to the scripted `argus run` failure paths that call the execution environment's failure-recording lifecycle.

---

## Safe Windows local input

Windows local desktop execution defaults to semantic UI Automation through the safe adapter path. This avoids intentional host-wide physical pointer/keyboard injection for normal supported actions.

The safe execution layer also applies central action normalization, capability checks, execution policy, process identity checks, and host/window shortcut restrictions before actions reach the platform adapter.

Some actions that require unrestricted coordinate/global input are intentionally unavailable in safe mode. Legacy physical mode exists as an explicit compatibility escape hatch; use a Capsule instead when unrestricted GUI input is genuinely required for production testing.

---

## Failure Capsules

Supported scripted `argus run` Capsule failure paths can opt into retaining the failed VM as a **forensic Failure Capsule**.

Retention preserves disk/config evidence, not a resumable authenticated live session. Secure Failure Capsules do **not** write active recovery bearer tokens or TLS private keys back into the retained evidence simply to make the VM remotely controllable later.

Successful scripted runs and failures without retention remain ephemeral. Capsule-backed `argus roam` findings are also currently torn down without invoking failure retention; wiring roam findings into the retention lifecycle is future runtime work rather than behavior claimed by this documentation PR.

See [Hyper-V Capsules](docs/capsules-hyperv.md) for configuration and lifecycle details.

---

## Explicit staging and artifact collection

Capsules do not depend on shared folders or clipboard transfer. File movement is explicit and policy-controlled:

- the test specification declares staging/collection authority;
- host sources are constrained to authorized roots;
- guest paths are canonicalized and validated;
- transfers are bounded and hashed;
- collection happens before destructive teardown;
- failures during collection can participate in Failure Capsule retention policy.

See the Capsule guides for the exact currently supported configuration syntax and security boundary.

---

## Providers and budgets

Configure `.argus/config.yaml`:

```yaml
provider: ollama

providers:
  ollama:
    model: gemma3:4b
    base_url: http://localhost:11434
  anthropic:
    model: claude-sonnet-4-6
    api_key_env: ANTHROPIC_API_KEY
  openai:
    model: gpt-4o
    api_key_env: OPENAI_API_KEY

budgets:
  time_minutes: 10
  max_tokens: null
```

Environment overrides include `ARGUS_PROVIDER`, `ARGUS_MODEL`, `ARGUS_API_KEY`, and `ARGUS_BASE_URL`.

Argus auto-detects model vision capability. Text-only models can fall back to structured observations where supported.

---

## Documentation and roadmap

### ATES — Argus Test Evidence Specification

**Implemented — ATES v0.1.**

[ATES](docs/ates.md) is Argus' canonical evidence authority. The current implementation includes durable ordered events, runtime lifecycle evidence, durable action dispatch, evidence privacy controls, protected artifact capture, transactional finalization, manifests and verification, derived reports, requirement traceability, and approval/audit records.

Reports are derived from canonical evidence rather than becoming the source of truth themselves. Integrity claims remain explicit: hashes detect corruption, while stronger tamper-evidence requires an independently trusted binding such as a signature, trusted external digest, or immutable storage boundary.

### Argus Fleet

**Building blocks implemented; not usable yet.**

[Argus Fleet](docs/fleet.md) extends the existing Capsule boundary across physical machines without inventing a second Capsule abstraction. Tested Python modules exist for Node enrollment and identity, authenticated heartbeats/capabilities and clock assessment, durable placement and fencing, Node execution, and canonical ATES transport/reconciliation. The network channel, the Control Center and Node programs, commands and screens do not exist yet, so no run can be started or watched on another PC.

```text
Control Center
    -> Node Agent
        -> ExecutionEnvironment
            -> Capsule
                -> Adapter
                    -> application under test

              canonical ATES
                   -> aggregation / reports / audit
```

Fleet deliberately preserves `ExecutionEnvironment -> Capsule -> Adapter`. Scheduler/queue operations, matrix execution, timelines/indexes, and the strictly read-only Fleet Observer are separate follow-on work.

---

## Web dashboard

```bash
pip install "argus-app-testing[serve]"
argus serve                  # binds 127.0.0.1:5000
argus serve --port 8080
```

The dashboard can start programs on the host (the **Remote Roam** page launches the target you type), so it is locked down:

- **Access token.** Each launch prints a one-time link such as `http://127.0.0.1:5000/?token=…`. Opening it stores the token in an HttpOnly, `SameSite=Strict` cookie and redirects to a URL without the token. Every page and every `/api/*` route needs that cookie; without it you get `401`, with a wrong token `403`. The token changes every time `argus serve` starts and is not shown again, so keep the terminal output private.
- **Same-origin writes.** `POST` requests must carry the dashboard's own `Origin` header. Cross-site requests are refused.
- **Loopback only.** `argus serve` refuses a non-loopback `--host` (for example `0.0.0.0`). To reach the dashboard from another machine, prefer an SSH tunnel (`ssh -L 5000:127.0.0.1:5000 host`). If you really need to bind a network address, pass `--allow-remote`; Argus prints a warning, and traffic is plain HTTP unless you put TLS in front of it.
- **No debugger.** `--debug` only turns on verbose logging. The Werkzeug interactive debugger is never enabled, even if `FLASK_DEBUG` is set.

The current dashboard shows run history and roam-session summaries. The Fleet Observer described above is a future architecture and should not be confused with the existing dashboard.

---

## Project layout

```text
argus/
  providers/        LLM layer
  adapters/         desktop-gui, cli, browser
  execution/        execution-environment boundary
  capsule/          Capsule providers, guest control, isolation/transfer logic
  ates/             canonical evidence, artifacts, finalization, reports/audit
  fleet/            distributed execution-plane identity, placement and transport
  engine/           spec parser, runner, free-roam explorer
  serve/            Flask web dashboard
  gui/              native desktop app
  cli.py            command-line entrypoint

packaging/           Windows/macOS/Linux desktop packaging inputs
.github/workflows/   CI, package preview, security, releases and Pages

docs/
  README.md               documentation hub
  releasing.md            release/packaging operations
  capsules-hyperv.md      Windows/Hyper-V Capsule guide
  capsules-multi-os.md    multi-OS + Linux libvirt guide
  ates.md                 ATES specification and implementation docs
  fleet.md                Fleet execution-plane architecture

tests/              pytest suite
.argus/             project configuration, tests, runs, roam output
```

---

## Architecture history

PRs #8–#14 established the safety/execution foundation: policy-constrained local input, the `ExecutionEnvironment` boundary, Hyper-V Capsules, Failure Capsules, explicit transfer, secure Capsule control, and multi-OS Capsule providers.

PRs #15–#22 built ATES from its core evidence model through durable event/action boundaries, runtime evidence, privacy/protected artifacts, and the v0.1 transactional finalization/report/audit layer.

PR #23 added the secure Fleet execution plane above the existing Capsule boundary: Node identity/enrollment, heartbeats and capabilities, placement/fencing, remote Capsule execution, and ATES transport. These are tested modules; the network channel and the programs that use them do not exist yet.

The next distributed layer is Fleet operations + the strictly read-only Observer experience, not a replacement for the execution/evidence authorities already implemented.

---

## License

MIT — see [LICENSE](LICENSE).
