# Argus re-architecture specification (Rust + Tauri 2)

Version: **v0.2 / DRAFT for operator review** (Amendment B recorded in §18; Amendment C, Rust first, in §19; Amendment D, the December 25 desktop app, in §20). Date: 2026-10-07, last changed 2027-01-01.

Decision record: [ADR-001](tech-stack-decision.md). Open design: [ADR-002, Hyper-V protected bootstrap delivery](adr-002-hyperv-protected-bootstrap.md). Reconciliation decisions: [Amendment B](#18-amendment-b--reconciliation-decisions). Functional checklist: [parity inventory](parity-inventory.md). Linux contract: [Linux platform specification](linux-platform.md). Stabilization requirements carried into this work: [stabilization specification](../stabilization-spec.md) and [issue register](../usability-issues.md).

Keywords MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Goals and non-goals

Goals:

1. Replace the Python implementation with a Rust workspace that delivers **every** capability in the [parity inventory](parity-inventory.md).
2. Lower resource use where it was measured to matter: no interpreter, no Node driver, no in-process ML framework by default, event-driven UI, smaller live frames, native guest agent ([ADR-001 §2](tech-stack-decision.md#2-what-actually-costs-resources-today)).
3. Keep `pip install argus-app-testing` working, delivering native `argus`/`argus-gui` binaries and the documented Python API.
4. Keep the PR #28 desktop UI visually and behaviourally unchanged (code changes limited as stated in §9); make `argus serve` use the same UI. *Since 2027-01-01 the app on `main` is a larger one; which of the two is meant is open (§20, D-1).*
5. Close ARG-01…ARG-13 as acceptance gates of the new implementation.
6. Leave a clean base for the [Environment Matrix](../environment-matrix.md) and Fleet growth.

Non-goals for this change:

- New user-facing features beyond the parity inventory, the stabilization fixes and the list in [§19.4](#194-which-phase-each-gap-belongs-to). The Environment Matrix is built **after** the switch, on the new core. The first feature after the switch is Linux Capsules on Windows hosts (§17); P6 only prepares the Capsule code for it.
- Firefox or WebKit automation (operator decision).
- Running Argus on Windows XP, Vista, 7, 8 or 8.1 (§16.1). Testing applications on those systems inside Capsules is a separate, later feature.
- Changing the ATES evidence format for capabilities that exist today, the Fleet wire protocol, or the `.argus/` file formats. Compatibility with existing data is required (§5). Fields added by new features are additive, opt-in and version-gated (C-03).

## 2. Architectural invariants carried over

These are requirements, not suggestions. Each one is re-verified at the matching gate in §12.

- The execution chain stays `conversation / test plan → ExecutionEnvironment → Capsule (where requested) → Adapter → target → canonical ATES evidence`. No second execution path, no Capsule-to-local fallback.
- Model output never reaches an adapter without passing the action schema and policy (`actions.py`, `policy.py`).
- Free text in the desktop app and `argus serve` never changes state by itself (PR #28 propose-then-confirm); slash commands and explicit clicks do.
- PR #27 security invariants: immutable image verification, runtime identity, fresh per-generation credentials and TLS, non-admin target user, quarantine/reconnect, cleanup uncertainty fencing, provider ownership, protected bootstrap guard (CAP-07).
- ATES privacy: secrets, provider responses, target stdin/stdout and screenshots follow the existing privacy policy.

## 3. Process model

```text
                ┌────────────────────────── one native process ─────────────────────────┐
argus (CLI) ───►│ argus-core (tokio)                                                      │
argus-gui ─────►│   engine · providers · adapters · knowledge · ATES · execution client  │──► Chromium (CDP, pipe)
argus serve ───►│   argus-api: typed requests + event stream                              │──► target processes (owned, job objects / process groups)
                └──────────────────────────────────────────────────────────────────────────┘──► Capsule VM ──► argus-guest (native)
                         │ Tauri webview (desktop)     │ HTTP + SSE (serve)
                         ▼                             ▼
                      ui/ (PR #28 HTML/CSS/JS, shared by both)
```

- `argus`, `argus-gui` and `argus serve` are front-ends to the **same** core library. The desktop app runs the core in-process. There is no Python and no Node.js anywhere in the runtime.
- Browser automation talks to Chromium directly over the DevTools protocol using `--remote-debugging-pipe` (no open port).
- Every spawned process (target, browser, PTY child) is owned: Windows job object or POSIX process group, with the process start time recorded to avoid PID reuse (CLI-05).
- Heavy optional parts load only when used. Knowledge with an embedding model, Capsule providers and Fleet are separate crates behind Cargo features, and are inert at runtime unless configured.

## 4. Repository layout after the switch

```text
Cargo.toml                 workspace
crates/
  argus-core/              config, test-spec parsing, actions + policy, secrets, budgets, tokens, run history
  argus-protocol/          serde types for every UI/API request, response and event (one source of truth)
  argus-providers/         Ollama, Anthropic, OpenAI-compatible (incl. Gemini); readiness; embedding role
  argus-ates/              event store, runtime evidence, dispatch, privacy, artifacts, finalization, verify, reports
  argus-adapters/          cli (command + PTY/ConPTY), browser (CDP), windows-uia, linux (X11 + AT-SPI)
  argus-engine/            scripted runner, agent loop, roam, findings, regression drafts, watch
  argus-knowledge/         state graph, embedded vector index, embedding backends, optional Qdrant
  argus-execution/         ExecutionEnvironment, local, capsule client, staging/collect
  argus-capsule/           Hyper-V, isolated Hyper-V, libvirt, bootstrap/ISO 9660, secure control
  argus-provisioning/      environment definitions, plans, unattended media, runtime bundle, publication
  argus-fleet/             enrollment, identity, heartbeat, placement/fencing, ATES transport
  argus-assistant/         intent routing, grounding rules, slash parser, propose-then-confirm
  argus-api/               the request/event handlers used by desktop and serve
  argus-cli/      (bin)    argus
  argus-desktop/  (bin)    argus-gui (Tauri 2)
  argus-server/            argus serve (axum: static UI + /api + SSE)
  argus-guest/    (bin)    Capsule guest agent + target worker
  argus-py/                PyO3 module for the documented Python API
ui/                        PR #28 frontend, moved from argus/gui/web/ (fonts included)
python/argus/              thin Python package: PyO3 extension + console entry points
tests/conformance/         black-box suites run against the CLI, the API and golden data
tests/golden/              fixtures exported from the Python implementation
legacy/python/             the Python implementation, kept read-only until G-RETIRE, then deleted
packaging/                 existing Windows / macOS / Linux packaging, re-pointed at the native binaries
docs/
```

During migration (§12) the Python package stays at `argus/` so current releases continue unchanged. The move to `legacy/python/` happens at the switch.

## 5. Compatibility contracts

C-01. Existing `.argus/config.yaml` and `*.test.yaml` files MUST load with the same meaning. Unknown keys keep today's behaviour (warn or reject exactly as today). Corrections are proposed, never silently rewritten (CFG-07). Existing `knowledge` settings map as defined in §7.1.

C-02. Existing run history, token usage, saved conversations and knowledge files (`<key>.graph.json`, `states.ndjson`, `bugs.ndjson`) MUST load and display identically. Vector indexes written by chromadb are not loaded; they are rebuilt from those records after the operator confirms (§7.1).

C-03. **ATES:** evidence written by the Python implementation MUST verify under the Rust implementation. Evidence and manifests that Rust writes for capabilities that exist in the last Python release MUST verify under that release. For that evidence, canonical encodings, hashes, signatures and version strings stay identical, and so do its bytes. This is checked with golden stores exported from Python (`tests/golden/ates/`).

Fields introduced by Rust-only or post-switch features are **additive, opt-in and version-gated**: they appear only when the feature is used, and the last Python release rejecting such evidence is expected and acceptable. Today this covers the runtime kind field of the runtime bundle manifest (C-05), the `browser.sandbox: false` opt-out record ([Linux platform §4](linux-platform.md#4-cli-and-browser-on-linux)) and the Hyper-V/Ubuntu provisioning pairing (§17.5). The exact encoding of each new field is decided and tested in an ATES additive-fields amendment ([ates-additive-fields.md](ates-additive-fields.md); its part on verdicts was drafted on 2026-12-31, the rest is written during P2), part of gate G-ATES (P2, §12). No code may emit these fields before that amendment is accepted.

One exception for derived reports, accepted by the operator on 2027-01-01: report bundles of version `ates-report-v2` ([RPT-01 to RPT-06](ates-additive-fields.md#3-part-1-verdict-counts-in-reports-with-no-new-evidence)). Python releases up to 0.1.12 reject them, although they accept the evidence. The Rust version writes version 2, and verifies version 1 and version 2.

C-04. **Fleet:** all `argus-fleet-*-v1` identifiers and message formats stay identical, so a fleet can mix Python and Rust nodes during migration.

C-05. **Capsule guest protocol:** the host must keep working with images whose guest runtime is the Python PyInstaller bundle, until the operator republishes images with the native `argus-guest`. The runtime bundle manifest gains a runtime kind (`python-pyinstaller` | `native`) under the same approval and digest rules. The field is additive (C-03): `python-pyinstaller` manifests stay byte-identical and omit it, and a manifest without it is read as `python-pyinstaller`. Only `native` manifests carry it, so the last Python release rejecting them is expected. No approval is inferred from the kind. Argus never republishes an image by itself, and there is no end date for `python-pyinstaller` images; §16.3 says when republishing happens.

C-06. The secrets store keeps its location, format and `SECRET://ARGUS/NAME` references.

C-07. CLI commands, options and exit codes stay as listed in the parity inventory. Human-readable output may change wording but MUST keep the same information. One documented, intentional exception: `argus serve` binding a non-loopback address requires the new flag `--allow-remote`, and without it exits non-zero with a message that names the flag; `--debug` enables verbose logging only (§8).

## 6. Adapters

### 6.1 CLI (closes ARG-04, ARG-05)

- **Command mode:** explicit argv, working directory, environment policy, timeout, bounded stdout/stderr captured independently, exit code. Normal non-zero exit is not a crash (CLI-01, CLI-07).
- **Interactive mode:** an owned PTY (POSIX) or ConPTY (Windows 10 version 1809 or later, see §10.1) session with operations `send`, `read_until(text | prompt | timeout)`, `status`, `close`. Output is bounded and streamed into ATES under the privacy policy (CLI-02…06).
- A launch with no arguments is classified as interactive or rejected with guidance. It never hangs until classified as a crash (CLI-03).
- Inside a Capsule the same operations run in `argus-guest` over the authenticated control channel. There is never a separate shell channel (CLI-06).

### 6.2 Browser over CDP (closes ARG-06, ARG-07, ARG-13)

- **Browser discovery order** on Windows and macOS: configured path → installed Chrome → installed Edge → Argus-managed pinned Chromium (downloaded with consent and verified by hash). The Linux order also tries the distribution's `chromium`/`chromium-browser` before Edge; it is defined in [Linux platform §4](linux-platform.md#4-cli-and-browser-on-linux). A supplied executable path with spaces is used exactly (TGT-02).
- **One session object** owns the browser process, its user-data directory and the CDP pipe. `close()` is idempotent, also cleans up a partially launched session, and never touches other browsers (ACT-07, TGT-04).
- **Observation-scoped element map:** each observation assigns IDs once, and every action resolves IDs through that same map. Typing into an element that cannot be resolved or is not editable is rejected before dispatch and never redirected to the focused element (ACT-01, ACT-02).
- **Effect checks:** after `type`, the element value is read back and recorded. A mismatch is a failed action, not a success (ACT-06).
- **Text for checks:** apart from its elements, an observation carries the text that the page shows (`visible_text`), and `text_visible` searches it. Rust keeps the rules of `argus/adapters/page_text.py`: layout order, open shadow roots and slots included, side by side joined by a space and above each other by a new line. Text that a person can scroll to counts. Hidden, transparent and cut-off text does not, nor does text in frames, in pictures, from a stylesheet or typed into a field. The text is capped at 1,000,000 characters and goes into no evidence, prompt or report (ARG-32). The name of a listed element that the page hides MUST NOT satisfy the check either (ARG-33). A Capsule guest sends the field too; the host accepts a guest that does not.

### 6.3 Windows desktop (closes ARG-08)

- UI Automation through COM (`windows` crate). Semantic patterns (Invoke, Value, Toggle, ExpandCollapse, SelectionItem, Scroll) are discovered at observation time. Only elements with a supported pattern are advertised as actionable for that operation (ACT-03).
- Safe semantic input stays the default. Physical input stays an explicit opt-in.
- Proven pre-dispatch rejection allows re-observation. Post-dispatch uncertainty keeps ATES fencing (ACT-04).

### 6.4 Linux desktop

X11 as today, through native XTEST input and X11 screenshots (`x11rb`) instead of the external `xdotool` and `scrot`. An Argus-owned Xvfb is used on Wayland sessions and when there is no usable X11 display (selection order in [Linux platform §3.1](linux-platform.md#31-display)), and AT-SPI (`atspi`/`zbus`) adds semantic elements where the target exposes them. The full Linux contract covers display selection, Wayland, process-group ownership, browser discovery, libvirt, the guest agent and packaging. It is in the [Linux platform specification](linux-platform.md).

## 7. Knowledge store

Today the default local backend pulls in chromadb or sentence-transformers/PyTorch. The new design:

- **Graph:** the same JSON graph files, read and written natively (C-02).
- **Vector index:** embedded in Argus (a pure-Rust HNSW/flat index stored next to the graph). No database process.
- **Embedding backend** is explicit configuration (CFG-05):
  - `none`: graph-only, **the default for new projects** (§16.2), shown as "graph only" in the UI;
  - `ollama`: uses Ollama's embedding API with the configured embedding model (fixes ARG-09);
  - `onnx`: in-process ONNX Runtime with a small quantized sentence model, downloaded only on explicit consent and verified by hash;
  - `qdrant` / `external`: today's remote options stay available, including `argus knowledge docker up/down/status`.
- When the project's provider is Ollama and the server is reachable, `argus init`, `argus providers` and the desktop app **offer** `ollama` embeddings with a named embedding model. The offer is a proposed change (propose-then-confirm); the backend changes only after the operator confirms it.
- Vector records store backend, model and dimension. A mismatch requires an explicit re-index and is never mixed silently (CFG-06).

### 7.1 Migration of existing knowledge configuration

Today's defaults (`argus/config.py`, `KnowledgeConfig`) are `type: auto`, `vector_backend: chroma` and `embedding_model: all-MiniLM-L6-v2`, plus `vector_url` and `persist_dir`. A pure-Rust index cannot read chromadb's vector files; only the knowledge files named in C-02 are guaranteed to load. Existing settings therefore map as follows:

| Existing setting | Behaviour after the switch |
|---|---|
| `vector_backend: chroma` (with `type: auto` or `local`) | The graph, `states.ndjson` and `bugs.ndjson` load unchanged. The vector index is reported as "re-index required", with a visible reason. Argus **offers** (propose-then-confirm) to rebuild the new embedded index from `states.ndjson` and `bugs.ndjson`. P4 verifies that those records suffice to re-embed; if they do not, the project stays graph-only for old records and says so. Argus never modifies or deletes existing chromadb files (in `persist_dir` or the default location). |
| `embedding_model: all-MiniLM-L6-v2` (the sentence-transformers default) | Maps to the `onnx` backend **only after explicit operator consent**, which covers the model download and its hash verification. Until then the project runs graph-only and shows the reason. For a project with both defaults, the rebuild offer above and this consent are one confirmed proposal, since rebuilding needs an embedding backend. |
| Any other `embedding_model` (for example an Ollama embedding model name configured as a sentence-transformers name, the ARG-09 case) | Never mapped silently. The project runs graph-only with the reason shown; when an Ollama provider is reachable and the name is an Ollama embedding model, Argus offers `ollama` embeddings as a confirmed change (§7). |
| `type: docker` or `qdrant`, `vector_url` | Kept with the same meaning (the `qdrant` / `external` backends). |
| New projects | Default to `none` (graph only), unchanged from §16.2. |

There is no silent download and no silent backend switch.

## 8. `argus serve` uses the same UI

- `argus-server` (axum) serves `ui/` and exposes the same API as the desktop bridge: `POST /api/<method>` for requests, `GET /api/events` (SSE) for job, live-frame and watch updates.
- The UI talks to a single transport shim (`ui/api.js`). It selects Tauri `invoke` in the desktop app and HTTP + SSE in the browser. The rest of the PR #28 code changes only to replace polling with events and to receive the new live-frame encoding (§9). The dashboard therefore looks and behaves exactly like the desktop app, which resolves the theme mismatch.
- **Security (new requirement):** the new server MUST require a per-launch access token (printed once, stored only in a cookie scoped to the origin) for every API call, MUST check `Origin`, and MUST NOT accept the token from a URL query. It MUST NOT include a debugger or any other code-execution endpoint. Propose-then-confirm applies exactly as on the desktop.
- **Flags:** `--host` and `--port` keep their meaning, and the default host stays `127.0.0.1`. Binding any non-loopback address MUST require the explicit flag `--allow-remote`. `--host 0.0.0.0` without it exits non-zero with a message that names `--allow-remote`. This is a documented, intentional behaviour change (C-07). With `--allow-remote`, the access token and the `Origin` check still apply. `--debug` enables verbose request and diagnostic logging only: no interactive debugger, no code reloader, and nothing that widens access.

### 8.1 Critical fix in the Python line now

The shipped Flask dashboard was a live security hole, and it is fixed in the current Python release. It does not wait for P5. This is the kind of critical fix the Python line still receives until the switch ([ADR-001 §5](tech-stack-decision.md#5-decision), item 4). What was wrong at `8e7ebe5`:

- `POST /api/roam/start` accepted any request, from any `Origin`, with no authentication. The only check was that `target` is non-empty. The `target` string then went straight to `create_adapter("desktop-gui").launch(target)` (`argus/serve/app.py`). Anyone who could reach the port could therefore launch any program on the host.
- The README suggested `argus serve --host 0.0.0.0`, which exposed this to the network.
- `argus serve --debug` passed `debug=True` to Flask's `app.run` (`argus/cli.py`), which enabled the Werkzeug interactive debugger.
- The dashboard showed the absolute project path to every visitor.

The Python `0.1.x` line MUST:

- SEC-01: require a per-launch access token on every `/api/*` route and on every page that shows project data. The Python line delivers the token as a one-time `?token=` link printed at startup, which is exchanged for an `HttpOnly`, `SameSite=Strict` cookie and removed from the address by a redirect. The no-query rule of §8 applies to the Rust server;
- SEC-02: reject state-changing requests whose `Origin` is missing or is not the dashboard's own origin;
- SEC-03: bind only to loopback addresses by default, and refuse a non-loopback `--host` unless the operator passes `--allow-remote`, which prints a warning;
- SEC-04: never enable the Werkzeug debugger; `--debug` only raises log verbosity;
- SEC-05: stop showing the absolute project path to visitors who have not authenticated.

These are implemented in the Python line (PR #31). The README no longer suggests `--host 0.0.0.0`; it documents the token link, the `Origin` rule and `--allow-remote`. The P5 gate (G-UI) re-checks SEC-01…05 against the Rust server.

## 9. Desktop app (Tauri 2)

- The desktop UI stays **visually and behaviourally unchanged**. Unchanged compared with what is open since the app on `main` grew on 2027-01-01 (§20, D-1). Code changes to `ui/` are limited to the transport shim (`ui/api.js`, §8), event-driven updates instead of polling, and the live-frame encoding below.
- Hosts `ui/` with the system webview (WebView2 on Windows, WKWebView on macOS, WebKitGTK on Linux), the same engines pywebview uses today. The window, project selection, per-project windows and close protocol behave as in PR #28.
- **No polling.** The 150 ms job poll and the 700 ms follow-up timer are replaced by core events (`job.updated`, `job.finished`, `live.frame`, `watch.event`). A reconcile call remains for close and restart (PR #28 close-time reconciliation).
- **Live view:** frames are downscaled to the panel size and sent as WebP/JPEG. They are only sent while the live panel is visible, and an unchanged frame is skipped by comparing a cheap hash.
- Tauri capabilities restrict the webview to the Argus API. No shell or filesystem plugins are exposed to the UI.

## 10. Python packaging and API

- PyPI name stays `argus-app-testing`. The release **switches in place** (§16.4): the first Rust release is the next breaking version of the same package, `0.2.0`, with no pre-release cycle on PyPI. Under the 0.x rule a minor bump is breaking, so anyone who needs the Python line pins `argus-app-testing<0.2`.
- **Platform wheels** (Windows x64/ARM64, macOS universal2, manylinux x86_64/aarch64, musllinux where feasible) built with maturin. They contain:
  - the `argus` and `argus-gui` binaries (maturin `bin`-style scripts on PATH);
  - the PyO3 extension that backs the documented Python API ([parity inventory §10](parity-inventory.md#10-python-api-kept-on-pypi-operator-decision));
  - on the platforms that are Capsule guests (Windows x64 and manylinux x86_64), a prebuilt `argus-guest` binary and the `argus-guest-runtime-build` command. That command packages the binary into an approved guest-runtime bundle with the same manifest and digest rules as today, so pip-only operators can still build bundles without a Rust toolchain ([parity inventory §1](parity-inventory.md#1-command-line-argus)).
- The sdist builds from source with a Rust toolchain.
- Optional extras (`[browser]`, `[gui]`, `[knowledge]` …) become no-ops that still install, so existing install commands keep working. The capabilities are built into the binary and enabled by configuration.
- `python -m argus` keeps working, by executing the binary.
- The provisioning Python API is a thin, typed wrapper. Errors map to the same exception names (`ProvisioningError`, `ProvisioningCleanupError`).

### 10.1 Supported operating systems (§16.1)

| Component | Minimum |
|---|---|
| Windows host: `argus`, `argus-gui`, `argus serve` | **Windows 10** (any release, including LTSB/LTSC), Windows 11, Windows Server 2016 or later; x64 and ARM64 |
| Interactive CLI mode on Windows (ConPTY, §6.1) | Windows 10 version 1809, Windows Server 2019 or later. On older Windows 10 builds every other feature works, including CLI command mode; preflight rejects an interactive-mode test before it starts and names the required version. Known limitation accepted by the operator; no fallback is planned (§16.1) |
| Hyper-V Capsules | as above, on an edition with Hyper-V (Pro, Enterprise, Education or Server). Preflight checks the Hyper-V features a Capsule needs (for example a virtual TPM for Windows 11 guests) by probing them, not by trusting a version number (ARG-02) |
| Windows desktop app | also needs the WebView2 Evergreen runtime (included in Windows 11; the installer bootstraps it on Windows 10) |
| macOS | 10.15 or later (Tauri 2 minimum), universal2 |
| Linux CLI and `argus serve` | glibc 2.28 or later (`manylinux_2_28`), x86_64 and aarch64 |
| Linux desktop app | WebKitGTK 4.1 (Ubuntu 22.04, Debian 12, Fedora 36 or later) |
| Native guest agent (`argus-guest`) | runs on Windows 10 or later and on Linux with glibc 2.28 or later; tested and gated on the guests that image provisioning builds (Windows 11 23H2/24H2 unattended profiles, the pinned Ubuntu profiles) |

Capsule guests by host:

| Host | Capsule provider | Guests at the switch | Added after the switch (§17) |
|---|---|---|---|
| Windows | Hyper-V | Windows: Windows 11 23H2/24H2 images built by Argus; Windows 10 or 11 images you build with the guest agent | Linux: Ubuntu images built by Argus through Hyper-V; Linux images you build with the guest agent |
| Linux | libvirt/KVM | Linux on the host's CPU architecture: Ubuntu images built by Argus (Server 20.04 or later, Desktop 23.04 or later, x86_64); Linux images you build with the guest agent | none planned (Windows guests on KVM only on request) |
| macOS | none | none | none |

Windows 10 is the minimum because it is the oldest Windows that Rust's standard targets and WebView2 both support. TLS uses `rustls` (§14), not the Windows TLS stack, so model providers, Capsule control and Fleet work the same on every supported Windows build. Microsoft no longer supports most Windows 10 releases. This includes version 1607 (LTSB 2016), whose extended support ended on 2026-10-13, so the G-PERF minimum-version host is itself out of support. Argus still runs on these releases, but bugs that occur only there are fixed on a best-effort basis. The same applies to Windows Server 2016 after its support ends on 2027-01-12.

Linux details (tested distributions, display servers, Capsule host prerequisites, wheel layout) are in the [Linux platform specification](linux-platform.md#2-supported-linux-hosts).

Why Windows XP, Vista, 7, 8 and 8.1 cannot be supported:

- Rust's standard Windows targets need Windows 10 or later. Windows 7 and 8 were dropped in Rust 1.78 (2024) and now have only unsupported tier-3 targets. No Rust target supports XP.
- Tauri 2 needs WebView2. Microsoft stopped WebView2 support for Windows 7, 8 and 8.1 in 2023, and it never supported XP.
- XP has no usable TLS 1.2 or 1.3 stack, so it cannot reach model providers, verify Capsule TLS or take part in Fleet.
- The Chromium-family browser adapter needs a current Chrome or Edge. Chrome stopped supporting XP at version 49 (2016) and Windows 7 at version 109 (2023).
- The current Python product cannot run there either: Python 3.10, its minimum, needs Windows 8.1 or later.

Testing applications that run on old Windows is a different question from running Argus there. It would be a Capsule *guest* feature: a provisioning definition for the old system, plus a small legacy guest agent built separately (for example with the tier-3 `*-win7-windows-msvc` targets, or in C for XP). It is not part of this change. It needs its own specification once the operator asks for it.

## 11. Performance budgets and how they are measured

Baselines are the Python numbers in [ADR-001 §2](tech-stack-decision.md#2-what-actually-costs-resources-today). Targets are acceptance gates (G-PERF) checked on Windows 11 x64 and Ubuntu 24.04 x64. A Windows 10 test host running the oldest Windows 10 release (version 1607, LTSB 2016) runs the conformance suite to prove the minimum (§10.1). G-PERF is measured with a committed benchmark harness. The harness samples whole-process-tree RSS at 50 ms and reports median of 5 runs.

| Scenario | Python baseline | Target |
|---|---|---|
| `argus --help`, warm | ~150 ms (import alone) | ≤ 30 ms |
| CLI test run (two assertions) | 0.67 s, 48 MB | ≤ 0.2 s, ≤ 15 MB |
| Browser test, one assertion | 504 MB tree; Node 84 MB, Python 57 MB | no Node process; Argus ≤ 25 MB; tree ≤ Chromium + 25 MB |
| Knowledge, graph only | – | ≤ 10 MB extra |
| Knowledge, local embedder | chromadb path 271 MB; torch path not measured | `onnx` backend ≤ 120 MB extra; `ollama` backend ≤ 10 MB extra (model runs in Ollama) |
| Desktop app idle (window open, no job) | **to be measured** on Windows before work starts | backend ≤ 30 MB; no timers firing; webview as measured |
| Desktop app during a run | **to be measured** | no periodic polling; live frames only while visible |
| Capsule guest runtime | PyInstaller bundle (size to be recorded) | native binary ≤ 15 MB; idle ≤ 10 MB |
| Wheel size per platform | – | ≤ 40 MB (excluding optional downloaded Chromium/ONNX model) |

If a target proves impossible, the gate report MUST state the measured value and the reason. It is not silently relaxed.

## 12. Migration plan

The Python release line stays the shipped product until G-SWITCH and receives only **critical** fixes until then. A fix is critical when the defect is a security vulnerability, or can produce a false pass or wrong verdict (evidence or UI says an effect happened when it did not). The fixes backported now, and the rule for everything else, are in §18 (R-7). Rust components are built in `crates/` alongside it and released as a **preview** binary (`argus-next`) for operator testing. Each phase ends with a gate report: implemented requirements, tests, measured results and remaining gaps (same rule as the stabilization specification). The features that Amendment C proposes for each phase are listed in [§19.4](#194-which-phase-each-gap-belongs-to).

| Phase | Scope | Exit gate |
|---|---|---|
| **P0 Foundations** | Cargo workspace, CI for Windows/macOS/Linux × x64/ARM64, maturin wheels, benchmark harness, golden fixtures exported from Python (configs, specs, run history, conversations, knowledge graphs, ATES stores, Fleet messages), black-box conformance runner. **Measure the desktop-app and guest-runtime baselines on Windows.** | G-FOUND: CI green on every target; golden fixtures committed; baselines recorded |
| **P1 Core** | `argus-core`, `argus-providers`, readiness and embedding roles | G-CORE: configs/specs/history load identically (C-01, C-02); A01 provider-setup gate; CFG-01…04 |
| **P2 Evidence** | `argus-ates` | G-ATES: C-03 both directions on all golden stores; ATES test vectors pass; ATES additive-fields amendment accepted, with the encoding of every new field in C-03 decided and tested |
| **P3 Adapters** | CLI command + interactive, browser CDP, Windows UIA, Linux | A05, A06, A07 local half (command prompt, Python REPL, EOF, prompt wait, timeout, cancellation, flood, owned-child cleanup), A08, A09, A16 from the stabilization spec; ARG-03, ARG-06, ARG-08, ARG-13 closed; local half of ARG-04 and the adapter-identity part of ARG-05 done |
| **P4 Engine and knowledge** | runner, agent, roam, findings, regression drafts, watch, knowledge | A02, A10–A12; ARG-05 (remainder), ARG-07, ARG-09…11 closed, ARG-12 (engine and report side); knowledge migration cases from golden fixtures (§7.1); CLI-level parity for `run`, `roam`, `watch`, `report`, `tokens`, `knowledge`, `secrets`, `init`, `providers` |
| **P5 UI** | `argus-assistant` (port of intents, grounding, slash parser, propose-then-confirm, with the phrasing sweep as data), `argus-api`, Tauri desktop, `argus serve` | G-UI: ARG-12 closed (the UI shows outcome, completed actions, assertions and termination reason separately); every bridge method and intent in parity §11; phrasing sweep and confirmation suites pass; serve security (§8, SEC-01…05 from §8.1); PR #28 visual comparison approved by the operator |
| **P6 Capsules and provisioning** | `argus-execution`, `argus-capsule`, `argus-guest`, `argus-provisioning` | A03, A04 (native hosts); A07 in-Capsule half (interactive CLI through `argus-guest`); C-05 with both runtime kinds, using a native-agent **test** image built by the conformance suite (operator images are republished only as §16.3 says); ARG-02 and ARG-04 closed; CAP-01…07, and CAP-08…11 if accepted; ARG-19 to ARG-28 do not return. **Hyper-V protected bootstrap delivery:** [ADR-002](adr-002-hyperv-protected-bootstrap.md) decided before P6 starts, then implemented and natively accepted for this gate. **Guest-OS-neutral Capsule code (prepares §17):** the guest OS comes from the image manifest or the request, never from the provider name, and Windows-only settings are checked per guest. The gate review covers both Capsule runtime and the Hyper-V image provisioner (§17.2). It confirms that no provider-to-OS mapping remains and that existing pairings behave exactly as before |
| **P7a Observed runs** (proposed split of P7; may start after P1 and the reading half of P2, [§19.5](#195-p7a-the-view-of-several-pcs-earlier-than-the-rest-of-fleet)) | `argus-fleet` identity, enrollment, heartbeats, clock; `argus-fleet-monitor-v1`; read-only Observer | G-WATCH (§19.5) |
| **P7b Rest of Fleet** (all of P7 if the split is not accepted) | `argus-fleet` placement, execution, ATES transport; starting a run on another PC | C-04 mixed-fleet test (Python node + Rust node) |
| **P8 Python API and switch** | `argus-py`, packaging re-pointed at native binaries, docs | G-PARITY: every row in the parity inventory checked; G-PERF met or explained; **G-SWITCH**: operator approval, then `argus-app-testing` `0.2.0` releases the Rust implementation in place (§16.4) |
| **P9 Retire** | Python implementation removed from the tree after one release of overlap | G-RETIRE: no open parity gaps and no regression reports from the overlap release |

The Environment Matrix ([environment-matrix.md](../environment-matrix.md)) is implemented after G-SWITCH, on the new core. Its prerequisite gate is G-SWITCH plus the stabilization gates A01–A12 and A16, and its design is reconciled against the Rust APIs, not the internal Python ones ([environment-matrix.md, implementation trigger](../environment-matrix.md#implementation-trigger)).

### Mapping of stabilization issues to phases

| Issue | Phase | Component |
|---|---|---|
| ARG-01 provider readiness | P1 | argus-providers |
| ARG-02 Capsule preflight | P6 | argus-capsule / argus-provisioning |
| ARG-03 exact executable paths, Chrome | P3 | argus-adapters (target model), browser discovery |
| ARG-04 interactive CLI | P3 (local), P6 (Capsule) | argus-adapters::cli (PTY/ConPTY); argus-guest |
| ARG-05 adapter identity in failures/regressions | P3–P4 | adapters + engine |
| ARG-06 browser element mapping | P3 | argus-adapters::browser |
| ARG-07 useful browser Roam | P4 | engine + browser |
| ARG-08 UIA actionability | P3 | argus-adapters::windows |
| ARG-09 embedding backend | P1/P4 | providers (role) + knowledge |
| ARG-10 placeholder drafts | P4 | engine (drafts) + assistant |
| ARG-11 regression stubs | P4 | engine |
| ARG-12 honest reporting | P4–P5 | engine + ATES reports + UI |
| ARG-13 browser teardown | P3 | argus-adapters::browser |
| ARG-14 confirmed pass, ARG-15 waiting checks | P4, reports in P2 | argus-engine, argus-ates |
| ARG-16 impossible checks | P4 (refusal), P3 (Linux elements) | argus-engine, argus-adapters::linux |
| ARG-17 test names in JUnit | P4 | argus-ates reports |
| ARG-18 untrusted content, action scope | P1 (scope), P4 (marking) | argus-core policy, argus-engine |
| ARG-19 to ARG-28 Capsule defects | P6 | argus-capsule, argus-execution, argus-provisioning |
| ARG-29 default model, ARG-30 picture support unknown, ARG-31 linked home folder | P1 | argus-providers, argus-core |
| ARG-32 page text in browser checks, ARG-33 names of hidden elements | P3 | argus-adapters::browser |
| ARG-34 desktop app on Windows ARM64, ARG-35 portable ZIP after a download | P5, packages in P8. Each Windows package is opened in the build, the portable ZIP with the internet mark on its files | argus-desktop, packaging |

## 13. Testing strategy

- **Rust unit and property tests** inside each crate. This includes fuzzing of every parser that reads untrusted input: action JSON, test specs, CDP messages, guest responses, evidence files.
- **Golden fixtures** exported once from the Python implementation (P0), committed under `tests/golden/`, and used for C-01…C-05.
- **Conformance suite** (`tests/conformance/`): black-box tests that drive the `argus` binary and the API over its public interfaces. They run against both implementations while both exist. A test that passes on Python and fails on Rust is a parity bug.
- **Porting the existing 123 Python test modules** (the `tests/test_*.py` files at `8e7ebe5`; the six helper modules `conftest.py`, `__init__.py`, `ates_test_support.py` and `fixtures/windows_uia_*.py` are ported only where a ported test still needs them): each Python test is either ported to Rust, turned into a data-driven conformance case (the phrasing sweep, slash round-trips and intent grounding are already data-shaped), or listed as covered by an equivalent test. The mapping is a tracked checklist; no test is dropped silently.
- **Native acceptance** (Hyper-V, libvirt, Windows UIA, ConPTY, installed Chrome/Edge) runs on real hosts as in the stabilization gates. Mocks never stand in for them. It is proposed that hosted runners count as real hosts for Hyper-V and libvirt, within the limits named in [gate A04](../stabilization-spec.md).

## 14. Security requirements specific to the rewrite

- Unsafe Rust is limited to FFI boundaries (Windows COM/Win32, PTY, ONNX Runtime) in small, reviewed modules marked with `// SAFETY:` comments; `#![forbid(unsafe_code)]` everywhere else.
- Cryptography uses audited crates (`rustls`, `ring` or `aws-lc-rs`, `ed25519-dalek`). No hand-written primitives. Constant-time comparisons where the Python code uses them.
- Dependency policy: `cargo-deny` (licenses, advisories, duplicate versions) and `cargo-audit` in CI, with lockfile committed; release builds are reproducible from the tag.
- The webview gets no ambient authority (Tauri capabilities). `argus serve` requires the access token (§8).

## 15. Risks

| Risk | Impact | Mitigation |
|---|---|---|
| Rewrite takes longer than planned | Delayed fixes for users | Python line keeps critical fixes (§12, R-7 in §18); phases are independently useful through the `argus-next` preview |
| ATES byte-compatibility subtleties | Evidence fails to verify | G-ATES golden stores in both directions before anything else depends on ATES |
| Young Rust CDP crates | Browser instability | Argus-owned `BrowserSession` trait; thin internal CDP client if a crate falls short |
| Windows COM/ConPTY edge cases | Desktop/CLI regressions | Early P3 native tests on real Windows hosts; ARG-04/ARG-08 gates |
| Losing Firefox/WebKit | Users of non-Chromium engines | Operator-accepted; documented in the release notes |
| Python API users beyond the documented surface | Broken scripts | Deprecation notice in the last Python release; documented replacement via CLI/JSON |

## 16. Operator decisions on the open questions (2026-10-07)

1. **Minimum OS (P0).** The operator asked whether Windows support could reach back to XP. It cannot, for the reasons in §10.1. The operator then set the minimum to **Windows 10** (any release) and Windows Server 2016, on x64 and ARM64. The one exception is the interactive CLI mode, which needs ConPTY and therefore Windows 10 version 1809 or later; on older builds it is rejected at preflight with a clear message. The operator accepted this as a **known limitation** of Argus: no winpty or other fallback is planned for Windows 10 builds before 1809. The other platforms are listed in §10.1. Testing applications on old Windows inside Capsules is possible later as a separate feature, and only when the operator requests it.
2. **Default embedding backend (P4).** The operator had no preference. The default for new projects is `none` (graph only): it needs no download and no running server, and it reports its limits honestly. When an Ollama provider is configured and reachable, Argus offers `ollama` embeddings as a confirmed change (§7). It never switches silently.
3. **Republishing Capsule images with the native guest agent (P6).** Images are republished in two cases only:
   - the operator asks for it, by provisioning an image with the `native` runtime kind through the provisioning API;
   - a test needs a capability that only the native agent advertises, such as an interactive terminal inside a Capsule (ARG-04). Preflight then fails before anything starts, names the missing capability and the image, and shows the exact command that republishes it. It never republishes automatically and never falls back to local execution.

   Until then, `python-pyinstaller` images keep working with no end date (C-05). The P6 conformance suite builds its own native-agent test image, so the gate does not depend on the operator's images.
4. **PyPI release (P8).** The release switches in place: same package, `argus-app-testing` `0.2.0`, with no PyPI pre-release cycle (§10). Before the switch, operator testing uses the `argus-next` preview binaries attached to GitHub releases. The last Python release (`0.1.x`) carries the deprecation notice for the internal Python imports that are not kept (§15).
5. **Linux Capsules on Windows hosts (asked after the questions above).** The operator asked why a Windows host cannot run Linux Capsules when VirtualBox and VMware run Linux on Windows. The limit is in Argus, not in Windows or Hyper-V. Approved as the **first feature after the switch** (§17), with P6 building the Capsule code so that it needs no restructuring. Not requested, and not planned: other hypervisors, and Windows guests on Linux hosts.

## 17. First feature after the switch: Linux Capsules on Windows hosts

Status: **approved by the operator (2026-10-07) as the first new feature after G-SWITCH.** It is built on the Rust core after the switch and before the [Environment Matrix](../environment-matrix.md). Phase P6 only makes the Capsule code guest-OS-neutral (§12).

### 17.1 Why it is possible

Hyper-V runs Linux guests well: Generation 2 VMs boot Linux with UEFI and Secure Boot (Microsoft's UEFI CA template), and current kernels include the Hyper-V drivers. The restriction is in Argus:

- the Hyper-V Capsule provider was built and security-reviewed for Windows guests only (PR5/PR6);
- Linux guests were added later (PR7), and only through libvirt on Linux hosts.

### 17.2 What is tied to Windows guests today

Read from the code at `8e7ebe5`:

| Area | Today | For Linux guests on Hyper-V |
|---|---|---|
| Provider capability | Hyper-V advertises `guest_os=("windows",)` (`argus/execution/secure_capsule.py`) | advertises `windows` and `linux` |
| Provider-to-OS mapping | Provisioned images: `hyperv → windows-11`, `libvirt → ubuntu` (`argus/provisioning/capsule_bridge.py`). Baseline check: `hyperv → windows`, with target user `argus-target` on Windows and `argus` on Linux (`argus/provisioning/baseline.py`). | The guest OS comes from the image manifest (the guest runtime's `target_os`). Allowed pairs become a table: Hyper-V → Windows 11 or Ubuntu; libvirt → Ubuntu. |
| Secure Boot | Template fixed to `MicrosoftWindows` for Capsule runtime (`argus/capsule/hyperv_isolated.py`) and for image builds (`HyperVProvisioner`, `argus/provisioning/providers.py`) | `MicrosoftUEFICertificateAuthority` for Linux guests, in both places |
| Hyper-V image builds | `HyperVProvisioner` always builds the Windows 11 answer ISO (`create_windows_11_answer_iso`) and the Windows installer flow (`argus/provisioning/providers.py`) | The provisioner picks its unattended media and installer flow from the environment definition's guest OS: the Windows 11 answer ISO for Windows, the Ubuntu auto-install for Ubuntu (see the Ubuntu auto-install row) |
| Bootstrap media | NTFS VHDX on a fixed SCSI disk with a SYSTEM/Administrators-only ACL (`argus/capsule/windows_bootstrap.py`). This medium is **not** accepted as protected: the Hyper-V provider does not advertise protected bootstrap media, and nothing verifies on the guest that the target user cannot read it, so ISO-provisioned control stays disabled (CAP-07). The design is open in [ADR-002](adr-002-hyperv-protected-bootstrap.md) | A medium the Linux guest reads, delivered by the ADR-002 design, which covers Windows and Linux guests: the target user cannot read it (CAP-07) |
| Guest address | Hyper-V reports the guest's IP through Key-Value Pair Exchange; Argus then disables it (`hyperv_isolated.py`) | Same flow. The Linux guest runs the Hyper-V KVP daemon (`hv_kvp_daemon`, from Ubuntu's `linux-cloud-tools` packages), installed by the Ubuntu auto-install for Hyper-V images |
| Ubuntu auto-install | libvirt only. It passes `autoinstall` to the installer kernel by direct kernel boot, which skips Subiquity's disk-wipe confirmation (`argus/provisioning/providers.py`) | Hyper-V has no direct kernel boot, so the argument needs another route, for example a derived boot configuration recorded in the provisioning evidence. The route is chosen at design time and reviewed before implementation. |
| Windows-only settings | Guest input mode, the Windows target-user bootstrap | Rejected for Linux guests with a clear message, never silently ignored |

### 17.3 What stays the same

- **Isolation** does not depend on the guest OS, so all of it is kept:
  - Internal switch only;
  - extended port ACLs in force from the first packet;
  - Guest Service Interface disabled, and Key-Value Pair Exchange disabled once the address is known;
  - per-session differencing disks;
  - failure retention.
- **Egress allowlist:** Linux guests on Hyper-V get the Hyper-V egress allowlist. libvirt Linux guests still have none (fail closed).
- **Linux guest agent:** the guest agent, target-user rules, X11 desktop session and evidence formats are those in the [Linux platform specification §6](linux-platform.md#6-linux-guest-agent-argus-guest).
- **Configuration keeps its meaning (C-01):**
  - `guest_os: auto` on Hyper-V still means Windows for images without a manifest;
  - for provisioned images, the guest OS comes from the manifest;
  - a Linux guest on Windows is selected with `guest_os: linux`, and `provider: hyperv` or `auto`.
- **Fleet:** image advertisements already carry `guest_os` separately from the provider. A Windows node can therefore advertise Linux images without changing any `argus-fleet-*-v1` format (C-04).
- **Host requirements:** the Windows editions with Hyper-V listed in §10.1. Linux guest images stay x86_64, following the Ubuntu provisioning rule.

### 17.4 Not planned

- Windows guests on Linux hosts (KVM). This is possible, with UEFI firmware, a software TPM and virtio drivers, but it was not requested. It is specified only if the operator asks for it.
- Other hypervisors (VirtualBox, VMware).

### 17.5 Acceptance

On a real Windows host with Hyper-V:

1. An Ubuntu image is built through Hyper-V from a verified ISO and published with provisioning evidence that records the Hyper-V/Ubuntu pairing. The pairing is an additive field under C-03, encoded as the ATES additive-fields amendment defines; the last Python release, which hard-codes Hyper-V to Windows (`argus/provisioning/capsule_bridge.py`, `argus/provisioning/baseline.py`), is expected to reject it.
2. A Capsule from that image, and one from an operator-built Linux VHDX with the guest agent, each run the following with verified ATES evidence:
   - CLI tests in command and interactive mode;
   - browser tests;
   - Linux desktop tests.
3. The network-isolation tests of the Windows-guest suite pass unchanged for the Linux guest, including the egress allowlist.
4. The target user cannot read the bootstrap medium, verified on the guest as [ADR-002](adr-002-hyperv-protected-bootstrap.md) requires. Key-Value Pair Exchange and Guest Service Interface are disabled when the test starts.
5. Mismatches fail at preflight, before any VM is created. Examples: Windows-only settings with a Linux image, or a manifest whose OS contradicts the request.
6. Existing Windows-guest configurations and images behave exactly as before.
7. Once the Environment Matrix exists, one Windows host runs a plan that mixes Windows 11 and Ubuntu cases.

## 18. Amendment B — reconciliation decisions

Date: 2026-10-07. The operator (the repository owner) approved all seven recommendations below on that date. They resolve conflicts between sections of this specification and the code at `8e7ebe5`. The errata E-1…E-4 correct wording only. Every requirement ID and gate name above is kept.

| ID | Decision | Sections changed |
|---|---|---|
| R-1 | **ATES additive-field rule.** The reverse direction of C-03 (Rust-written evidence verifies under the last Python release) applies to evidence and manifests of capabilities that exist in that release; their bytes, canonical encodings, hashes, signatures and version strings do not change. Fields from Rust-only or post-switch features are additive, opt-in and version-gated, and the last Python release rejecting them is expected. Reason: the Python code validates strictly (ATES event payload keys in `argus/ates/evidence_validation.py`, for example `TARGET_LAUNCHED` takes exactly `{"target"}`; unknown runtime-bundle manifest fields in `argus/provisioning/runtime_bundle.py`; the Hyper-V-to-Windows pairing in `argus/provisioning/capsule_bridge.py` and `baseline.py`). Each new field's encoding is decided and tested in the ATES additive-fields amendment at G-ATES; no code emits one before that. | §1 non-goals; C-03; C-05; §12 P2 row; §17.5 item 1; [Linux platform §4](linux-platform.md#4-cli-and-browser-on-linux); [parity inventory §7](parity-inventory.md#7-ates-evidence-must-stay-byte-compatible) |
| R-2 | **Knowledge configuration and vector migration.** Graph, states and bugs files load unchanged; chromadb vectors are rebuilt on confirmation, never loaded, modified or deleted. `all-MiniLM-L6-v2` maps to `onnx` only after explicit consent; until then the project is graph-only with the reason shown. `docker`/`qdrant` and `vector_url` keep their meaning. New projects default to `none`. | C-01; C-02; §7.1 (new); §12 P4 row; [parity inventory §2 and §6](parity-inventory.md#2-project-files-and-formats) |
| R-3 | **`argus serve` flags.** `--host` and `--port` keep their meaning. A non-loopback bind requires `--allow-remote`; without it the command exits non-zero and names the flag. Token and `Origin` checks still apply with `--allow-remote`; the token is never accepted from a URL query. `--debug` is verbose logging only. | §8; C-07; [parity inventory §1](parity-inventory.md#1-command-line-argus) |
| R-4 | **Phase-gate corrections.** A07 is gated in two parts: the local half at P3, the in-Capsule half at P6 (it needs `argus-capsule` and `argus-guest`). ARG-04 therefore closes at P6. ARG-07 closes only at P4. P3 closes ARG-03, ARG-06, ARG-08 and ARG-13, plus the local half of ARG-04 and the adapter-identity part of ARG-05. | §12 rows P3, P4, P6 and the issue mapping; [stabilization specification, Amendment A](../stabilization-spec.md#amendment-a--implementation-in-the-rust-re-architecture-2026-10-07) |
| R-5 | **Hyper-V protected bootstrap delivery needs a design.** The existing Hyper-V medium is not accepted as protected. [ADR-002](adr-002-hyperv-protected-bootstrap.md) is opened as a proposed design; a decision is required before P6 starts, and it is implemented and natively accepted at P6. No capability flag is set before guest-side verification exists. | Header; §12 P6 row; §17.2; §17.5 item 4; ADR-002 (new); [documentation index](../README.md) |
| R-6 | **Linux display selection and the Wayland and sandbox questions.** Display precedence, first match wins: explicit `display: owned \| host`; Wayland session → owned Xvfb; usable `DISPLAY` → driven as today; otherwise owned Xvfb. L-1 and L-2 are answered with their recommendations. | §6.4; [Linux platform §2, §3.1, §4, §8 and §9](linux-platform.md#31-display) |
| R-7 | **Critical fixes for the Python line.** Until G-SWITCH the Python line receives only critical fixes: the defect is a security vulnerability, or can produce a false pass or wrong verdict. Backported now: **SEC-1**, unauthenticated `argus serve` (access token, `Origin` check, loopback guard and `--allow-remote` as in R-3), and **ARG-06**, browser typing false success (observation-scoped element map plus read-back of the typed value). Every other register item is fixed only in the Rust line unless the operator reclassifies it. | §12 intro; §15; [stabilization specification, Amendment A](../stabilization-spec.md#amendment-a--implementation-in-the-rust-re-architecture-2026-10-07); [ADR-001 §5](tech-stack-decision.md#5-decision); [documentation index](../README.md) |
| E-1 | The desktop UI is visually and behaviourally unchanged; code changes are limited to the transport shim (`ui/api.js`), event-driven updates instead of polling, and the live-frame encoding. | §1 goal 4; §8; §9 |
| E-2 | Browser discovery order stated for Windows and macOS; the Linux order is defined in the Linux platform specification. | §6.2; [Linux platform §4](linux-platform.md#4-cli-and-browser-on-linux) |
| E-3 | The desktop bridge has 36 public methods, not 34: `read_test` and `live_stats` are kept for API parity although the UI does not call them at `8e7ebe5`. | [Parity inventory §11](parity-inventory.md#11-desktop-app-pr-28-design) |
| E-4 | The Windows 10 test host SHOULD be the oldest Windows 10 release still under Microsoft support at P0 start; LTSB/LTSC 2016 (1607) support is expected to end in October 2026 and MUST be re-checked then. The minimum supported OS is unchanged. | §11 |

## 19. Amendment C — Rust first

Date: 2026-12-31. **Status: decided by the operator on 2026-12-31: Rust first (option C-2).** New features are built in the Rust version, and the Python line keeps to critical fixes. **Besides that choice, only the start of P1 is decided** (on 2027-01-01, §19.6). The rules in §19.3, the placement of features in §19.4, and the split of P7 and the early start of P7a in §19.5 are **proposed** in line with it, and wait for the operator.

### 19.1 Why a decision was needed

- Amendment B froze the Python line to critical fixes and placed Capsules in P6, Fleet in P7, and the Environment Matrix after the switch.
- The operator then asked for work that this plan puts last: monitoring several PCs and Capsules that work end to end. Two Python branches for it were started on 2026-12-31, before this question was put to the operator.
- The [gap analysis](../gap-analysis.md) adds features that no plan contained: [trusted verdicts](../trusted-verdicts.md) and [recorded steps](../recorded-steps.md).

### 19.2 Options that were put to the operator

| | C-1. Python first, for a fixed list | **C-2. Rust first (chosen)** | C-3. Stay on Python, end the rewrite |
|---|---|---|---|
| New features | Built now, on the Python line | Built in the Rust phases | Built now |
| Work done twice | Yes: every feature on the list is ported later | No | No |
| Rust switch | Later than planned | As planned, with the additions in §19.4 | Cancelled |
| Resource use | Unchanged until the switch | Improves at the switch | Unchanged for good. In the measured browser run Python was 57 MB and the Node driver 84 MB of 504 MB |
| Main cost | Two moving targets | The features wait for the phases that they depend on | The memory, start-up and packaging goals of ADR-001 are given up |

C-1 was the recommendation. The operator chose C-2.

### 19.3 Rules (proposed)

R-8. New features are built only in the Rust workspace. The Python line receives critical fixes under R-7 and what is needed to release them. Any other exception is an operator decision.

R-9. The pull requests that were open on 2026-12-31 are treated like this. The operator also asked that day for pull requests to be merged once their reviews are clean. A merge made on that word stands, whatever this table recommends:

| Pull request | Treatment |
|---|---|
| #44 | Critical: it corrects false and wrong verdicts (ARG-14, ARG-15). Merged on 2026-12-31 |
| #46 | Critical: a security fix. A Capsule guest could redirect Argus and receive its session token (ARG-21). Merged on 2026-12-31 |
| #39 | Critical: wrong verdicts on Windows consoles with an older encoding. Merged on 2026-12-31 through its signed copy #49 (version 0.1.11) |
| #48 | Needed: without it no macOS package could be built from `main`. It is the signed copy of #37, which contained #36, and also refreshes the Rust dependencies. Merged on 2026-12-31 |
| #38 with #41 | Stay an exception. The operator asked for interactive commands on the Python line earlier. Merged on 2026-12-31 (version 0.1.12) |
| #35 | Settled by the operator's merges: its reviewed copy #51 is contained in #53, which is on `main` since 2027-01-01 (§20). ARG-13 is fixed there. The recommendation had been to keep it as a reference for P5 |
| #45 | A working model of the view of several PCs, and the reference for P7a. Not merged |
| #34 | Argus 2, a separate small app. Closed on 2027-01-01 without merging, as the operator decided. Its branch stays |
| #47 | The Capsule repairs (ARG-19, ARG-20 and ARG-22 to ARG-26, without the command of CAP-10) with checks on real Hyper-V and KVM, and the reference for P6. Not merged itself. As the operator decided on 2027-01-01, the repairs are in the Python version as well: #57, on `main` since that day |
| #43 | A design for P5, merged as a document on 2026-12-31 (copy #50). It differs from E-1, so building it needs an operator decision before P5 |

R-10. ARG-18 appears to meet the security rule in R-7, but R-7 leaves every register item it does not name to the Rust line until the operator reclassifies it. Proposed: the operator reclassifies the limit on what the model may do (UNT-02 and UNT-04 of [trusted verdicts](../trusted-verdicts.md#6-untrusted-application-content)) as a critical fix for the Python line. Its other parts wait for P4.

R-11. The Python branches for several PCs (#45) and for Capsules (#47) are references. They are not merged. The one exception is #46. What they found is a requirement for the Rust phases: ARG-19 to ARG-28 for P6, and [observed runs](../fleet.md#observed-runs) with the [monitoring contract](../fleet-monitoring.md) for P7a. No Capsule can start in any Python release up to 0.1.12, on Linux or on Windows. **Decided by the operator on 2027-01-01:** the repairs are shipped in the Python version before P6, as an exception under R-8. They are on `main` (#57) and not published yet. P6 is still measured by the same [native checks](https://github.com/Varun-SV/Argus/actions/workflows/capsule-native.yml).

**Two more critical fixes for the Python line,** decided the same day: `text_visible` in a browser test reads all text that the page shows (ARG-32, #58), and the evidence reports mark the steps that no check confirmed (Part 1 of the [additive-fields amendment](ates-additive-fields.md), #60). Both are on `main` and not published yet. ARG-33, a false pass on text that the page hides, was found with the first one and is open.

R-12. Existing contracts do not change: C-01 to C-07, all `argus-fleet-*-v1` messages, and the additive-field rule R-1. A new evidence field needs the [ATES additive-fields amendment](ates-additive-fields.md) to be accepted first.

R-13. Every added feature needs the same as a ported one before its phase closes: a specification, fixtures or conformance cases that use the public interfaces, and a line in the gate report.

### 19.4 Which phase each gap belongs to

**Proposed.**
Gap numbers are those of the [gap analysis](../gap-analysis.md#5-ranked-gaps). The phases keep their order and their gates, apart from P7a (§19.5).

| Phase | Gains |
|---|---|
| **P1 Core** | GAP-08: the action scope in the policy. GAP-05: signing keys in the secret store |
| **P2 Evidence** | The reading half is built first (§19.5). GAP-01: step counts in reports (`ates-report-v2`). GAP-05: signing and `argus verify` |
| **P3 Adapters** | GAP-04: element state, value and count, where an adapter can read them. GAP-06: a description of a target that survives small changes. GAP-11: Linux desktop elements through AT-SPI, as already planned |
| **P4 Engine** | GAP-01 and GAP-04: verdict rules, waiting checks, new kinds of checks. GAP-06: replay. GAP-07: fault proof for the browser and for changed expected values. GAP-08: marking of untrusted content. GAP-12: JUnit with test and suite names. GAP-14: exploration. GAP-16: settings from the command line. GAP-17: the first accuracy fixtures |
| **P5 UI** | GAP-01: step results in every view. GAP-12: MCP server. GAP-15: visual record. GAP-16: settings in the desktop app |
| **P6 Capsules** | GAP-02, with ARG-19 to ARG-28. GAP-07: faults inside Capsules. GAP-14: keeping the Capsule of a finding |
| **P7a Observed runs** | GAP-03 (§19.5) |
| **P7b Rest of Fleet** | GAP-09: starting a run on another PC |
| **P8 Switch** | GAP-12: GitHub Action. GAP-17: published accuracy figure. GAP-19: signed installers, if the operator buys certificates |
| **After the switch** | GAP-20 first (§17), then the queue of GAP-09, GAP-10, macOS desktop testing (GAP-11) and GAP-13 |

GAP-18 is covered by R-9.

### 19.5 P7a: the view of several PCs, earlier than the rest of Fleet

**Proposed.**
The operator named this first. It only reads runs, so it does not depend on the Rust engine, the adapters, Capsules or the desktop app. The current Python release already writes what the view needs. On 2026-12-31 a separate process on Linux followed the `evidence.jsonl` of a running test on `main`: the events of each step were complete on disk when the step ended. The Rust programs can therefore watch PCs that still run the Python release, without a change to it.

P7a MAY start when P1 and the reading half of P2 are done, beside P3 and the writing half of P2. It does not wait for P4 to P6.

| Needed | From |
|---|---|
| Finding projects, configuration, run history, Node key file | P1 |
| Identifiers, event types, strict reading of `evidence.jsonl`, manifest verification | P2, reading half |
| Identity, enrollment, heartbeats, clock assessment | `argus-fleet`, against the golden messages. Placement and execution stay in P7b |
| `argus-fleet-monitor-v1`, join code, run feed, Control Center store, Node Agent, Observer page | New, from [Fleet monitoring](../fleet-monitoring.md); reference: draft PR #45 |
| A read-only page on the local machine with its own access token | §8.1 rules, without Tauri |

Limits while the watched PC runs the Python release:

- That release announces no runs, so the project folders to watch are chosen on that PC (FMN-01).
- Test names and the wording of steps are redacted in the evidence. During a run the view shows the PC, the adapter, step kinds, counts, statuses and times. The name comes from the run history after the run. Up to version 0.1.12 the two are matched by time, because they share no identifier. The version on `main` since 2027-01-01 writes the evidence's `ates_run_id` into the history entry.
- There are no live pictures. They come with the Rust engine.
- A run whose process was ended from outside has no final event. It is shown as "lost contact", never as passed or failed.

**G-WATCH (exit gate):** the [acceptance points for observed runs](../fleet.md#acceptance-for-this-slice) on two real PCs, at least one with Windows and at least one running the Python release; every golden Fleet message verifies; reading the evidence of a running test on Windows does not disturb the test (not checked yet).

### 19.6 What has to happen first

**Decided by the operator on 2027-01-01: P1 starts now, with the Windows measurements open.** The three measurements in the [P0 gate report](p0-gate-report.md) are missing, so gate G-FOUND is not passed. That report allows P1 to start without them if the operator accepts it explicitly, and the operator did.

The measurements stay due. They are compared at G-PERF and have to be taken before the switch to the Rust version. The Python release stays installable, so that is possible at any time before then.

## 20. Amendment D — the December 25 desktop app

Date: 2027-01-01. **Status: §20.1 records what happened. §20.2 to §20.4 are proposed and wait for the operator.**

### 20.1 What changed

- PR #52 (merged on 2026-12-31, UTC) restored the source of the operator's Windows build of December 25, 2026, which had not been on GitHub. PR #53 joined it with everything merged on December 31. Both are on `main` at `fb0cbfe`. No published version contains that app; the newest is 0.1.12.
- The operator merged it, so it is an exception to R-8 that the operator made. R-8 is unchanged for everything after it.
- The app gained a ChatGPT plan as a model provider, pages for tests, exploration, run history, memory, models and Capsules, chats that can be edited and branched, and the preparation of a Windows guest. None of this had a specification. The [desktop app rules](../desktop-app-rules.md) now describe it.
- The desktop bridge grew from 36 to 80 methods, and the page from 1 to 8 scripts. §1 (goal 4), §9 and [E-1](#18-amendment-b--reconciliation-decisions) were written for the smaller app of PR #28.

### 20.2 Decision D-1: which app the Rust version keeps

E-1 says that the desktop UI stays unchanged. It does not say which one, now that there are two.

| | D-1a. The app of December 25 (recommended) | D-1b. The app of PR #28 first | D-1c. The design of PR #43 |
|---|---|---|---|
| What the switch delivers | Everything on `main` today | The smaller app; the new pages follow after the switch | A new interface |
| Fits "no functionality is removed" ([parity inventory](parity-inventory.md)) | Yes | Not at the switch | Only if every function gets a place in it |
| Work | The page files carry over as planned in §9. The Rust side has to provide 80 calls instead of 36, spread over P1 to P6 (§20.3) | P5 as planned | A new interface, and the same 80 calls |
| Main cost | P5 and P6 get larger | People who use the December app would lose functions with the update | The longest way to the switch |

Recommendation: **D-1a.** Until the operator decides, P1 to P4 keep the scope they have in §12 and §19.4, and the additions of §20.3 wait. The repairs of ARG-29 to ARG-31 and the settings that `main` reads outside the desktop app (`knowledge.embedding_backend`, `knowledge.embedding_url`, `type: semantic`) belong to P1 and P4 under every option.

### 20.3 Where the new parts belong (if D-1a is chosen)

| Phase | Added to its scope |
|---|---|
| P1 Core | Providers: ChatGPT plan (PLN-01 to PLN-08), error categories without the service's text, "not known" for picture support (ARG-30), one existing default model (ARG-29). Configuration: the new settings of §20.4, `api_key_ref`. Folder checks (PTH-01 to PTH-03, ARG-31) |
| P2 Evidence | The check that a stored run is complete and belongs to a result, which HIS-02 needs |
| P3 Adapters | Windows: supported actions per element, no picture of other windows, stop at a standard file dialog |
| P4 Engine | Local semantic memory (MEM-01 to MEM-04). Exploration: skipped actions, the longer `session.json`. Regression drafts that keep the adapter |
| P5 UI | All pages, chats, deleting history (HIS), models in Ollama (OLM), the knowledge map |
| P6 Capsules | Readiness page and boot test (with ARG-28), inspecting an ISO, preparing a Windows guest (GST) |

G-UI and G-PARITY then count the rules of the [desktop app rules](../desktop-app-rules.md) as rows. The lines marked "Gap" there are not carried over as behaviour to keep.

### 20.4 Formats that grew

They are additions under C-01, C-02 and C-06. Files without them keep their meaning.

| Where | New | Note |
|---|---|---|
| `.argus/config.yaml` | `providers.chatgpt` with `model` and `binding`; `providers.<name>.api_key_ref`; `knowledge.embedding_backend`, `knowledge.embedding_url`; `knowledge.type: semantic` | `binding` and `api_key_ref` mean something only on the computer and in the folder where they were made. The golden configuration files contain the resolved fields `account`, `embedding_backend` and `embedding_url`. §7.1 needs a row for `semantic`: the vectors stay in the JSON files and stay usable while the model is the same |
| `states.ndjson`, `bugs.ndjson` | `embedding`, `embedding_key` per line | Only with `type: semantic` |
| `.argus/runs/*.json` (history) | `ates_run_id` | `result.json` does not have it |
| `.argus/roam/*/session.json` | `ates_run_id`, `execution_status`, `adapter`; `skipped: true` on an action | Written after the evidence is final |
| Secret store | A second store in the folder `ChatGPT`, with the same format | C-06 |
| Per-user app data | `windows-guest.json`, `legacy-roams.json` | Beside the saved chats |

The Windows measurements that are still due (§19.6) SHOULD be taken with the app on `main`, because it is the one the Rust version is compared with under D-1a.
