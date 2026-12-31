# Desktop app: rules for sign-in, history, memory and guest preparation

Version: **v0.1 / DRAFT for operator review.** Date: 2027-01-01.

**Status: describes code that is on `main`** at `fb0cbfe`: the desktop app of December 25, 2026, which came in with PR #52 and was joined with the fixes of December 31 in PR #53. No published version contains it (the newest is 0.1.12). The behaviour had no specification before. Everything here was read from the code and its tests. Nothing was tried on a Windows PC for this page. Lines marked **Gap** name what is missing. Lines marked **Rust** are proposed for the Rust version ([Amendment D](rearchitecture/specification.md#20-amendment-d--the-december-25-desktop-app)).

How to use the app is in the [desktop app guide](desktop-app.md). This page lists what must stay true when the code changes. Keywords MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. ChatGPT plan as a model provider

Code: `argus/providers/chatgpt.py`. Tests: `tests/test_chatgpt_plan.py`.

- PLN-01. Sign-in happens in the user's own browser, with an authorization code, PKCE, `state` and `nonce`. Argus waits for the answer on `127.0.0.1` at a free port, for at most 3 minutes, and accepts it only on `/auth/callback` with the expected `state`. The user can cancel.
- PLN-02. The identity token's signature, issuer, audience and nonce MUST be verified before an account is saved. Signing in again MUST NOT change which person an account belongs to.
- PLN-03. Tokens live in the per-user secret store, in a folder of their own (`ChatGPT`), and are renewed under a lock that all windows share. They MUST NOT reach the page, a project file, a log or an error message.
- PLN-04. A project file holds only `providers.chatgpt.model` and `providers.chatgpt.binding`, a random reference. The account is found through the binding, the project's folder and the model together. A copied or moved project, or one whose model was edited by hand, has no account until the user chooses one again.
- PLN-05. A project cannot change where the requests go: `base_url` is ignored, redirects are refused, and no proxy from the environment is used. **Gap:** sign-in therefore does not work on a network that requires a proxy.
- PLN-06. Argus MUST NOT switch to an API key or another provider by itself, also when the plan's limit is reached.
- PLN-07. A reply counts only when the service reports it as completed. A partial reply is an error.
- PLN-08. Signing out removes the account's tokens on this computer for every project, asks OpenAI to revoke them, and says so when that could not be confirmed.
- PLN-09. **Gap:** the command line can use a selection that was made in the app, but cannot sign in.
- PLN-10. **Rust:** the service is a preview with its own [limits](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) (for example `store: false`, streaming only, no output limit and no temperature). It is offered for [open-source or locally hosted apps](https://developers.openai.com/siwc/token-sharing-open-source); a paid or remotely hosted app has to ask OpenAI first. Read both pages again before P1 builds the provider.

## 2. Deleting run history

Code: `argus/gui/run_history.py`, `argus/gui/history_cards.py`. Tests: `tests/test_run_history_management.py`.

- HIS-01. Only finished results that Argus itself wrote in the open project can be deleted, and only after a preview that says how many. The confirmation works once. If anything changed since the preview, nothing is deleted.
- HIS-02. Deleting a result removes its report, pictures, result files and history entry. The run's evidence goes with it, but only after it was verified as complete and as belonging to that result by its identity, kind and time.
- HIS-03. These stay: runs in progress, results with a kept Failure Capsule, evidence that another result still uses, results whose evidence cannot be verified, saved tests, regression drafts and project memory.
- HIS-04. The files are first moved aside together, and moved back if one move fails. Then exactly the previewed files are erased. If erasing fails, the app says that some files are left.
- HIS-05. Deleting removes a whole run. It is never a way to change one. A run's evidence MUST NOT be edited, and no part of it is deleted alone.
- HIS-06. **Gap:** copies outside the project are not touched, such as an exported package or, later, a run that another PC mirrored ([Fleet monitoring](fleet-monitoring.md#7-fixtures-and-open-points)). The [guide](desktop-app.md#manage-chats-and-results) says so for exports.

## 3. Chats

Code: `argus/gui/conversation.py`, `argus/gui/web/chats.js`. Tests: `tests/test_chat_management.py`, `tests/test_desktop_chat.py`.

- CHT-01. For a model reply, Argus sends at most the last 12 text messages of the current chat, 2,000 characters each and 8,000 together, with the request and project context such as test names. Result cards and slash commands are not sent.
- CHT-02. Earlier messages and test names are data. Only the current message can ask for an action, and only the button on the proposal starts it ([propose-then-confirm](rearchitecture/specification.md#2-architectural-invariants-carried-over)).
- CHT-03. Branching or editing a message makes a new chat. It never starts a job and never copies a waiting proposal.
- CHT-04. Deleting a chat leaves test results and project memory alone.

## 4. Project memory

Code: `argus/knowledge/embeddings.py`, `argus/knowledge/json_store.py`, `argus/gui/knowledge_tree.py`. Tests: `tests/test_knowledge.py`, `tests/test_knowledge_tree.py`.

- MEM-01. `knowledge.embedding_backend` is `sentence-transformers` (default) or `ollama`. With `ollama`, `knowledge.embedding_url` MUST be an address on the same computer, without credentials or a path. Neither a proxy nor a redirect is used.
- MEM-02. `knowledge.type: semantic` keeps the JSON files and adds two fields to each line of `states.ndjson` and `bugs.ndjson`: `embedding` and `embedding_key`. The key is a hash of backend, address and model. A vector with another key or size is ignored, and the line is compared by keywords. This is how CFG-06 is met here.
- MEM-03. Chroma and Qdrant collections carry the key and the vector size in their names, except those of the old default model, so that existing data stays usable.
- MEM-04. A model that failed once is not asked again until the project's memory is opened anew. The app shows the backend as unavailable and that keywords are used.
- MEM-05. The knowledge map reads a bounded copy of the local files. It starts no model, downloads nothing and hides texts that look like secrets.

## 5. Models in Ollama

Code: `argus/gui/ollama_manager.py`, `argus/gui/ollama_desktop.py`, `argus/gui/ollama_runtime.py`. Tests: `tests/test_ollama_*.py`.

- OLM-01. Downloading, updating and removing work only with an Ollama service on the same computer, one at a time across the app's windows.
- OLM-02. Removing a model needs a review first. It is refused when the model changed since, or when this project uses it for chat or memory.
- OLM-03. Argus starts Ollama only from its standard Windows location and never installs it. It opens the download page.
- OLM-04. A model that cannot chat is refused as the chat model, and the reason is named (CFG-04).

## 6. Preparing a Windows guest

Code: `argus/gui/windows_guest.py`, `argus/gui/capsule_media.py`, `HyperVProvisioner.install_candidate`. Tests: `tests/test_windows_guest_setup.py`, `tests/test_capsule_media.py`.

- GST-01. Inspecting an ISO reads the file. It is not mounted. The app shows its SHA-256 and the Windows 11 editions it can install, and says that neither proves where the file comes from.
- GST-02. "Prepare guest files" writes a support ISO and a profile into a new private folder. It starts no virtual machine and accepts no terms.
- GST-03. An installation needs two separate confirmations (the Windows licence and the installation) and an approved SHA-256 that equals the inspected one. All inputs are checked again before the start.
- GST-04. The result is `guest.vhdx.pending`. The app does not offer it as a prepared disk or a published image, and refuses its ending. That the installer shut down does not show that Windows is ready.
- GST-05. Saved settings never contain a confirmation or an approved digest.
- GST-06. The readiness page and the boot test never fall back to local execution, and readiness changes nothing on the computer. **Gap:** both look for the PC's own address in a place where the Hyper-V hosts checked so far report nothing. With that answer readiness cannot pass and the installation cannot start ([ARG-28](usability-issues.md#added-on-2027-01-01)).

## 7. Settings and keys

Code: `argus/gui/project_settings.py`, `argus/config.py`. Tests: `tests/test_gui_workspace.py`, `tests/test_config.py`.

- SET-01. A key entered in the app goes to the per-user secret store. The project file holds `api_key_ref`, which works only for that folder and that provider on that computer. Anywhere else the provider's key variable applies, as before.
- SET-02. A saved key MUST NOT follow a project to another endpoint. The user enters it again or clears it.
- SET-03. A model key cannot be used as a Capsule token.
- SET-04. The app saves only when the file is still the one it showed. It keeps a copy first when saving would drop comments.
- SET-05. An endpoint that the form cannot show, for example one with credentials in it, is never sent to the page and stays as it is.
- SET-06. **Gap:** `verdicts.policy` can be changed only in the file, although an older project has to choose it before the strict rule applies ([VD-1](trusted-verdicts.md#3-verdicts)).

## 8. Folders that lead elsewhere

Code: `argus/_path_safety.py`. Tests: `tests/test_path_safety.py`, `tests/test_secrets.py`, `tests/test_run_history_management.py`.

- PTH-01. Links and Windows junctions are refused for `.argus` and its parts, the secret store, run history, the app's window locks and private Capsule folders, so that a prepared project cannot make Argus write or delete elsewhere.
- PTH-02. For the secret store, the window locks, private Capsule folders and a chosen memory folder the whole path is checked, not only the last part. The system's own links are allowed: `/tmp`, `/var` and `/etc`, and those on the way to the user's own folders, that is, the home folder, the application-data folders and the folder that holds `ARGUS_GUI_STATE_DIR`, these included. A home folder moved to another disk with a link or junction therefore works. On Linux and macOS such a link counts only when it belongs to root or to the user. Every link below these folders is refused, Argus's own folders included.
- PTH-03. **Rust:** only links and junctions count, that is, reparse points that stand for another path. Folders that OneDrive synchronizes are reparse points as well. Windows [hides that from `python.exe`](https://bugs.python.org/issue39312), but not from every program, so a check for the bare attribute could refuse a project in such a folder. Not tried with the packaged `Argus.exe`.
