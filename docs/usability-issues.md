# Argus usability and configuration issue register

Date: 2026-10-07, last changed 2026-12-31. Status: draft for operator review.

This register supplements PR #29's Environment Matrix plan. It records existing functionality that must become dependable before multiplying executions across environments. It does not declare the matrix implemented or authorize a runtime change.

## Baseline and evidence

- Repository: `Varun-SV/Argus`.
- Matrix planning head: `610d8ad4b3fc4f795f98193c6d541993242c582b` (PR #29).
- Runtime/GUI source examined: `c81a0d3d8a8f747d9dc92597a12405c21362857c` (PR #28).
- Installed package reports `0.1.5`. The seven inspected configuration/adapter/GUI/embedding modules match the PR #28 source after normalizing line endings. This is not a full-package provenance check.
- Original operator configuration and evidence were inspected locally; diagnostics did not change the configuration. Private evidence is retained outside Git.
- Thirty pre-existing ATES reports: 14 error, 11 failed, 4 cancelled, 1 passed. These totals include real assertion failures and user cancellations; they are not thirty proven Argus bugs.
- Nine persisted Roam sessions were inspected. Some session directories have no completed session record; their cause has not been established.
- Existing focused tests: **213 passed**, covering `test_providers`, `test_config`, `test_gui_assistant`, `test_gui_product_readiness`, `test_gui_browser`, and `test_cli_adapter` at the recorded source head.
- Gemini model listing and a small completion succeeded. The configured `gemini-3.5-flash-lite` model is available to this key. Ollama model metadata, health and a small completion succeeded.
- Ollama has `gemma4:e2b` (completion/vision/audio/tools/thinking) and `nomic-embed-text-v2-moe:latest` (embedding). These are different model roles, not two interchangeable chat models.
- Browser and CLI Roam fixture probes each executed one action without an action error, then finalized as cancelled after the probe deliberately requested Stop. These probes prove the execution path exists; they do not establish general autonomous exploration quality.

## Issue list

| ID | Priority | Area and observed problem | Evidence / confidence | Required outcome |
|---|---|---|---|---|
| ARG-01 | P1 | Provider readiness can look healthy when this process cannot resolve the configured Gemini credential. | Both installed and source `app_info()` return `ok: true`; provider construction fails without an inherited key. Windows machine environment has the key, while the diagnostic parent process does not. Environment inheritance is a setup condition; inadequate readiness reporting is the product gap. | Distinguish project loaded, credential available, endpoint reachable and model capable; provide safe restart/setup guidance. |
| ARG-02 | P1 | Capsule configuration accepts construction with an ISO in the virtual-disk image field, no environment definition and an absent CA file. | Saved config uses `.iso`; construction succeeds, but actual `prepare()` rejects the absent CA before VM allocation. Separately, verified ISO/runtime inputs encounter the production protected-bootstrap capability guard. Full native acceptance remains blocked. | Validate the intended legacy-disk or provisioned-image path before allocation; guide ISO users into verified provisioning. |
| ARG-03 | P1 | A supplied Chrome executable path with spaces is split into an invalid executable and arguments. | Recovered `/roam chrome.exe` selected desktop GUI and failed with WinError 2; bare-name launch reproduces it. Unquoted full path produces split argv and fails verified-window attachment. Quoted executable plus an owned profile launches successfully. Windows executable resolution/handoff prevents attributing every failure to argv splitting alone. | Accept an exact existing executable path; separate arguments and browser-vs-desktop intent; preserve process ownership. |
| ARG-04 | P1 | Persistent interactive CLI sessions are unavailable in the current adapter. | Owned reference Python REPL and Windows prompt accept input and emit expected output. Argus command execution passes, but its REPL launch returns without persistent stdin and rejects `type`. User requires both command and interactive sessions. | Add an owned, bounded interactive CLI mode alongside reliable command execution. |
| ARG-05 | P1 | CLI workflows can produce desktop-oriented failure/regression artifacts and misleading crash classifications. | Saved CLI Roam sessions for `cmd.exe` and `python.exe` report launch-time crashes; their session files do not retain enough cause to classify them. A generated `cmd.exe` regression uses `desktop-gui`. Latest target guessing correctly chooses CLI. | Preserve adapter identity throughout launch, diagnosis and regression generation; distinguish timeout/normal exit/setup failure/crash. |
| ARG-06 | P1 | Browser typing uses an element index from a different selector list and can claim success without typing into the requested input. | Reproduced in installed and latest source using an owned `h1`, input, button fixture. Observed input ID is 1; `type` reports success while the input remains empty. | Use one observation-bound element mapping for all actions; never redirect failed element-targeted typing to another focus. |
| ARG-07 | P1 | User cannot obtain a useful browser Roam session despite scripted browser tests working. | Live Gemini and Ollama each dispatch three actions on an owned HTTP fixture, but input remains empty despite typing-success notes. Navigation/clicks work; deliberate Stop yields verified cancelled ATES runs. A scripted expected-text assertion correctly fails with verified ATES. The original third-party session cause remains unproven. | Reproduce URL launch, navigation and interaction with live providers; explain blocked/failed stages and supported scope. |
| ARG-08 | P1 | Non-actionable Windows UIA controls terminate Roam as uncertain after dispatch commitment. | Three Notepad sessions (`20261007-030132-d46931df`, `20261007-030155-1d92a222`, `20261007-030218-db8b106f`) stop on `no supported UIA pattern`; one also encounters an unknown element ID. Source checks element presence but discovers unsupported click patterns during dispatch. | Advertise/check semantic actionability before commit; recover only from proven pre-dispatch rejection; keep fail-closed behavior for uncertain effects. |
| ARG-09 | P2 | The configured Ollama embedding model is passed to a SentenceTransformer loader. | Actual isolated project store rejects record_state/record_finding with an invalid SentenceTransformer repository name; retrieval has zero vector states/bugs. Graph persistence works. Offline settings prevent downloads. Direct Ollama embedding returns one 768-dimensional vector; JSON reference finding lookup succeeds. | Explicit embedding backend/model configuration, dimension compatibility and visible degraded state. |
| ARG-10 | P1 | Generated test drafts contain literal placeholders that cannot establish the intended behavior. | Saved browser drafts include `[EXPECTED REFUSAL TEXT]`, `[COMPLEX PROMPT RESULT]`, and `[FEATURE SECTION]`. Saved assertions fail, but their redacted ATES values do not prove those placeholders caused each failure. | Mark unresolved oracles as drafts; ask for expected values; block unresolved drafts from execution. |
| ARG-11 | P1 | Generated regression stubs are presented in a form that can be mistaken for passing post-fix regressions. | Saved crash regression asserts an `Error` dialog is open and hardcodes `desktop-gui`. Generator explicitly calls these stubs to refine, but the saved executable form still needs a clear draft/validation boundary. | Preserve actual adapter and reproducible trigger; separate bug-reproduction from post-fix acceptance; never invent an oracle. |
| ARG-12 | P2 | Successful plumbing or a budget ending without findings can be mistaken for successful functional coverage. | Initial no-action fixture probes finalized as pass with zero dispatched actions; subsequent one-action probes were deliberately cancelled. Saved reports include setup errors, failures and cancellations. | Present outcome, completed actions, assertions and termination reason separately; do not infer that an untested feature passed. |
| ARG-13 | P1 | Browser cleanup discards the Playwright driver without stopping it, preventing serial launches on the same thread. | Unmodified adapter first launch/close succeeds; second launch fails because the Sync API is inside an active asyncio loop. Returned Playwright has `stop()`, no `__exit__`; explicit owned-driver stop restores launching. | Stop the owned driver completely; make close idempotent and clean partial launches without hiding teardown failures. |
| SEC-1 | P1 | `argus serve` accepts unauthenticated requests, including `POST /api/roam/start`, and the README documents `argus serve --host 0.0.0.0`. | Identified during the PR #29 specification review (code at `8e7ebe5`): `argus/serve/app.py` registers `/api/roam/*` with no authentication, Origin or Host check; the default bind is already `127.0.0.1` (`argus/cli.py`). Not reported by the operator. | Per-launch access token, `Origin`/`Host` checks, loopback guard and `--allow-remote` ([specification §8](rearchitecture/specification.md#8-argus-serve-uses-the-same-ui), R-3). Backported to the Python line under R-7; delivered in the Rust line at P5. |

### Added on 2026-12-31

Found while checking the documents against `main` at `316be2a` for the [gap analysis](gap-analysis.md). ARG-14 to ARG-18 were reproduced with a scripted model and owned fixtures on Linux. ARG-19 to ARG-23 were found by the Capsule work running real libvirt; their causes were checked against the same code.

| ID | Priority | Area and observed problem | Evidence / confidence | Required outcome |
|---|---|---|---|---|
| ARG-14 | P1, **critical under R-7** | A plain-language step passes on the model's own report. | Program prints `hello`; step asks for a total of 500; scripted model answers `done`, `success: true`. Result: pass, exit 0, zero actions, zero assertions, evidence `passed` / `bound_verified`. Code: `_run_nl_step` in `argus/engine/runner_impl.py`. | [VER-01 to VER-07](trusted-verdicts.md#3-verdicts), gate V01. |
| ARG-15 | P1 | Assertions look once and do not wait. | A label that appears one second after launch fails `text_visible`. Code: `check_assertion`. | [CHK-01](trusted-verdicts.md#4-checks), gate V04. |
| ARG-16 | P1 | The Linux desktop adapter reads no elements, but element assertions are accepted. `element_exists` can never pass there. | `_get_elements` in `argus/adapters/linux_gui.py` returns an empty list. | Refuse before launch (CHK-03). Elements through AT-SPI ([Linux platform §3.3](rearchitecture/linux-platform.md#33-semantic-elements-through-at-spi-new-optional)). |
| ARG-17 | P2 | The JUnit report has one test case named after the run identifier. It does not contain the name of the test, and there is no report for a whole `argus run`. | Report of the ARG-14 reproduction. | Test and suite names, one combined file, without exposing redacted text. |
| ARG-18 | P1 | Application content reaches the model without being marked as untrusted, and actions have no declared scope. | `observation_prompt` in `argus/engine/agent.py` inserts element text as is. | [UNT-01 to UNT-04](trusted-verdicts.md#6-untrusted-application-content), gate V07. |
| ARG-19 | P1 | No Linux Capsule can get an address or be reached. The network filter ends in a drop rule without a protocol, which discards all IP traffic ahead of the rules that accept it. | `_filter_xml` in `argus/capsule/libvirt.py`. Reproduced by the Capsule work against libvirt 10.0 and QEMU 8.2. | A filter that passes DHCP and control traffic and drops the rest ([Linux platform §5](rearchitecture/linux-platform.md#5-libvirt-capsules)). |
| ARG-20 | P1 | A Linux Capsule from an image built by Argus always fails after the guest has answered. The image build ends in the same step, so no Ubuntu image can be published. | `detach_bootstrap` in `argus/capsule/libvirt.py` unplugs a CD-ROM drive from the running guest, and libvirt refuses. Reproduced by the Capsule work. | Insert and eject the medium in a fixed drive. Keep the cleanup fencing. |
| ARG-21 | P1 | Capsule control fails on a PC with a web proxy, and follows redirects. | The connection in `argus/capsule/secure_client.py` is built with Python's default proxy and redirect handling (confirmed here). Reproduced by the Capsule work. | CAP-09. |
| ARG-22 | P1 | Ctrl+C during preparation leaves the VM, its network and its disk behind. No command finds or removes them. | `_prepare_provisioned` and `_prepare_legacy` in `argus/execution/secure_capsule.py` clean up on `Exception`, which does not include an interrupt (confirmed here). Reproduced by the Capsule work. | CAP-08, CAP-10. |
| ARG-23 | P2 | "Capsule generation establishment failed; recovery is required" hides the reason. | `argus/execution/secure_capsule.py` drops the last error (confirmed here). | Name the failed stage and the reason, without secrets. |

### State of the earlier items on 2026-12-31

| Item | State |
|---|---|
| SEC-1, ARG-06 | Fixed on `main` (PR #31, PR #30) |
| ARG-04, local half | Written, not merged: PR #38 with its follow-up PR #41. The Capsule half is open |
| ARG-05, exit classification for interactive sessions | Written, not merged: PR #38 and PR #41. Generated regressions still use `desktop-gui` |
| ARG-13 | Written, not merged: PR #35 |
| ARG-02 | In progress on the Capsule work started 2026-12-31 |
| ARG-14 | Mostly written, not merged: draft PR #44. The ATES reports still show a plain pass under the policy `report`; that needs the [additive-fields amendment](rearchitecture/ates-additive-fields.md) |
| ARG-15; ARG-16, refusal before launch | Written, not merged: draft PR #44 |
| ARG-19 to ARG-23 | Fixed in the Capsule work started 2026-12-31, not merged. Five Hyper-V problems found by reading are also being fixed there and still need a real Windows PC: finding the host address, no DHCP on an Internal switch, not waiting for Sysprep, looking only once for the bootstrap disk, and start-up time limits that are too short |
| Others | Open. PR #35 and code that is not yet on GitHub may cover parts of ARG-01 and ARG-10; to be checked when they are reviewed |

## Reproduction status and follow-up

Original Chrome history and owned launch probes, interactive prompt/REPL references, live Gemini/Ollama HTTP Roam with action-effect checks, verified scripted assertion failure, configured knowledge operations and serial browser lifecycle have been reproduced. These establish the defects above; they do not establish fixes or application coverage.

Approved ISO/runtime hashes and the production native-control blocker were verified. ISO-provisioned control remains disabled while protected bootstrap delivery is unsupported. Full native provisioning/boot acceptance remains blocked, and libvirt acceptance needs an eligible Linux host. Approved read-only retained-disk inspection confirmed runtime artifacts and detachment; Sysprep activity with a nonempty error log does not prove successful generalization. Private inspection evidence is retained locally and cannot substitute for boot acceptance.

Private diagnostics remain outside Git. Reproductions use owned benign fixtures. API credentials, target screenshots, original conversation text, private paths and complete configurations are not part of this document.

Detailed safe scenarios and validation limits are recorded in [reproduction results](reproduction-results.md).
