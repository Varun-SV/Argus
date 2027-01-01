# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
### Added
- Desktop app: use an eligible ChatGPT plan for model requests (**Settings → Model → Use a ChatGPT plan**). Sign-in happens in the browser, the session stays in the per-user secret store, and Argus never switches to a paid API key by itself
- Desktop app: chats can be renamed, edited, branched and deleted; **Run history** lists tests and Roam sessions with their details and can delete them together with their evidence; an Ollama library downloads, updates and removes local models; a knowledge map shows what Argus remembers; **Settings** has pages for memory and for the Capsule machine
- Desktop app: checks what this computer needs for Capsules, and prepares the files for a Windows guest without starting it. A guest that Argus has not verified can't be used for a test
- Local semantic memory: observations can be searched by meaning with an embedding model from Ollama on the same computer, with keyword search as the fallback
- Desktop app: **Settings** sets up models (keys go to the per-user secret store), Chromium, project defaults and Capsule images; **Tests** creates, edits and runs tests in a form; **Roam** starts from a form; **Run history** opens a run's evidence. Damaged settings can be restored in the app, with a copy kept. See [docs/desktop-app.md](docs/desktop-app.md)
- Desktop app redesigned as a chat with Argus (Claude-style design): warm ivory layout, sidebar with tests and recent conversations, result cards for runs, roams, drafted specs, dry runs, providers, tokens, history, knowledge, ATES evidence, execution environment and watch mode, and a live-view panel with the latest screenshot
- Free-text messages in the desktop app are routed through the configured provider to a fixed, validated intent set; slash commands (`/run`, `/roam`, `/write`, `/evidence`, …) skip that routing call
- Free text never changes anything by itself: a run, roam, stop, save, setup, watch, provider/environment change, provider check or knowledge reset/export comes back as a proposal showing the exact slash command, and only clicking it (or typing the command) acts. `/run` accepts several test files plus `--env local|capsule|hyperv|libvirt` and `--retain`/`--no-retain`; `/env` accepts `--retain`/`--no-retain`
- Draft `.test.yaml` specs from plain English (validated with the spec parser, never saved without confirmation), explain failed runs, and turn roam findings into regression tests from the desktop app
- Per-session provider, Local/Capsule environment, Failure Capsule retention and roam memory pickers in the desktop app (`.argus/config.yaml` is not modified)
- Bundled SIL OFL fonts for the desktop app (Newsreader, IBM Plex Sans, IBM Plex Mono)
- Redesigned project website (`index.html`) in the same design language
### Changed
- Project website (`index.html`) rebuilt as a scroll-driven 3D experience: a dependency-free WebGL particle system morphs through one form per chapter (an iris that tracks the cursor, the observe/decide/act/verify loop, a Capsule VM, the three adapters, a roam graph whose findings light up, the ATES evidence helix, the Fleet constellation) and ends with a hundred eyes that follow the visitor. Includes reduced-motion support, a no-WebGL fallback, adaptive quality, keyboard-accessible tabs, and mobile layouts down to 320px
- Every plain-language step is now reported as proven, unproven, failed or error in the command line, the desktop app, `argus serve`, `result.json` and `report.md`. A step is proven only when the asserts directly after it held. `verdicts.policy: strict` (written into new projects) ends a run with an unproven step as an error with exit code 2; `report` keeps the outcome and shows the count. A project that has not chosen gets `report` with a warning now and `strict` from 0.2.0
- Evidence reports (`report.json`, `report.md`, `report.html`, `junit.xml`) mark the plain-language steps that no assert confirmed. A build server still sees the outcome that the policy gives, with the number of proven and unproven steps beside it. The evidence itself does not change. Argus 0.1.12 and older can't verify the new reports; this version still verifies theirs
- Asserts wait up to 5 seconds for their condition instead of looking once. `within: <seconds>` changes the limit and `within: 0` looks once. A finished command is not waited for
- A test with an assert that can't decide anything now ends as an error before launch: empty text, an `element_exists` without a name or with an unknown field, `process_running` that is not true or false, or a condition the adapter never observes
### Security
- Linux: a Capsule is stopped when the host would not filter its traffic. libvirt starts such a guest with a warning only, and it could then reach every service on the host (ARG-26)
- A Capsule guest can no longer send the host elsewhere: Argus followed HTTP redirects from the guest agent and repeated the guest access token (a configured `guest_token` or the session bearer) to whatever address the guest named, which also let an isolated guest make the host contact other machines. Guest addresses are now contacted directly, never through a redirect or a web proxy
- `argus serve` now requires a per-launch access token (one-time `?token=` link exchanged for an HttpOnly, SameSite=Strict cookie) on every page and `/api/*` route, refuses state-changing requests from another `Origin`, refuses a non-loopback `--host` unless `--allow-remote` is passed (with a warning), never enables the Werkzeug debugger (`--debug` only raises log verbosity), and no longer shows the project path to unauthenticated visitors (spec §8.1, SEC-01…05)
### Fixed
- Capsules start again. On Windows, Argus never found the PC's own address on the virtual switch; on Linux, the network filter dropped all traffic and the startup disk could not be removed from a running guest. Tested on real Hyper-V and KVM with Linux guests, not yet with a Windows guest (ARG-19, ARG-20, ARG-24)
- Windows: the Capsule readiness page no longer calls a correct Hyper-V switch unusable, so **Install Windows in Hyper-V** is no longer refused for that reason (ARG-28)
- Windows: Capsules also work when Argus was started from PowerShell 7, and with an outbound allowlist (ARG-25)
- Desktop app on Linux: **Build from ISO** makes an Ubuntu image that Capsules can use. Five mistakes stopped every build: a missing evidence folder, an active network taken for an inactive one, a machine that could not power off after the installation, a check on another machine size than the chosen one, and network settings that fit only the build machine. When the check of the finished image fails, the message says why
- Linux: Capsules and image builds also work where the desktop language is not English
- Linux: the guest program for Capsules can be built again. Since the December 25 app it took in a picture library with links, which the build refuses
- Ctrl+C while a Capsule starts removes its virtual machine, network and disk, or names what it could not remove (ARG-22), and a failed start says why (ARG-23)
- A Windows image build is refused before it installs anything, as long as its result could not start, and waits for Sysprep to finish (ARG-27, in part)
- A project that names no model for Ollama now asks for `gemma3:4b`, as the settings file that Argus writes does, instead of `gemma3:9b`, which Ollama does not offer (ARG-29)
- CLI adapter: interactive command-line sessions (ARG-04, local half). A launch target with no arguments (`python`, `cmd.exe`, `sh`) now starts an owned session that keeps the program running, so `type` sends a line to its input, `key` supports `enter`, `ctrl+c` and `ctrl+d`, and `wait` accepts `until` to wait for a prompt or expected output. A program that finishes on its own while starting is still reported as a completed command. When a session's program exits, zero or nonzero, the exit code and final output are reported like a finished command for the run to judge; only a death by signal (or a Windows crash status) that Argus did not cause with `ctrl+c` is reported as a crash. On Windows, session commands keep backslashes in paths. A no-argument command that works silently gets the whole start-up wait before it is taken for an interactive program, and one that finishes on its own leaves its background work running, as in command mode. `run`/`execute` with `"interactive": true` starts a session for a command with arguments. Output is read continuously and kept to a bounded size; close stops the session's own process group. Typed text goes to the program's input, never to a host shell. Sessions use pipes rather than a terminal, so a bare Python or Node interpreter is started with `-i`
- CLI adapter: command mode no longer hands Argus' own stdin to the target, so a command that reads input gets end of input instead of waiting until the timeout
- Model prompts now include the CLI target's recent stdout, stderr and exit code (bounded), so the model can see what a command or session printed
- CLI adapter: on Windows, a launch command in single quotes (`'C:\Tools\tool.exe'`) starts its program again instead of ending as "command not found"
- A check cut off by **Stop** or the time limit keeps a screenshot of where the run stopped
- Browser adapter: closing a browser really ends its driver, so a second browser test in the same process starts (ARG-13). A browser that can't be closed now ends the run as an error
- Browser adapter: `text_visible` finds all text a web page shows. It used to read only links, buttons, form fields, the first three heading levels and labelled elements, 80 characters of each and 150 in all, so a check for text in a paragraph or a table failed on a correct page. Text inside frames is still not read
- Packaged apps find the Chromium that Playwright installs for the user
- Windows: the portable desktop app opens after a normal download. Windows marks such files as coming from the internet, and the app then ended with an error about `Python.Runtime.Loader` (ARG-35)
- Linux packages: the application shortcut starts Argus, and Qt WebEngine and the Linux adapter are included
- `argus run` keeps its verdict, exit code and saved results when output goes to a console or file with an older encoding, such as CP1252 on Windows
- Release publication explicitly selects its GitHub repository and validates/stages all 18 package files before checksumming, attesting and uploading; nested Linux installers are published as individual download assets
- Browser adapter: typing into an observed element id now targets exactly the element that was observed (it used a different selector list and could report success while the input stayed empty). Unknown, stale, hidden, disabled or non-editable targets are rejected before dispatch, never redirected to the focused element, and the typed value is read back so a mismatch fails the action
- Hyper-V session-storage removal retries briefly on transient Windows sharing violations (e.g. antivirus holding the new session disk) instead of reporting a cleanup failure
- Integrated ISO-backed provisioning and secure Capsule generation/reconnect contracts from PR #27 while preserving the desktop theme and session provider picker
- Desktop project selection opens isolated project windows; setup creates a cross-platform CLI sample without overwriting existing files
- Configuration and conversation-saving failures are visible; malformed saved result cards no longer prevent startup, and window reloads reconnect to existing jobs and watch mode
- Desktop menus support keyboard navigation and active windows wait for job cancellation/cleanup before closing
- Desktop app no longer double-counts project token usage when several runs happen in one session
- A plain-language step no longer passes as confirmed only because the model said so (false pass)
- In a command-line test, `text_visible` no longer finds a word that is only in the command itself; it looks at what the command printed. Argus's own message about a missing or timed-out program no longer counts as program output either; use `exit_code_is: 127` to test that a program is missing
- `argus watch` shows why a run ended as an error, and a configuration value that can't be used is named in one line instead of a traceback
- A model reply with `"success": "false"` in quotes is no longer read as success
- Hybrid knowledge engine (`argus/knowledge/`) — persistent graph + vector store that accumulates learning across sessions
- `LocalKnowledgeStore`: ChromaDB (vectors) + NetworkX (state graph), zero-config, disk-backed at `.argus/knowledge/`
- `RemoteKnowledgeStore`: Qdrant vector DB + NetworkX graph for higher-throughput workloads
- `DockerManager`: self-managed `argus-qdrant` container lifecycle (pull, start, health-poll, reuse)
- State fingerprinting via SHA-256 of window title + element structure → stable 16-char state IDs
- Semantic embeddings with `sentence-transformers` (`all-MiniLM-L6-v2`) for similarity retrieval
- `KnowledgeContext` injected into LLM prompt — similar past states, past bugs, unexplored path hints
- Knowledge integration in roam mode: record state/transition/finding, inject context before each LLM call
- Knowledge integration in run mode: record state/assertion failures, finalize session on completion
- `argus knowledge` CLI command group: `stats`, `reset`, `export`, `docker up|down|status`
- `KnowledgeConfig` dataclass in `argus/config.py` with YAML parsing support
- Knowledge tab in desktop GUI showing per-target stats (states, transitions, bugs, sessions)
- `knowledge` optional dependency group: `chromadb>=0.5`, `networkx>=3.2`, `sentence-transformers>=2.7`
- `knowledge-remote` optional dependency group: `qdrant-client>=1.9`
- Updated marketing `index.html`: "Adaptive Learning Engine" feature card + dedicated Knowledge Engine section
- `CHANGELOG.md` in Keep-a-Changelog format
- Cross-platform desktop packaging: Windows x64/ARM64 portable ZIP, setup EXE, and MSI; macOS universal2 app/DMG; Linux x86_64/ARM64 AppImage, DEB, RPM, and Arch packages
- Native CI coverage across Windows, Linux, macOS, x64, and ARM64 where GitHub-hosted runners support it
- Reusable release-artifact workflow shared by PR package previews and production releases
- Automatic release-on-merge with tag-derived semantic versions, dynamic README/site release status, GitHub Release assets, checksums, provenance attestations, PyPI publishing, and explicit Pages deployment without bypassing protected `main`
- Reproducible existing-tag release workflow for rebuilding immutable tagged source
- CodeQL, dependency review, Dependabot, CODEOWNERS, contribution/security policies, and structured PR/issue templates
- `setuptools-scm` runtime/package versioning plus `.github/scripts/next_release.py` for deterministic tag calculation

## [0.1.0] - 2024-01-01
### Added
- Initial release with NL test execution, structured assertions, and free-roam exploration mode
- Observe → Think → Act agent loop with multimodal LLM support
- Support for Anthropic, OpenAI, Azure OpenAI, Gemini, Ollama, and LiteLLM providers
- Adapters for Windows GUI (UIA tree + input synthesis), Linux GUI (X11/Xvfb), browser (Playwright), and CLI
- YAML-based test specification with NL steps, assertions, and retries
- Token tracking, cost estimation, and configurable token/time budgets
- Web dashboard (`argus serve`) and native desktop GUI (`argus gui`) via pywebview
- File-watch mode (`argus run --watch`) for re-running tests on YAML change
- `argus init` project scaffolding with example test files
