# What Argus is missing: comparison and ranked gaps

Date: 2026-12-31, updated 2027-01-01. Source examined: `main` at `316be2a` (v0.1.8), plus the pull requests that were open that day, #34–#41 and #43–#47. Later the same day #44, #46 and #48 (the signed copy of #37, which contained #36) were merged; the text below says where that changes something. On 2027-01-01 `main` gained the operator's desktop app of December 25 (#52, #53), with #49, #51 and #38 with #41 below it. What that changes was checked at `fb0cbfe` and is marked "since January 1". No published version contains that app; the newest is 0.1.12.

**Status: research record and order of work. It does not claim that anything below is implemented. The operator decided on 2026-12-31 that new features are built in the Rust version first ([Amendment C](rearchitecture/specification.md#19-amendment-c--rust-first)).**

The operator's goal is an Argus that has no equivalent. This page compares what Argus does today with the products, open-source tools and papers that do the same jobs, and ranks what is missing. The requirements that follow from it are in [trusted verdicts](trusted-verdicts.md), [recorded steps](recorded-steps.md), [Fleet](fleet.md) and [Amendment C](rearchitecture/specification.md#19-amendment-c--rust-first).

## 1. Result

- **No single part of Argus is unique today.** Plain-language tests, throwaway VMs, many machines and signed evidence each exist elsewhere, often in a more finished form.
- **No product or project read for this page joins them.** None combined: desktop, browser and command line in one test format; a fresh VM per run on the user's own PCs; one live view across those PCs; a pass that is backed by an independent check; and a result package that a third party can verify offline.
- **The part nobody was found to offer in a finished product is the trustworthy pass.** Research shows that AI testers often declare success wrongly (section 4). Argus 0.1.8 had the same defect (GAP-01), and PR #44 fixes the outcome. Finishing that, and then proving that a test can fail (GAP-07), is what would set Argus apart. Watching several PCs and working Capsules are needed to compete, but others already have both.

"None found" is a statement about the pages listed in section 7, read on the date above. It is not proof that nothing exists.

## 2. What Argus 0.1.8 does, checked in the code

This table describes `316be2a`. The documents quoted from `docs/` have been corrected since.

| Area | What the documents said | What the code does |
|---|---|---|
| Verdict of a plain-language step | The website says the model "gets no vote" in verification. [ATES](ates.md#non-goals) says a model's interpretation is not equivalent to an observed fact. | A step passes when the model replies `done` with `success: true` (`argus/engine/runner_impl.py`, `_run_nl_step`). Reproduced: a program that prints `hello`, one step asking for a total of 500, no assertion, no action. Result: pass, exit 0, evidence `passed` and `bound_verified`. *Since PR #44 such a step is reported as unproven, and does not pass under `strict`.* |
| Assertions | "Executed deterministically" | True, but each one looks once and does not wait (`check_assertion`). Text that appears one second after launch fails. Ten kinds; none for absence, patterns, values, counts, files or pictures. *Since PR #44 checks wait up to 5 seconds.* |
| Fleet | `docs/fleet.md`: "not yet implemented". README, website, `docs/README.md`: "execution plane implemented". | Neither is right. Identity, enrollment, heartbeats, placement, Node execution and evidence transport exist as tested Python modules (`argus/fleet`, about 4,500 lines). There is no network code, no Control Center or Node program, no command and no screen. The PR #23 acceptance gate has not been shown on two real machines. |
| ATES | `docs/ates.md`: "not yet implemented by the Argus runtime" | Implemented for `run` and `roam`: events, privacy, artifacts, finalization, manifests, and JSON, Markdown, HTML and JUnit reports per run. Not implemented: evidence profiles and signing of manifests. The JUnit file names the run identifier, not the test. |
| Capsules | "Implemented" for Hyper-V and libvirt | **No Capsule can start, on Linux or on Windows,** in any version up to 0.1.12. On Linux the network filter drops all IP traffic; on Windows Argus never finds the PC's own address ([ARG-19, ARG-20, ARG-24](usability-issues.md#added-on-2026-12-31)). It fails closed: the test stops instead of running without isolation. The repairs are on `main` since [PR #57](https://github.com/Varun-SV/Argus/pull/57) and pass on real Hyper-V and KVM hosts with Ubuntu guests. On a Linux host the app can build the Ubuntu image itself; that works on `main`. On Windows, setup needs a hand-made guest image and certificate. Images built by Argus stay blocked on Hyper-V ([ADR-002](rearchitecture/adr-002-hyperv-protected-bootstrap.md)). No Windows guest has been run yet. |
| Desktop testing on Linux | Listed as supported | Pictures and coordinates only. No elements are read, so `element_exists` can never pass and `text_visible` sees only the window title. *Since PR #44 `element_exists` is refused there before launch.* |
| Desktop testing on macOS | macOS installers are published | The desktop adapter stops with "macOS support is on the roadmap". Browser and command line only. |
| Repeat runs | – | Every plain-language step calls the model again on every run. Nothing is recorded for replay. |
| Settings | – | 6 of 84 settings could be changed from the command line or the desktop app (audit of 2026-12-11). *Since January 1 it is 53 of 84: 47 more in the desktop app, none in the command line.* |

## 3. Comparison

"Not found" means that the page read does not mention it.

| | Desktop, browser and command line | Fresh machine per run, on your own PCs | Many machines, watched live | Repeat without the model | How a pass is decided | Signed evidence | Self-hosted |
|---|---|---|---|---|---|---|---|
| **Argus today** | Windows and Linux desktop (Linux without elements), Chromium, commands | Coded; starts on `main` since January 1 (PR #57), not in a published version | Modules only | No | An assertion; a step without one is marked unproven (PR #44) | Hashes only | Yes, MIT |
| **AskUI** | Desktop, web, mobile, embedded | Not found | Yes: device fleets, live run streaming | Prompt caching only | Agent compares with the expected result; two attempts per step | Not found; plain files | Yes, commercial, offline option |
| **Autify Aximo** | Web, mobile, Windows and macOS | Not found | Not found | Yes: records Playwright code | Agent compares with the expected result | Not found | Not found |
| **testRigor** | Web, mobile, Windows | No: a Windows PC you prepare | Not found | Not stated | Plain-English checks | Not found | Not found |
| **Midscene.js** | Web, mobile, desktop on three systems | Not found | Concurrency settings | Yes: planning and locator cache | Model assertions and waits | Not found | Yes, MIT |
| **Momentic** | Web and mobile | Not found | Not stated | Yes: step cache | Element checks poll; AI checks never cached | Not found | Not found |
| **openQA** | Whole operating systems, screen and serial console | Yes: a VM per job | Yes: workers on many hosts, web interface, video | Scripted | Screenshot matches and scripts | Not found | Yes, GPLv2 |
| **sandbox-mcp** | Windows apps, driven by another agent | Yes: Windows Sandbox, one at a time | No | No | Left to the agent | Audit log, unsigned | Yes, MIT |
| **App Sandbox** | Not a test tool | Windows and Ubuntu VMs built unattended from an ISO | Several VMs on one PC | – | – | – | Yes, MIT |
| **Cua** | Not a test tool; drives desktops on three systems | Ephemeral Linux and macOS sandboxes | Own computers and cloud, live streams | – | Benchmarks only | Not found | Yes |
| **TestMu Embody** | Linux and macOS desktops, phones | Hosted; wiped after each lease | Not found | No | Left to the agent | Not found | No |
| **UFO³ Galaxy** | Windows, Linux, Android; a task agent, not a tester | No | Yes: one task across devices | No | – | Not found | Yes |
| **Devin, Cursor cloud agents** | Their own code changes | Hosted VM (Cursor also on own machines) | Not found | No | A person watches the video | Not found | Partly |
| **Chainloop, JFrog Evidence** | Not test tools | – | – | – | Take results from other tools | Yes: signed attestations | Yes / commercial |
| **NovaFabric** (paper) | Any agent run | – | – | Partly | Does not judge whether the verdict is right | Yes: signature, timestamp, witnessed log | Yes, Apache-2.0 |

The closest single rival is **AskUI**: plain-language tests on desktop, web and mobile, on a fleet, with live streaming and an offline option. The closest open-source system for the machine side is **openQA**: a fresh VM per job, many worker hosts, a test matrix and video. It needs scripts and reference pictures, and the pages read do not cover Windows applications.

## 4. What the research says about AI verdicts

| Finding | Source |
|---|---|
| The best of two web test agents gave a correct verdict in about 60% of 113 manual test cases. | Chevrot et al., arXiv 2504.01495 |
| Plain-language tests run by a model are unsound by nature. Of eight local models, only one (70B) stayed above the authors' quality threshold. | Salva and Taguelmimt, arXiv 2509.19136 |
| Agents claimed success in 45–48% of their failures in two of three tau2-bench domains. No model judge scored above 0.65 AUROC at detecting it there. | Advani, arXiv 2606.09863 |
| Earlier automatic judges accepted at least 22–45% of failed runs. Writing the criteria from the task alone, before seeing the run, was one of four principles that brought this to about 1–8%. | Rosset et al., arXiv 2604.06240 |
| Turning the specification into explicit conditions before and after each step gave 96% precision and 96% recall on seeded web defects. | WebTestPilot, arXiv 2602.11724 |
| Checking with program access as well as the screen, and abstaining when evidence is missing, lowered false acceptance. | VeriCUA, arXiv 2610.40578 |
| Looking at the live application to check it can change the state being checked. | Long and Zhang, NeurIPS 2026 workshop |
| Exploring agents miss defects because they pursue the task and blame themselves. The best system reached an F1 of 48.9%. | GUITester, arXiv 2601.04500 |
| Text placed on the screen redirected computer-use agents in 10–83% of end-to-end attacks, depending on the model. | RedTeamCUA, arXiv 2505.21936 |

Two web tools already ask whether a test can fail by breaking the application on purpose: Mutek, and the method described by TestChimp for Playwright. Neither covers desktop applications or command-line programs.

## 5. Ranked gaps

Size: **S** is one pull request; **M** is a few; **L** is many, or needs work on a real virtualization host.

| Rank | ID | Missing | Why it matters | Who has it | Size | Depends on |
|---:|---|---|---|---|---|---|
| 1 | GAP-01 | **A pass that something other than the model confirms** ([VER](trusted-verdicts.md#3-verdicts)) | Argus 0.1.8 can report a verified pass for something that did not happen. By rule R-7 this is a critical defect. Every other feature multiplies it. PR #44 fixes the outcome, and since January 1 the evidence reports on `main` say which steps no check confirmed. Proposed checks are still missing. | Research only (WebTestPilot, VeriCUA) | M for the rest | – |
| 2 | GAP-02 | **Capsules that start reliably**: one setup path, help with making a guest, all blockers shown at once, commands to list and clean up | Up to 0.1.12 no Capsule can start on either system; the repairs are on `main` ([PR #57](https://github.com/Varun-SV/Argus/pull/57)), not published. Since January 1 the app has a readiness page, prepares a Windows guest, and builds an Ubuntu image that works on Linux hosts. Open: one setup path, and commands to list and clean up. The isolation claim rests on it, and so do GAP-07, 09 and 10. | openQA, sandbox-mcp, App Sandbox | L | ADR-002 decision; a Windows PC for the Windows guest. The rest runs on GitHub's hosted runners |
| 3 | GAP-03 | **One live view of runs on several PCs** ([Fleet](fleet.md#observed-runs)) | Asked for by the operator. The modules exist and nothing uses them. | AskUI, openQA, UFO³ | L | Rust core and evidence reading |
| 4 | GAP-04 | **Checks that wait, and more kinds of checks** ([CHK](trusted-verdicts.md#4-checks)) | Waiting is on `main` since PR #44. Checks for absence, values, counts, files and pictures are missing. | Momentic, Playwright, Midscene | S | – |
| 5 | GAP-05 | **Signed result package and `argus verify`** ([SIG](trusted-verdicts.md#7-signed-result-packages)) | Lets another person check a result without trusting the PC that made it. | Chainloop, JFrog, NovaFabric; none for GUI test verdicts | M | GAP-01 |
| 6 | GAP-06 | **Replay of recorded steps without the model** ([recorded steps](recorded-steps.md)) | Lower cost, faster runs, the same path each time, and runs with no model available. | Momentic, Autify, Midscene, Playwright agents | M | GAP-01, 04 |
| 7 | GAP-07 | **Proof that a test can fail** ([FLT](trusted-verdicts.md#5-proof-that-a-test-can-fail)) | Shows that a green result means something. Capsules let Argus break the environment safely, which web-only tools cannot do for desktop applications. | Mutek, for web only | M; L inside Capsules | GAP-01, 06; 02 for desktop |
| 8 | GAP-08 | **Text on the screen cannot give Argus orders** ([UNT](trusted-verdicts.md#6-untrusted-application-content)) | The application under test is untrusted input to a model that can act. | Not found in the test tools read | M | GAP-01 |
| 9 | GAP-09 | **Start and queue runs on other PCs** | Turns watching into using them. | openQA, Qate, Selenium Grid | L | GAP-02, 03 |
| 10 | GAP-10 | **One test across many systems** ([matrix](environment-matrix.md)) | "Works on Windows 11, fails on Ubuntu" in one table. | openQA | L | GAP-02, 09 |
| 11 | GAP-11 | **Elements on the Linux desktop; any desktop testing on macOS** | Linux desktop checks cannot work today, and macOS users get an installer without desktop testing. | AskUI, Midscene, Cua Driver | M (Linux), L (macOS) | – |
| 12 | GAP-12 | **A door for CI and coding agents**: suite-level JUnit with test names, a GitHub Action, an MCP server | Coding agents now test their own work. Argus can be the independent checker they call. | sandbox-mcp, TestMu Embody, openQA (read-only) | S–M | GAP-01 |
| 13 | GAP-13 | **Test files that scale**: variables, data tables, shared steps, saved sign-in, tags, parallel runs | One file per case does not hold beyond a few dozen tests. | AskUI (CSV), Midscene (hooks, concurrency) | M | – |
| 14 | GAP-14 | **Exploration that reports real defects**: repeat a finding before reporting it, separate an application fault from an agent mistake, keep the Capsule | Free-roam is the feature people notice first. Findings are one model's opinion. Since January 1 the regression drafts keep the real target, and the result says when nothing was covered. | GUITester (research) | M | GAP-02 to keep the Capsule |
| 15 | GAP-15 | **A visual record of each run** | Rivals show a video or a picture per step. Argus keeps a picture only on failure. | Devin, Cursor, testRigor, openQA, AskUI | M | ATES privacy rules |
| 16 | GAP-16 | **Settings from the command line, and the rest in the desktop app** | Since January 1 the app can change 47 more of the 84 audited settings. 31 are left; five of them are fixed on purpose. Most of the others have no setting at all, such as a visible browser, time limits and the size of an answer. The command line can still save none, and the verdict policy can be changed only in the file. | – | S–M | – |
| 17 | GAP-17 | **A published accuracy figure** ([ACC](trusted-verdicts.md#8-measured-accuracy)) | A claim of trustworthy verdicts needs a measured false-pass rate. | Papers | M | GAP-01 |
| 18 | GAP-18 | **Publish what is already merged.** Everything that waited on 2026-12-31 is merged: #49 (0.1.11) and #38 with #41 (0.1.12) are published, #51 is on `main` | The desktop app of December 25 is on `main` and in no published version. Nobody has tried it by hand on a Windows PC as part of this work. [ARG-31](usability-issues.md#added-on-2027-01-01) is repaired. The Capsule repairs (#57), all page text in browser checks (#58), an existing default model (#59), the step counts in the evidence reports (#60), an Ubuntu image that the app builds itself (#67) and a portable Windows ZIP that opens after a download (#69) are on `main` too, and equally unpublished. Every Windows x64 build opens the packaged app and runs its sample test (#66); on GitHub's machines, not on a person's PC. | – | S | The operator decides when |
| 19 | GAP-19 | **Signed Windows and macOS installers** | Unsigned installers trigger a system warning. | Not checked | S | Paid certificates; operator decision |
| 20 | GAP-20 | **Linux Capsules on a Windows PC** | Lets one Windows PC run both families. | App Sandbox | L | GAP-02; [specification §17](rearchitecture/specification.md#17-first-feature-after-the-switch-linux-capsules-on-windows-hosts) |

**Not recommended now:** phones, API testing and a hosted cloud. AskUI, Midscene, Autify and Momentic are well ahead there, and none of it makes the verdict more trustworthy.

### The desktop app of December 25

The operator's newer code is on `main` since January 1. It is a much larger desktop app. Compared with the gaps above:

- **It closes or narrows** GAP-16 (47 more settings), and in the register ARG-08, ARG-09, ARG-11 and ARG-13, with parts of ARG-01, 02, 03, 10 and 12 ([state](usability-issues.md#state-of-the-items-on-2027-01-01)).
- **It adds what no gap named:** a ChatGPT plan as the model provider, so that a user needs no API key; managing local models; deleting runs with their evidence; semantic memory without a database; and a map of what Argus learned. Of the products in section 3, none was checked for these.
- **It respects the verdict rules.** Since #53 the result cards and the run history show steps that no check confirmed.
- **It has no place yet** for other PCs (GAP-03, GAP-09), one test on several systems (GAP-10) or replay (GAP-06).
- **Reading it found four defects**, ARG-28 to ARG-31. Two are in the new code (28 and 31), two became visible with it. ARG-28, ARG-29 and ARG-31 are repaired on `main`; ARG-30 is open.
- **It changes the size of the Rust version.** The plan was written for the smaller app of PR #28. Which app the Rust version keeps is decision [D-1](rearchitecture/specification.md#202-decision-d-1-which-app-the-rust-version-keeps), which is the operator's.

Its rules are written down in [Desktop app: rules](desktop-app-rules.md).

### Desktop design in PR #43

PR #43 is an interactive design for the desktop app with sample data, and contains no runtime code. It is on `main` as a [document](design/desktop-workspace/README.md) since 2026-12-31. The app of December 25 already has its pages for tests, history and settings. What the design adds is a review before every start that names each blocker and links to its setup, and a run inspector.

- **It needs** the step results of [VER-02](trusted-verdicts.md#3-verdicts). In the design a step without a check ends as "Passed", and so does a test that has no check at all. That is GAP-01 again, now in the interface.
- **It has no place yet** for other PCs, one test on several systems or replay. Its Environments screen is the natural home for other PCs.
- **It differs from a recorded decision.** [Amendment B, E-1](rearchitecture/specification.md#18-amendment-b--reconciliation-decisions) keeps the desktop interface unchanged in the Rust version. Building this design would replace E-1, which is part of decision D-1.

## 6. Order of work

**Proposed**, in line with the Rust-first decision. The ranking in section 5 says what matters most. The order below also follows what depends on what in the [Rust plan](rearchitecture/specification.md#12-migration-plan). The phase of each gap is in [§19.4](rearchitecture/specification.md#194-which-phase-each-gap-belongs-to).

| Step | Gaps | Where |
|---|---|---|
| 1. Correct the verdicts | Done: GAP-01 for the outcome and the waiting part of GAP-04 (PR #44), and the Capsule security fix (PR #46). The operator accepted the step counts in the evidence reports on 2027-01-01 ([amendment, Part 1](rearchitecture/ates-additive-fields.md#3-part-1-verdict-counts-in-reports-with-no-new-evidence)), and they are built. Next, once the operator accepts it: the limit on actions from GAP-08 ([R-10](rearchitecture/specification.md#193-rules-proposed)). The rest of GAP-18 is merged since. What is left there is publishing the desktop app of December 25 | Python line |
| 2. Rust core and the reading half of the evidence | Ground for everything below | P1, start of P2 |
| 3. One live view of several PCs | GAP-03. It only reads runs, so it can come [before the other Fleet work](rearchitecture/specification.md#195-p7a-the-view-of-several-pcs-earlier-than-the-rest-of-fleet) and can watch PCs that still run the Python version | P7a |
| 4. Signed results | GAP-05 | P2 |
| 5. Engine | The rest of GAP-01, 04 and 08, elements on the Linux desktop (GAP-11), then GAP-06, the first part of GAP-07 and GAP-14. From here Argus does something that no tool read for this page does | P3, P4 |
| 6. Desktop app, Capsules | GAP-15, 12 and the rest of 16; GAP-02, the rest of GAP-07, and keeping the Capsule of a finding (GAP-14) | P5, P6 |
| 7. Switch and after | GAP-09, 17, 19; then GAP-20, 10, 11 (macOS) and 13 | P7b, P8, after the switch |

The cost of this order would have been that Capsules (rank 2) come late, and no Capsule works until then (ARG-19, ARG-24). As the operator decided on 2027-01-01, the finished repairs went into the Python version first (PR #57, on `main`), so this part of GAP-02 does not wait for P6.

## 7. Sources and limits

Vendor pages describe their own products and were not tested. Some were read from copies one to twelve weeks old. The openQA live view was not confirmed from its own documentation; its worker, scheduler, matrix and video features were.

- AskUI: [tests](https://www.askui.com/validate), [device fleets](https://www.askui.com/solutions/device-fleets), [enterprise fit](https://docs.askui.com/docs/concepts/enterprise-fit)
- [Autify Aximo](https://autify.com/products/aximo) · [Autify's comparison of eleven tools](https://autify.com/blog/agentic-testing-tools)
- [testRigor desktop testing](https://support.testrigor.com/support/solutions/articles/154000226591-how-to-automate-native-desktop-testing-with-testrigor) · [Midscene.js](https://github.com/web-infra-dev/midscene) · [Momentic step cache](https://momentic.ai/docs/reliability/step-cache)
- [Playwright test agents](https://playwright.dev/docs/test-agents) · [Qate](https://qate.ai/blog/windows-desktop-testing-guide) · [Selenium Grid 4.41](https://www.selenium.dev/blog/2026/selenium-grid-4-41-deep-dive/)
- openQA: [documentation](https://open.qa/docs), [MCP support](https://www.suse.com/c/openqa-mcp-support/)
- [sandbox-mcp](https://github.com/shanselman/sandbox-mcp) · [App Sandbox](https://github.com/jamesstringer90/appsandbox) · [Cua](https://github.com/trycua/cua) · [TestMu Embody](https://www.testmuai.com/use-cases/embody/test-your-desktop-app-on-a-clean-linux-and-a-clean-mac/) · [UFO³ Galaxy](https://microsoft.github.io/UFO/galaxy/overview)
- [Devin testing and recordings](https://docs.devin.ai/work-with-devin/testing-and-recordings) · [Cursor cloud agents](https://cursor.com/docs/cloud-agents/capabilities)
- [Chainloop](https://github.com/chainloop-dev/chainloop) · [JFrog Evidence](https://docs.jfrog.com/governance/docs/evidence-management) · [in-toto predicates](https://github.com/in-toto/attestation/blob/v1.0.2/spec/predicates) · [evaluation receipt mappings, Internet-Draft](https://www.ietf.org/archive/id/draft-gruszka-evaluation-receipt-mappings-00.html)
- [Mutek](https://dev.to/dab0s/would-your-ai-written-tests-fail-if-the-app-were-broken-i-built-mutek-to-find-out-4nj2) · [TestChimp on tests that can fail](https://testchimp.io/blog/check-ai-written-playwright-tests-can-fail/)
- Papers: [2504.01495](https://arxiv.org/abs/2504.01495), [2509.19136](https://arxiv.org/abs/2509.19136), [2606.09863](https://arxiv.org/abs/2606.09863), [2604.06240](https://arxiv.org/abs/2604.06240), [2602.11724](https://arxiv.org/abs/2602.11724), [2610.40578](https://arxiv.org/abs/2610.40578), [three-state audit](https://neurips.cc/virtual/2026/172894), [2601.04500](https://arxiv.org/abs/2601.04500), [2505.21936](https://arxiv.org/abs/2505.21936), [2609.12582 (NovaFabric)](https://arxiv.org/abs/2609.12582)
