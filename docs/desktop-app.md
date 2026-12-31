# Desktop app

This guide describes the app on `main`. The newest published version, 0.1.12, still has the older app. What must stay true when the app changes is in [Desktop app: rules](desktop-app-rules.md).

The desktop app uses the same runner, adapters, execution environments, knowledge store, and ATES authority as the CLI. Use **Tests** to build and run checks, **Roam** to explore a target, and **Run history** to review results and verify evidence. Chat and the live view show progress during execution.

## Open a project and run the first test

For a portable Windows build, extract the entire ZIP and open **Argus.exe** inside the Argus folder. Keep the adjacent `_internal` folder with the executable. Windows needs the Microsoft Edge WebView2 runtime. For published versions, see [GitHub Releases](https://github.com/Varun-SV/Argus/releases/latest). Published versions can differ from the development build.

1. Choose **My workspace** for a local project with a ready-to-run sample. On Windows it lives under `%LOCALAPPDATA%\Argus\My workspace`. To work with your own files, choose **Open project folder** instead. Each folder opens in its own window. Launching from a folder containing `.argus/` opens that project directly.
2. For a new folder, choose **Set up this project**. Argus creates the project settings and a sample test while leaving existing files in place.
3. Click **Run smoke test**. Argus starts the platform's echo command and checks its output and exit code without calling a model.
4. Open **Evidence** on the completed result to verify the canonical ATES manifest. Use **Run history** to inspect persisted results.

Click the Argus logo to return home. Open **Settings** with **Ctrl+,**. If settings are damaged, choose **Restore project defaults** to keep a backup and recover inside Argus. The project keeps its verdict policy, and the app says where the earlier file is.

One desktop window owns each project's conversation history. Opening that project again focuses its existing window; a second Argus process asks you to use or close the owning window. Different projects can be open together.

## Create and review tests

Use **New test** to choose a desktop app, a browser page or a command. For an executable, select **Browse** and put each argument on its own line under **Launch arguments**. Keep spaces inside each argument. For a website, paste the URL. Check or install Chromium under **Settings → Runtime**.

**Add check** creates a deterministic assertion. A test made entirely of checks can run without a model connection. **Add instruction**, **Draft a test**, and **Start Roam** use a model. Review any generated steps and replace placeholders with the actual trigger and expected result. Choose **Save & run** to execute the test in the selected environment. Local tests start the specified software on your computer. Only run projects you trust.

Use **Run history → Details** to review tests and Roam sessions. For Roam, check which actions completed, how many findings were reported and why exploration ended. Zero findings alone cannot establish a pass. Choose **Evidence** to verify the recorded run. A regression draft still needs an expected result that distinguishes the defect from the fixed behavior.

Use a blank or disposable target. A hosted model can receive target window images and accessible text. The default Windows adapter limits images to the target window and stops when it detects a standard Windows file picker. Custom windows may still show personal data. Keep private documents and accounts out of the target.

## Configure a model

### Use a ChatGPT plan

1. In **Settings → Model**, choose **Use a ChatGPT plan** and then **Continue with ChatGPT**. Finish sign-in and approve plan use in the browser. Keep Argus open until the browser redirects back.
2. Select an account and a model offered for that account. Keep **Use as the default provider** selected to use it for this project. Choose **Save model settings**.
3. Choose **Check saved model** if you want to verify the connection. This makes short requests to OpenAI and may check image support. Model-driven runs can send project prompts and screenshots.

Eligible Plus and Pro accounts can authorize [ChatGPT plan usage](https://developers.openai.com/siwc/quickstart). The [account's available models](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) and usage limits apply. Open **Manage usage** to review limits in ChatGPT. The API key option has [separate billing](https://help.openai.com/en/articles/9039756-managing-billing-for-chatgpt-and-the-api-platform). Argus never changes to API billing when your plan runs out.

Account credentials stay in the operating-system user's protected Argus store. The project saves an opaque reference and model selection. A copied project needs its own account selection. **Sign out** clears the selected account's local session across projects and requests revocation from OpenAI. If revocation cannot be confirmed, disconnect Argus in ChatGPT settings.

### Use Ollama or an API key

In **Settings → Model**, choose a provider and enter the model or deployment ID. For a running local Ollama instance use **Find local models** and select a chat model. Add an endpoint and API key where required. Argus stores entered keys in its per-user secret store. Save the settings and choose **Check saved model** to verify the connection and vision support. A saved key works only for this project folder on this computer; anywhere else the same settings use the provider's key variable, such as `OPENAI_API_KEY`. An endpoint the form can't show, such as plain HTTP on your own network, stays as it is while the field is blank.

The model picker changes the provider for this window's session without rewriting the project configuration. Explicit environment-variable policy takes precedence. Argus recognizes common navigation and test requests locally. It uses the selected model for ordinary conversation, more complex requests and tasks such as drafting tests. The desktop app checks proposed actions against the supported operations. Structured assertions execute deterministically.

## Project settings and memory

**Project** sets run time, token budget, execution location and failure retention. **Capsules** manages prepared disks, published images and ISO setup. **Machine** controls CPU, memory, network, guest connection, storage and hypervisor details. Host overrides are identified in Settings. Argus stops a Capsule run if isolation is unavailable.

**Memory** controls persistence across runs. Local keyword search works offline. **Local semantic search** saves vectors alongside observations in local files. Choose **Ollama on this computer**, enter an installed embedding model and select **Check embedding model**. This check sends fixed sample text to the local service. Save to use the embedding model for future observations. Existing data is kept when you switch models. The local file store uses keywords for missing or incompatible vectors. Sentence Transformers, Chroma and Qdrant require their optional dependencies or services.

### Download and manage Ollama models

1. Open the model picker beside the message box and choose **Manage Ollama models**. You can also open **Settings → Model**, choose **Ollama** and select **Manage Ollama models**. The manager reads the saved local endpoint. Save any endpoint changes first.
2. If Ollama is offline, choose **Start Ollama** for a standard Windows installation. **Get Ollama** opens the [official installer page](https://ollama.com/download/windows) if needed. For a custom installation, open Ollama and choose **Refresh**.
3. Choose a suggested model or **Enter a model name…** for a tag from the [Ollama library](https://ollama.com/library). The sizes shown are estimates. Image-capable models let Roam use screenshots. Text-only models rely on accessible controls and text.
4. Choose **Download**. You can close the dialog and keep using Argus. The download button at the top takes you back to progress. Keep the project window open until the download finishes or choose **Cancel download**. Ollama may keep partial files for a later retry.
5. In **Installed models**, choose **Use model** to make that model the project's default for chat and Roam. A model already marked **In use** needs no further selection. **Model settings → Check saved model** sends a short test prompt. Embedding models belong in **Memory** settings.

**Update** fetches the latest files for the selected tag. **Remove** asks for confirmation before removing a model from the local Ollama service. These changes affect other apps and projects using that service. Switch away from a model this project uses before removing it. Shared files may stay on disk. The manager only changes the local Ollama library. You can still configure a remote endpoint for inference in Model settings.

## Work through chat

Ask a question in the message box and press **Enter**. Use **Shift+Enter** for a new line. You can switch chats without losing an unsent draft while the window stays open.

* Ask “What does a smoke test check?” for an explanation, then “Could you run my smoke test?” to see the test and execution environment. Choose **Run test** to start.
* Ask “Can you explore Notepad for a minute?” and follow up with “Make it 30 seconds instead.” Review the target, duration, memory and model. Choose **Start Roam** or **Never mind**. Typing “yes” leaves the confirmation button in place.
* Ask “Can you roam through example.org in a browser for 5 minutes?” Argus shows the full address, **Browser**, and the duration before you start. A bare domain defaults to HTTPS. Localhost and 127.0.0.1 default to HTTP. Include the scheme if you need a different one.
* Ask “Show my tests”, “Open model settings” or “Show run history” to open the relevant panel.

For model replies, Argus can send up to 12 recent messages and brief outcomes from the current conversation (8,000 characters total), along with the current request and project context such as test names, adapters and the last target. **New chat** starts a fresh conversation. The project memory switch controls testing knowledge separately. Avoid sharing secrets in messages.

### Manage chats and results

Use the buttons under a message to reuse it. Hover over a button to see its name.

* **Copy message** puts the text on the clipboard. For a result card, it copies the visible details. A draft with YAML copies the test definition.
* **Use in new chat** puts the text into a fresh message box. Edit it there and send it when ready. The new conversation starts without the earlier messages.
* **Branch from here** creates a saved conversation up to and including that message. Later replies stay in the original conversation. Finished runs appear as summaries. Branching never starts a job or copies a pending approval.
* **Edit message** is available on your own messages. **Save & send** starts a branch with the earlier context and your revised question. Describe actions in plain language here. The original chat stays available in Recents.

Finish pending work before branching or editing. If you have 30 saved conversations, make room in **Manage chats** first. A branch stores its own copy of the messages. Deleting one conversation leaves its other branches available.

Use **Recents → Manage** to search titles and messages, reopen, rename, delete one chat or clear idle chats. The **•••** beside a recent chat opens its options. You can also ask “Delete this chat” or “Clear my chats”. Check the list before confirming. Chat removal leaves test results and project memory intact. Chats with work in progress stay available.

In **Run history**, search by name or status, choose **Delete** beside a test or Roam session, or **Clear history** for all eligible results in the current project. The confirmation counts older results too. “Clear my run history” opens the same review. Finish active runs and stop Watch first.

Deleting a result permanently removes its local reports, associated screenshots and linked verified evidence. Related result cards are replaced with a notice. Messages, saved tests, regression drafts and project memory stay. Argus protects retained Failure Capsules, evidence still needed by other results and files it cannot safely associate with a result. Deletion applies to this computer's local records. It cannot remove copies already exported or sent to a provider.

### Optional shortcuts

Use **What can Argus do?** or `/help` to see more shortcuts. Explicit slash commands can start work directly.

| Action | Command |
|---|---|
| Run tests | `/run` or `/run smoke.test.yaml` |
| Preview tests | `/dry-run` |
| Draft a test | `/write check that the login page rejects a wrong password` |
| Explore a target | `/roam "python tool.py --flag" --adapter cli --minutes 5` |
| Watch test files | `/watch` |
| Check provider | `/providers` |
| Inspect usage | `/tokens` |
| Inspect history | `/report` |
| Inspect execution settings | `/env` |
| Verify evidence | `/evidence` |

Name the tests you want to run explicitly. Exclusions or conditions such as "run all except destructive" need clarification before anything executes. A direct request such as "Can you run smoke?" shows a confirmation button. For `/roam`, set `--minutes` to a finite value greater than zero and at most 240. Argus rejects conflicting options.

Negative requests such as "no need to run checkout" do not authorize execution. Alternatives such as "run either safe or destructive" and uncertain requests such as "maybe run safe" ask for clarification. Use `and` or `then` for an explicit list, and quote literal test names containing command words. Test drafting passes your original request, including URLs, flags and constraints, to the generator.

Temporal requests such as "run checkout after deployment" need clarification too. Advice requests such as "Tell me how to stop" do not perform the action. Test matching excludes command and environment wording; use an exact filename or quoted name when a name is ambiguous. `/roam git status`, `/roam npm test`, and `/roam python` select the CLI adapter; an explicit `--adapter` remains authoritative.

Choose **New test** to set the launch target and add steps and checks. To work from a generated draft, choose **Review draft**, fill in the expected results, and save it from the same editor. A draft saves as a new test. To update an existing test, open it from **Tests** and use **Edit**. If the file changed while you were editing, reopen it to load the latest version. Steps you don't change stay as they were written, and each check has its own waiting time. Saving from a form drops the comments of a YAML file, so Argus first keeps a copy of a commented file and says where it is.

**Stop** requests cancellation and lets execution perform its normal teardown. Closing a window with an active job requests Stop and keeps the window open until cleanup finishes; close it again after the result settles. Watch mode observes `.argus/*.test.yaml` and re-runs changed files. Stop watching before editing tests you do not want to execute.

A late Stop click does not replace a completed Roam outcome; cancellation is reported only when the engine records it. Roam durations must be positive, finite and at most 240 minutes; larger requests are rejected instead of silently shortened. Omitting a duration uses the project default within that range, while duration-like text inside a quoted command stays part of that command.

Broader refusals such as "no need to initialize", "you should not stop" and "I would rather not save" do not authorize those actions. Draft descriptions may still contain quoted titles and negative assertions. Ordered repeated tests keep separate result directories, reports and history entries even when they execute within one second; re-saving one result updates its own entry, and older history remains readable.

Watch cards retain the latest 200 completed events and all pending changes. The default knowledge store rejects redirected project directories, including Windows junctions. Explicitly configured external persistence directories remain supported. Switching back to the project's default provider restores its generic `ARGUS_API_KEY`, `ARGUS_MODEL`, and `ARGUS_BASE_URL` settings; another provider uses its own configured settings.

Watch captures its starting file versions before reporting that it is active, so edits immediately after acknowledgement remain observable.

Managed Docker knowledge uses a separate project-owned Qdrant container and an inspected, dynamically allocated localhost port. Each container requires its own generated API key, kept in Docker's configuration and passed privately to the client. Existing store handles recheck container ownership before remote operations; the credential also prevents a different Qdrant container from accepting a request if the port changes hands during that operation. Keys are not put in project files or Docker command arguments. `argus knowledge docker up`, `status` and `down` select the same project-owned Qdrant resource. An explicitly configured `knowledge.vector_url` with `knowledge.type: external` remains an operator-selected service; its isolation is the operator's responsibility. An explicit graph `knowledge.persist_dir` does not change the managed service's project storage authority.

The old global `argus-qdrant` container is not adopted or stopped automatically. If it is still writing this project's storage, inspect its mount and stop it yourself before starting the new container; preserve the data directory. If a container's ownership or storage cannot be verified, Argus reports guidance and the knowledge factory falls back to JSON. For running Linux containers created through `/proc/PID/fd/FD`, Argus checks the mounted directory's actual filesystem identity with container `stat`, so the creating process's exit or descriptor reuse is not proof of ownership. If this check is unavailable, or a stopped container's old source is gone, operator-verified container removal and recreation may be required against the retained data.

Inspecting default knowledge in a fresh folder asks you to set up the project first. Resetting knowledge while the store is disabled reports an error. If a named test disappears before a run starts, Argus rejects the entire requested list so you can refresh and choose again. Malformed history records are skipped while valid results remain available. A rejected roam launch is an error, and a report path appears only after that report exists.

### Explore project memory

Choose **Knowledge** in the sidebar or ask “What have you learned over time?” Select a target, expand the map and pick a screen to see visits, saved times, issues and the actions connecting it to other screens. Follow incoming or outgoing links to explore alternate routes and loops. **Timeline** sorts screens by first observation. Search by screen, action or issue, or filter for revisits and flagged screens.

These are observations saved by Argus for the project. They can guide future runs without changing model weights. Missing dates and session totals depend on the store. A screen without an issue marker may still contain problems. The map reads a bounded local snapshot and warns about partial results. It does not start a model, download embeddings or query a remote vector database. Some target names and typed values are hidden. Refresh after a run finishes to load new observations.

The Knowledge card describes the actual store, including JSON fallback from optional backends. JSON uses keyword retrieval and has no vector backend. Chroma/Qdrant and embedding labels distinguish unverified initialization from known unavailability. Constructing these labels does not initialize clients, download models, or perform connectivity checks. An initialized Qdrant client alone does not establish service availability.

On macOS and other hosts without secure descriptor-backed directory paths, JSON is the default project knowledge backend when no type is configured. Explicit default Chroma/Docker selection stops with configuration guidance on those hosts; use `knowledge.type: json`, or an explicitly configured, operator-approved `knowledge.persist_dir` for the existing backend behavior. Full native macOS anchoring for these optional backends remains future work.

Conversations are stored in per-user application data and separated by project. A window reload reconnects to jobs and watch mode still owned by the current backend. After a process restart, an interrupted job is shown as **Outcome unknown**; check persisted history and ATES evidence before retrying. Malformed saved cards show a recovery message instead of preventing startup. Closing flushes the latest conversation and waits for a successful save. A failed or uncertain save keeps the window open for recovery, even when model configuration is invalid. Watch cards continue updating in their original conversation while you use another chat.

## Capsule readiness

The environment picker selects Local or Capsule execution for the session. Local execution shares the host; Capsule execution requires a configured provider, supported virtualization host, and prepared image. Selecting Capsule never silently falls back to Local.

`ARGUS_EXECUTION_ENVIRONMENT` accepts only `local` or `capsule`. Other values show a configuration error and block execution; correct the value and restart the app.

The effective project and session environment accepts `local` or `capsule`. To fix a project default, choose **Settings → Project** and save the execution location. An explicit host policy takes precedence.

`/env` distinguishes manually prepared images from verified ISO-derived cache entries and reports configuration blockers. This inspection does not allocate a VM or contact a guest. VM and guest readiness are checked when a run starts.

Capsule sessions accept only `auto`, `hyperv`, or `libvirt` as the effective provider. Invalid selections are rejected before jobs start; choose a valid session provider or correct the project/environment setting. Local execution remains usable when an unused Capsule provider setting is invalid.

> **Known problems (2027-01-01):** no Capsule can start yet ([issue register](usability-issues.md#added-on-2026-12-31)). On Windows, the readiness check can also say that a correct switch "needs a usable host IPv4 address", and then **Install Windows in Hyper-V** is refused ([ARG-28](usability-issues.md#added-on-2027-01-01)). Changing the switch does not help.

Open **Settings → Capsules → Readiness** or ask “Check Hyper-V”. The read-only check lists what needs attention. Expand the passed checks to see what Argus could verify. If a Capsule run is blocked, choose **Capsule setup** in chat.

1. On Windows, confirm Hyper-V is running and your signed-in account can manage VMs. If Windows denies access, ask an administrator to review the account. Sign out and back in after a membership change. Use a dedicated Internal switch with a host IPv4 address.
2. Under **Prepared disk**, select a Generation 2 Windows VHDX that already has the secure Argus agent configured for the interactive test session. Choose the guest HTTPS CA, enter its matching bootstrap token, select the switch and save. Keep tokens out of chat. See the [Hyper-V guest guide](capsules-hyperv.md).
3. Return to **Readiness**. Once the checks pass, choose **Test guest boot** and confirm. Argus attempts to start a disposable VM, authenticate the guest and remove the VM. This operation runs no test target and makes no model request. Check the hypervisor if cleanup cannot be confirmed.
4. Choose **Capsule** in the environment picker for your session or save it as the project default. Verify the saved model under **Settings → Model** before starting Roam.

If Windows reports a pending Hyper-V membership change, save your work and sign out of Windows. Sign back in and run **Check readiness** again. Closing Argus alone leaves the session unchanged.

### Prepare Windows from an ISO

In **Settings → Capsules → Build from ISO**, select Windows 11, browse to a local installer and choose **Inspect ISO**. Argus reads the file without mounting it. It lists matching profiles in the English (US) x64 installation image for 23H2 or 24H2. This requires an unsplit `sources/install.wim` on UDF media. Check the reported SHA-256 against an independent, trusted publisher reference before installation. A recognized edition or a calculated digest alone cannot establish trust.

- **Save setup** remembers the ISO path, edition and machine settings for this project on this computer. It saves no installation approval. Reinspect the file after restarting.
- **Prepare guest files** also creates a support ISO and a machine profile in a new private folder under **Virtual machine and storage**. The Windows x64 package includes a matching offline Argus runtime. Other builds may require the operator's approved runtime ZIP, digest and version. Preparing these files starts no VM, accepts no terms and produces no bootable Windows disk.
- **Install Windows in Hyper-V** is a separate action. It requires a matching approved digest, appropriate license or evaluation rights, explicit confirmation, Hyper-V access, a dedicated Internal switch with host IPv4 and sufficient space. The temporary installer uses a new Generation 2 disk, Secure Boot, TPM 2.0 and blocked network traffic. The result stays quarantined as `guest.vhdx.pending`. Installer shutdown alone cannot confirm successful setup. Never rename this disk or use it as a prepared guest.
- **Build verified image** is unavailable for Windows until the native startup security checks pass. A pending disk cannot be selected for Roam or used in place of a verified published image. See the [OS provisioning guide](os-environment-provisioning.md).

Windows 11 Home media has no built-in trial. Skipping a key during installation does not grant a license. Microsoft offers [separate time-limited Windows Enterprise evaluation media](https://www.microsoft.com/en-us/evalcenter/download-windows-11-enterprise). Check Microsoft's eligibility, licensing, sign-in and activation requirements. Available downloads may use a different release or require network access unavailable to the isolated installer.

Windows ISO-derived production control remains blocked while protected bootstrap-media delivery is not natively verified. Linux provisioning requires a real libvirt/KVM host. Unit tests and the desktop starter test do not establish native ISO provisioning acceptance. Manually prepared compatibility guests remain a separate path with their documented trust requirements.

Enable **Retain a Failure Capsule** in the project settings for supported scripted Capsule runs. From a retained run, **Inspect Capsule** uses the matching verified image and project control registry to reconnect to the same VM, capture one observation, and return it to quarantine.
