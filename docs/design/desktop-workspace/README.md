# Argus desktop workspace

> **Status: design proposal.** Nothing on this page is part of Argus. Every project, run, image and piece of evidence in the prototype is sample data. The Rust version is planned with an existing desktop app ([decisions E-1 and D-1](../../rearchitecture/specification.md#202-decision-d-1-which-app-the-rust-version-keeps)), so building this design needs its own decision first.
>
> One thing differs from how Argus judges a test: the prototype shows an instruction without a check after it as passed. Argus reports such a step as unproven, and an implementation has to do the same.

Download [Argus-Desktop-Prototype.html](Argus-Desktop-Prototype.html) and open it in a browser. The file includes the interface, its styles, and a simulation of the desktop workflow. It uses sample projects, providers, runs, images, and evidence. Browser storage keeps preview changes between visits when available.

## What changes in the design

The existing desktop starts with chat and puts run details in conversation cards. The current project guide also sends operators to the project configuration file to set up models. The prototype gives Tests, Run history, Environments, and Settings their own destinations. The initial screen opens with a failed checkout, with its expected and observed values visible together.

The launch review shows the exact test, location, runtime, and model requirements before reserving a run. Each blocking check links to the relevant setup screen. Returning to the launch review restores the selected environment and test. The resulting run keeps the settings it started with, even if the operator changes project defaults afterward.

## Walk through the prototype

| Try | What to look for |
| --- | --- |
| Open the initial checkout failure | Select any step and compare its expected and observed values. Open Evidence to inspect verification independently of the failed verdict. |
| Create a Command test with an exit-code check | Save the test, review preflight, and run it with zero model actions. Select a simulated failure or runtime error to inspect the resulting state. |
| Select the Windows 11 Capsule in preflight | Start stays disabled. Follow the setup link and return to the same launch review. |
| Stop a running test | The result settles as Cancelled after the current step. Earlier completed steps stay visible. |
| Open the retained Capsule under run RUN-0106 | Inspect the same Capsule and see its control generation advance before it returns to quarantine. |
| Build an Ubuntu sample image | Choose **Use sample media** and simulate the build. The uncertain-cleanup scenario ends without adding an image. |
| Open Roam and run the sample checkout | Turn the finding into a regression draft and supply an expected value in the test editor. |
| Press Ctrl+K or Command+K | Find a saved test or a workspace destination without leaving the keyboard. |

## Development handoff

Start with the navigation shell, test editor, run launch review, and run inspector. Those surfaces cover the first reliable test from setup through diagnosis. The file keeps design tokens, fixture data, views, and event handling in distinct sections so each can be ported into the desktop app.

| Surface | Desktop integration |
| --- | --- |
| Project workspace | Use project selection and project ownership through `open_project`, `app_info`, and the project lease. Replace the demo folder label with a native folder picker. |
| Tests and run launch | Use the test discovery and runner methods in `ArgusAPI`. The structured editor and project configuration methods in PR #35 are integration points. Build preflight from capabilities for the chosen adapter, provider, target, and environment. |
| Run inspector | Populate steps and progress from `job_status` and `live`. Show Stopping until the engine reports an outcome. Persist links using the run's stable identity. |
| Evidence | Read and verify canonical ATES evidence with `evidence`. Keep verification status separate from the execution verdict. The preview's downloadable JSON is a sample manifest. |
| Models and runtimes | Resolve credentials and connection status on the host. The UI receives credential availability and connection results. Use the project-scoped settings and secret store from PR #35. |
| ISO and Capsule operations | Keep image planning, provider ownership, verification, and publication in the provisioning layer. Map its canonical stages to the progress view. Expose blocked Windows bootstrap and uncertain cleanup as explicit states. |
| Failure Capsule inspection | Resolve the persisted Capsule with the verified image and control registry. Show Capsule identity, generation, and quarantine state when the host has confirmed them. |

### Acceptance criteria for implementation

- A new project can create and run a deterministic smoke test while model setup is incomplete.
- Preflight distinguishes missing credentials, unavailable model endpoints, missing runtimes, and unsupported execution environments. Capsule selection proceeds only with a ready Capsule.
- Editing a test or project default during a run leaves the run's captured inputs intact.
- An assertion failure, runtime error, cancellation, and uncertain outcome each remain distinguishable in history and the inspector.
- Evidence verification runs against the canonical manifest for the selected run. Failed tests can have verified evidence.
- Image publication and Capsule reconnection follow the provider and ownership checks in the runtime. An uncertain cleanup state stops publication and exposes recovery details.
- The key workflows fit a 1024 × 768 desktop window. Navigation, launch review, and test editing remain accessible with keyboard input and at narrow browser widths.
