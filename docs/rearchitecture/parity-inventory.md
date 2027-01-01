# Functional parity inventory

Status: **Draft checklist for the Rust re-architecture.** Source of truth: `main` at `8e7ebe5` (PR #28 merged, PR #27 included). What `main` gained on 2027-01-01 with the desktop app of December 25 is in [§13](#13-added-by-the-december-25-app); it was read at `fb0cbfe`.

The operator's rule is that **no functionality is removed**. Every row below must be implemented by the Rust version, or explicitly marked *superseded* with the replacement named, before the Python implementation is retired ([specification §12](specification.md#12-migration-plan), gate G-PARITY).

These operator-approved changes are recorded here so they are not mistaken for regressions:

| Area | Python today | Rust target | Why |
|---|---|---|---|
| Browser engines | Playwright `browser_type` (Chromium default; Firefox/WebKit possible) | Chromium family only (Chrome, Edge, Chromium) via CDP | Operator decision, [ADR-001](tech-stack-decision.md) §5 |
| Python imports | Every `argus.*` module importable | Only the documented Python API (§10 below) | Operator decision, ADR-001 §5 |
| Chromium sandbox | Off (Playwright's default `--no-sandbox`) | On by default; `browser.sandbox: false` opts out and is recorded in evidence | Operator decision L-2, [Linux platform §8](linux-platform.md#8-operator-decisions-2026-10-07) |
| Linux desktop testing on a Wayland session | Only X11/XWayland windows can be driven | The application under test runs on an Argus-owned virtual X11 display; the visible Wayland desktop is not driven | Operator decision L-1, [Linux platform §8](linux-platform.md#8-operator-decisions-2026-10-07) |

Legend: **Keep** = same behaviour and same user-visible contract. **Fix** = keep, and also close a listed stabilization issue. **Superseded** = replaced by an equivalent, named.

## 1. Command line (`argus`)

| Command | Options / subcommands | Parity |
|---|---|---|
| `argus init` | – | Keep (same `.argus/` scaffold, never overwrites existing files) |
| `argus run [TEST]` | `--minutes`, `--max-tokens`, `--dry-run` | Keep |
| `argus roam TARGET` | `--minutes`, `--max-tokens`, `--no-regressions`, `--adapter`, `--memory/--no-memory` | Fix (ARG-03, ARG-05, ARG-07) |
| `argus watch` | `--minutes`, `--max-tokens` | Keep (native file watcher) |
| `argus serve` | `--host`, `--port`, `--debug`; new `--allow-remote` | **Fix**: serves the PR #28 UI over HTTP instead of the Flask templates, with a per-launch access token, an `Origin` check and a loopback-only default (see [specification §8](specification.md#8-argus-serve-uses-the-same-ui)). `--host` and `--port` keep their meaning. Documented behaviour change (C-07): a non-loopback `--host` such as `0.0.0.0` requires `--allow-remote`, and without it the command exits non-zero naming that flag. `--debug` is verbose logging only, with no debugger or reloader. The Python line already ships SEC-01…05 ([specification §8.1](specification.md#81-critical-fix-in-the-python-line-now)) |
| `argus gui` / `argus-gui` | – | Keep (Tauri app) |
| `argus providers` | – | Fix (ARG-01: readiness states) |
| `argus report` | `--limit` | Keep |
| `argus tokens` | – | Keep |
| `argus knowledge stats/export/reset` | `TARGET` | Keep |
| `argus knowledge docker up/down/status` | – | Keep (Qdrant stays an optional backend) |
| `argus secrets set/list/remove` | `SECRET://ARGUS/NAME` references | Keep (same per-user store, values never printed) |
| `argus-guest-runtime-build` | `OUTPUT`, `--runtime-version` | Keep. Still installed by the wheel on Windows x64 and manylinux x86_64. It packages the prebuilt native `argus-guest` binary shipped in that wheel instead of freezing Python with PyInstaller. The approved-bundle manifest and digests are the same, and no Rust toolchain or checkout is needed ([specification §10](specification.md#10-python-packaging-and-api)). Developers can also build the binary with `cargo build -p argus-guest` |

Exit codes, the `rich` console summaries (✓/✗ lines, step durations, summary line) and `--help` text stay equivalent.

## 2. Project files and formats

| Item | Parity |
|---|---|
| `.argus/config.yaml`: `provider`, per-provider blocks (`ollama`, `anthropic`, `openai`), budgets (`time_minutes`, `max_tokens`), `knowledge`, `execution` (`environment`, `capsule.*`) | Keep. The same files load unchanged; compatibility rules from CFG-07 apply. `knowledge` settings map as in [specification §7.1](specification.md#71-migration-of-existing-knowledge-configuration) |
| `*.test.yaml`: `name`, `target` (`adapter`, `launch`), `steps` (natural language + `assert`), `setup`, `teardown`, `retries`, `staging`, `collect` | Keep, including the strict validation of programmatic step metadata |
| Assertions: `text_visible`, `window_title_contains`, `element_exists`, `process_running`, `dialog_open`, `stdout_contains`, `stderr_contains`, `exit_code_is`, `url_contains`, `page_title_contains` | Keep, all ten. In a browser, `text_visible` searches all text that the page shows, as on `main` since [PR #58](https://github.com/Varun-SV/Argus/pull/58) (ARG-32); Fix for the names of hidden elements (ARG-33) |
| Run history `.argus/runs/` (result JSON, flat history, `report.md`, allocation-ordered names, project order counter) | Keep. Existing history must load and sort identically |
| Token usage persistence | Keep |
| Desktop conversation store (per-user state root, keyed by project identity, busy-chat retention) | Keep. Existing saved chats must load |
| Knowledge files (`<key>.graph.json`, `states.ndjson`, `bugs.ndjson`) | Keep. Existing graph, states and bugs files must load unchanged. Existing chromadb vector indexes are not loaded: they are reported as "re-index required" and rebuilt from `states.ndjson`/`bugs.ndjson` only after the operator confirms; the chromadb files are never modified or deleted ([specification §7.1](specification.md#71-migration-of-existing-knowledge-configuration)) |

## 3. Action vocabulary and policy

| Item | Parity |
|---|---|
| Actions: `click`, `double_click`, `right_click`, `type`, `key`, `scroll`, `menu`, `wait`, `done`, `navigate`, `run`, `execute`, `report_bug` | Keep, with the same validation (`actions.py`) |
| Canonical key-chord grammar (no backend-specific key syntax from models) | Keep |
| Global execution policy (`policy.py`) | Keep |
| Safe semantic Windows input by default; legacy physical input only as explicit opt-in | Keep |

## 4. Adapters

| Adapter | Today | Parity |
|---|---|---|
| `cli` | Command execution with stdout/stderr/exit code | Fix: command mode **plus** persistent interactive mode (ConPTY/PTY), ARG-04, ARG-05, CLI-01…07. Interactive mode on Windows needs Windows 10 1809 or later (known limitation, [specification §10.1](specification.md#101-supported-operating-systems-161)) |
| `browser` | Playwright Chromium, headless | Fix: Argus-owned CDP session, one observation-scoped element map, owned teardown, prefer installed Chrome/Edge (ARG-06, ARG-07, ARG-13, ACT-01…07) |
| `desktop-gui` on Windows | pywinauto UIA tree, `mss` screenshots, safe semantic input | Fix: UIA through COM, actionability checked before dispatch (ARG-08, ACT-03, ACT-04) |
| `desktop-gui` / `linux-gui` on Linux | X11 or auto-started Xvfb `:99`; `xdotool` input and window title, `scrot` screenshots; coordinates only; X session escape chords blocked | Keep and Fix: native X11 input/screenshots, owned Xvfb on a free display, AT-SPI elements with pre-dispatch actionability, process-group teardown, Wayland guidance ([Linux platform §3](linux-platform.md#3-desktop-gui-adapter)) |
| Target guessing (`adapter_for`) and roam target parsing | Heuristic: URLs and `localhost` → `browser`; scripts, `./` paths, known command names and absolute executable paths → `cli`; anything else → `desktop-gui` | Keep, Fix (ARG-03 exact executable paths with spaces) |

## 5. Engine

| Item | Parity |
|---|---|
| Scripted runner (setup/steps/teardown, retries, deterministic assertions, budgets) | Keep |
| LLM agent loop and free-roam (observation → action → validation → dispatch) | Keep |
| Findings, roam report, regression stubs | Fix (ARG-10, ARG-11, ARG-12, DRF-01…02, EVD-01…02). ARG-11 and most of ARG-10 and ARG-12 are fixed on `main` ([state](../usability-issues.md#state-of-the-items-on-2027-01-01)), so those parts are kept as they are there |
| Vision probe per job, assertion-only specs skip the model | Keep |
| Watch mode (re-run on change, owned-file attestation, linked specs ignored) | Keep |
| Budgets: time, tokens (Ollama exempt from token budget) | Keep |

## 6. Providers

| Provider | Parity |
|---|---|
| Ollama (chat, vision, local) | Keep |
| Anthropic | Keep |
| OpenAI-compatible (covers OpenAI, Gemini and other compatible endpoints) | Keep |
| Token tracking per call, per job, per session, per project | Keep |
| Provider readiness | Fix (ARG-01, ARG-30, CFG-01…04: parsed / credential / reachable / model / capability) |
| Embedding role separate from chat role | Keep what `main` does now (ARG-09 is fixed there, CFG-04…06) |
| Local embeddings: `vector_backend: chroma` with `embedding_model: all-MiniLM-L6-v2` (today's defaults; sentence-transformers) | Superseded by the `onnx` backend, enabled only after explicit operator consent to the model download and hash check; until then graph-only with the reason shown. No silent download or backend switch ([specification §7.1](specification.md#71-migration-of-existing-knowledge-configuration)) |
| Remote vectors: `type: docker` or `qdrant`, `vector_url` | Keep (same meaning, `qdrant` / `external` backends) |

## 7. ATES evidence (must stay byte-compatible)

All of ATES v0.1 is kept, and **existing evidence written by the Python implementation must verify unchanged under the Rust implementation** (gate G-ATES in the specification). Fields added by Rust-only or post-switch features are additive, opt-in and version-gated ([specification C-03](specification.md#5-compatibility-contracts)):

- durable ordered event store, run identities (`RunId` etc.), runtime lifecycle evidence;
- durable action dispatch and uncertainty fencing;
- privacy policy, protected references, redaction;
- protected artifacts, collection, commitments;
- transactional finalization, recovery policy, status;
- manifests, packaging and verification;
- derived reports, requirement traceability, approval/audit records. Stored reports keep their version and verify with it (RPT-04 of the [additive-fields amendment](ates-additive-fields.md)).
- from PR #44: `verdicts.policy` in the configuration, `within` on a check, and `verdict`, `verdict_policy` and `verdict_policy_chosen` in `result.json`. The time waited is only part of the text of a failed check.

## 8. Execution environments, Capsules, provisioning

| Item | Parity |
|---|---|
| `ExecutionEnvironment` boundary: `local`, `capsule` (`auto`, `hyperv`, `libvirt`) | Keep |
| Hyper-V Capsules, isolated Hyper-V, libvirt/QEMU/KVM | **Fix** (ARG-19, ARG-20, ARG-24 to ARG-26). No Capsule can start in versions up to 0.1.12. The repaired behaviour on `main` ([PR #57](https://github.com/Varun-SV/Argus/pull/57)) is what to compare with, by this specification and the [native checks](https://github.com/Varun-SV/Argus/actions/workflows/capsule-native.yml) (libvirt contract and Linux guest rules in [Linux platform §5–6](linux-platform.md#5-libvirt-capsules)) |
| Secure guest control: pinned HTTPS, per-generation credentials, bearer rotation, network isolation, Hyper-V side-channel restrictions | Keep, with the fix for ARG-21 (PR #46; proposed CAP-09) |
| Guest agent, secure guest agent, target worker (non-admin target user), Windows target-user bootstrap | Keep; **native Rust guest binary** replaces the PyInstaller bundle |
| Bootstrap media (ISO 9660 builder, protected delivery guard) | Keep (CAP-07 guard unchanged; Hyper-V protected delivery is an open design, [ADR-002](adr-002-hyperv-protected-bootstrap.md), decided before P6; the libvirt medium is ejected, not unplugged, ARG-20) |
| Explicit staging and artifact collection, safe open/output | Keep |
| Failure Capsule retention, quarantine, reconnect, cleanup uncertainty | Keep; Fix (ARG-22, ARG-25; proposed CAP-08, CAP-10) |
| OS environment provisioning: definitions, plans, Windows/Ubuntu unattended, runtime bundle, baseline, image publication, provisioning evidence | Keep; Capsule preflight Fix (ARG-02, CAP-01…05; proposed CAP-11); Windows image build Fix (ARG-27) |

## 9. Fleet

Node enrollment, Ed25519 node identity and key files, authenticated heartbeats and capability advertisements, clock assessment, durable placement and fencing, remote Capsule execution, and ATES transport/reconciliation (modules without a network channel on `main`, see [Fleet](../fleet.md)). **Keep**, including these wire/version identifiers so mixed Python/Rust fleets interoperate during migration:

`argus-fleet-registry-v1`, `argus-fleet-bootstrap-sha256-v1`, `argus-fleet-heartbeat-v1`, `argus-fleet-clock-assessment-v1`, `argus-fleet-node-ed25519-v1`, `argus-fleet-node-key-v1`, `argus-fleet-placement-v1`, `argus-fleet-placement-auth-v1`, `argus-fleet-ates-transport-v1`.

Proposed for phase [P7a](specification.md#195-p7a-the-view-of-several-pcs-earlier-than-the-rest-of-fleet) for [observed runs](../fleet.md#observed-runs): `argus-fleet-monitor-v1`, the join code format, the run feed `argus-run-feed-v1`, the read-only Observer interface, and the `progress` / `details` sharing levels. Each needs golden fixtures (R-13). The proposed contract is [Fleet monitoring](../fleet-monitoring.md). These rows count for G-PARITY only once the operator accepts them.

## 10. Python API kept on PyPI (operator decision)

The `argus` Python package keeps the scripting surface documented in [os-environment-provisioning.md](../os-environment-provisioning.md), backed by the Rust core through PyO3:

- `argus.capsule.base.CapsuleSettings`
- everything in `argus.provisioning.__all__`: `load_published_derived_image`, `AtesProvisioningRecorder`, `BuildPayload`, `DerivedImageManifest`, `EnvironmentDefinition`, `EnvironmentProvisioner`, `GuestRuntimeBundleBuildResult`, `GuestRuntimeBundleManifest`, `GuestRuntimeIdentity`, `InstallationMediaSource`, `InstallationSpec`, `HyperVProvisioner`, `LibvirtProvisioner`, `MachineSpec`, `ProvisioningCleanupError`, `ProvisioningCleanupState`, `ProvisioningError`, `ProvisioningPlan`, `ProvisioningProviderCapabilities`, `ProvisioningResult`, `VerifiedFile`, `VerifiedGuestRuntimeBundle`, `build_provisioning_plan`, `create_build_payload`, `create_guest_runtime_bundle`, `capsule_settings_from_derived_image`, `derived_image_advertisement`, `environment_definition_from_mapping`, `load_environment_definition`, `validate_provider_capabilities`, `verify_guest_runtime_bundle`, `verify_installation_media`, `verify_provisioning_evidence`, `verify_regular_file`
- `argus.cli.main` and `argus.gui.app.run_gui` as console entry points (they `exec` the native binaries).

The PyO3 surface is versioned and covered by its own tests. Anything not listed is internal.

## 11. Desktop app (PR #28 design)

This section describes the app of PR #28. `main` has a larger app since 2027-01-01 ([§13](#13-added-by-the-december-25-app)). Which one the Rust version keeps is decision [D-1](specification.md#202-decision-d-1-which-app-the-rust-version-keeps).

The PR #28 HTML/CSS/JS, fonts and visual design are kept. The backend bridge keeps every call the UI makes today:

`app_info`, `capture_live`, `check_provider`, `draft_test`, `dry_run`, `environment`, `evidence`, `explain`, `help`, `init_project`, `interpret`, `job_status`, `knowledge`, `knowledge_export`, `knowledge_reset`, `list_tests`, `live`, `load_conversations`, `open_project`, `recent_runs`, `regression_stub`, `run_tests`, `save_conversations`, `save_test`, `set_environment`, `set_memory`, `set_provider`, `set_retain`, `start_roam`, `stop`, `token_usage`, `watch_start`, `watch_status`, `watch_stop`.

The bridge (`argus/gui/app.py`, class `ArgusAPI`) has two more public methods, 36 in total: `read_test` and `live_stats`. **Keep** (not called by the UI at `8e7ebe5`; retained for API parity).

Behaviour kept from PR #28:

- free-text routing to the 18 validated intents (`help`, `stop`, `run`, `dry_run`, `roam`, `write_test`, `save_test`, `explain`, `knowledge`, `evidence`, `report`, `tokens`, `providers`, `switch_provider`, `environment`, `init`, `watch`, `chat`);
- slash commands, including `/run` flags (`--env`, `--retain`), `/roam --env`, `/env --retain`;
- the **propose-then-confirm** rule: free text never changes state; it returns the exact slash command as a chip;
- the grounding rules and the phrasing sweep (`tests/test_gui_phrasing_sweep.py`, `tests/test_gui_confirmation.py`), ported as data-driven conformance cases;
- conversations, live view, recent runs, evidence card, environment/provider/memory/retain pickers, drafts, regression stubs, watch card, knowledge card, project windows.

## 12. Packaging and release

Keep every artifact the release pipeline produces today ([releasing.md](../releasing.md)): Windows portable ZIP, EXE installer and MSI (x64, ARM64; Fix on ARM64, where today's desktop app does not open, ARG-34); macOS universal2 app and DMG; Linux AppImage, DEB, RPM and Arch packages (x86_64, aarch64); and PyPI distributions (now platform wheels with native binaries, plus an sdist that builds from source with a Rust toolchain).

## 13. Added by the December 25 app

**Proposed rows.** The operator merged this app on 2027-01-01 (PR #52 and PR #53), and the rule at the top of this page says that no functionality is removed. The rows count for G-PARITY once the operator decides [D-1](specification.md#202-decision-d-1-which-app-the-rust-version-keeps) for this app. The rules behind them are in [Desktop app: rules](../desktop-app-rules.md).

| Item | Rules | Parity |
|---|---|---|
| ChatGPT plan as a provider, with several accounts, choice of model, sign-out | PLN-01 to PLN-08 | Keep. OpenAI's preview limits are read again before P1 (PLN-10) |
| Run history with tests and exploration, details of a run, search, deleting | HIS-01 to HIS-05 | Keep |
| Chats: rename, search, branch, edit, delete; answers that use the last messages | CHT-01 to CHT-04 | Keep |
| Test editor with a form, waiting time per check, arguments, setup and teardown | [Guide](../desktop-app.md#create-and-review-tests) | Keep. Steps that were not changed stay as written |
| Settings pages: model, project, memory, runtime, Capsules, machine; repair of a damaged file | SET-01 to SET-05 | Keep |
| Local semantic memory; knowledge map | MEM-01 to MEM-05 | Keep |
| Ollama models: list, download, update, remove, start | OLM-01 to OLM-04 | Keep |
| Chromium: check and install from the app | [Guide](../desktop-app.md) | Superseded by the browser discovery of [specification §6.2](specification.md#62-browser-over-cdp-closes-arg-06-arg-07-arg-13) |
| Capsule readiness, boot test, choice of a prepared disk or a published image, building from an ISO, inspecting a kept Capsule | GST-06, CAP-01 to CAP-05 | Fix (ARG-02, ARG-28) |
| Windows guest: inspect an ISO, prepare files, install into quarantine | GST-01 to GST-05 | Keep |
| Refusal of links and junctions | PTH-01, PTH-02 | Fix (ARG-31), with PTH-03 |
| "My workspace" with a ready-made test | [Guide](../desktop-app.md) | Keep |

**Bridge.** 80 public methods instead of 36. The 44 new ones are: `cancel_image_build`, `capsule_readiness`, `chatgpt_cancel`, `chatgpt_login`, `chatgpt_logout`, `chatgpt_models`, `chatgpt_profiles`, `chatgpt_usage`, `check_embeddings`, `chromium`, `delete_run_history`, `desktop_settings`, `image_build_status`, `inspect_failure_capsule`, `inspect_installation_iso`, `knowledge_tree`, `local_models`, `ollama_cancel`, `ollama_describe`, `ollama_download_page`, `ollama_library`, `ollama_progress`, `ollama_pull`, `ollama_remove`, `ollama_review_removal`, `ollama_start`, `ollama_use`, `open_workspace`, `pick_input`, `prepare_windows_guest`, `preview_run_history`, `restore_desktop_settings`, `run_details`, `runtime_status`, `save_desktop_settings`, `save_test_form`, `save_windows_guest_setup`, `select_image`, `start_image_build`, `test_capsule_boot`, `test_form`, `test_model_connection`, `windows_evaluation_info`, `windows_guest_setup`. None of the old ones was removed.

**Intents.** The 18 of §11 are unchanged. More complete requests are answered without a model (`local_request` in `argus/gui/conversation.py`), so they work when it is offline. Twelve only open a page: knowledge map, Capsules, Ollama models, tests, settings, model settings, history, chats, and the reviews for deleting a chat, all chats, the run history or the last run. Others offer a run or an exploration for confirmation: a test by its name, a target such as `notepad.exe` or a web address, the last action again, or the same exploration with another duration.

**Python packages** that came with it: `PyJWT` and `filelock` for every installation, `pycdlib` for the desktop app. The Rust version needs an equivalent for verifying an identity token, for a lock between processes, and for reading a UDF disc image.
