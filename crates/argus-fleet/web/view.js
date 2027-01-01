/* Read-only view of every PC in a Fleet and the tests running on them.
 *
 * The page that `argus-next fleet start` opens uses it, and later the desktop app.
 * It only ever reads from the `source` it is given:
 *   overview()          every PC and the newest runs
 *   run(id)             one run in full, or null
 *   events(id, after)   canonical events after a sequence number, or null
 *   picture(id, stamp)  URL of the newest live picture, or null
 *
 * Names, step text and errors come from other PCs and are only ever set as text.
 */
"use strict";

const FleetView = (() => {
  const RUN_STATE = {
    running: ["Running", "live"], finishing: ["Finishing", "live"], passed: ["Passed", "good"],
    failed: ["Failed", "bad"], error: ["Error", "bad"], cancelled: ["Cancelled", "idle"],
    interrupted: ["Interrupted", "warn"], unknown: ["No contact", "warn"],
  };
  const STEP_STATE = {
    pending: ["Not started", "idle"], running: ["Running", "live"], passed: ["Passed", "good"],
    failed: ["Failed", "bad"], error: ["Error", "bad"], cancelled: ["Cancelled", "idle"],
    skipped: ["Skipped", "idle"], outcome_unknown: ["Outcome unknown", "warn"],
  };
  const PC_STATE = { online: ["Online", "good"], attention: ["Online", "warn"], offline: ["Offline", "bad"] };
  const STEP_KIND = { step: "Step", assert: "Check", setup: "Setup", teardown: "Clean-up" };
  const ACTION = {
    click: "Clicking", double_click: "Double-clicking", right_click: "Right-clicking", type: "Typing",
    key: "Pressing a key", scroll: "Scrolling", menu: "Opening a menu", wait: "Waiting", navigate: "Opening a page",
    run: "Running a command", execute: "Running a command", report_bug: "Reporting a finding", done: "Wrapping up",
  };
  const ADAPTER = { cli: "Command test", browser: "Browser test", "desktop-gui": "Desktop test", "linux-gui": "Desktop test" };
  const POLL_MS = 2000;

  function el(tag, attrs, ...children) {
    const node = document.createElement(tag);
    if (tag === "button") node.type = "button";
    for (const [key, value] of Object.entries(attrs || {})) {
      if (value == null || value === false) continue;
      if (key === "class") node.className = value;
      else if (key === "text") node.textContent = value;
      else if (key.startsWith("on")) node.addEventListener(key.slice(2).toLowerCase(), value);
      else node.setAttribute(key, value === true ? "" : value);
    }
    node.append(...children.flat().filter((child) => child != null && child !== false));
    return node;
  }

  function duration(seconds) {
    const s = Math.max(0, Math.floor(seconds));
    if (s < 60) return s + " s";
    if (s < 3600) return Math.floor(s / 60) + " min " + (s % 60) + " s";
    if (s < 86400) return Math.floor(s / 3600) + " h " + Math.floor((s % 3600) / 60) + " min";
    return Math.floor(s / 86400) + (s < 172800 ? " day" : " days");
  }
  const ago = (seconds) => (seconds < 15 ? "just now" : duration(seconds) + " ago");
  const plural = (n, one, many) => n + " " + (n === 1 ? one : many || one + "s");
  const gigabytes = (mb) => (mb / 1024).toFixed(mb < 10240 ? 1 : 0) + " GB";
  const badge = ([label, tone]) => el("span", { class: "fleet-badge tone-" + tone, text: label });

  function mount(root, source, options = {}) {
    const state = { view: null, pc: "", run: "", detail: null, log: [], picture: null, image: null, error: "", stopped: false };
    const summary = el("p", { class: "fleet-summary", role: "status" });
    const pcs = el("div", { class: "fleet-list" });
    const runs = el("div", { class: "fleet-list" });
    const detail = el("section", { class: "fleet-detail", "aria-label": "Test details" });
    root.classList.add("fleet-view");
    root.replaceChildren(summary, el("div", { class: "fleet-columns" },
      el("section", { class: "fleet-column", "aria-label": "PCs" }, el("h2", { text: "PCs" }), pcs),
      el("section", { class: "fleet-column", "aria-label": "Tests" }, el("h2", { text: "Tests" }), runs), detail));
    let timer = null;
    let busy = false;
    let again = false;

    // Redrawing must not steal the keyboard: the same item gets focus back.
    function redraw(box, nodes) {
      const active = document.activeElement;
      const key = active && box.contains(active) ? active.getAttribute("data-key") : null;
      const top = box.scrollTop;
      box.replaceChildren(...nodes);
      box.scrollTop = top;
      if (key) box.querySelector('[data-key="' + CSS.escape(key) + '"]')?.focus({ preventScroll: true });
    }

    function drawSummary() {
      if (state.error) { summary.textContent = state.error; summary.classList.add("bad"); return; }
      summary.classList.remove("bad");
      const { pcs: all, runs: tests } = state.view;
      const offline = all.filter((pc) => pc.state === "offline").length;
      const going = tests.filter((run) => !run.ended && run.state !== "unknown").length;
      summary.textContent = !all.length ? "No PCs yet." : plural(all.length, "PC") +
        (offline ? ", " + offline + " offline" : ", all online") + " · " +
        (going ? plural(going, "test") + " running" : "no tests running");
    }

    function drawPcs() {
      const { pcs: all, at } = state.view;
      const card = (pc) => {
        const memory = pc.capacity && pc.capacity.memory_mb
          ? gigabytes(pc.capacity.available_memory_mb) + " of " + gigabytes(pc.capacity.memory_mb) + " memory free" : "";
        const lines = [
          pc.state === "offline" ? (pc.last_seen ? "Last seen " + ago(at - pc.last_seen) : "Hasn't reported yet")
            : pc.running.length ? plural(pc.running.length, "test") + " running" : "Nothing running",
          pc.state === "offline" ? "" : pc.conditions.length ? "Check this PC: " + pc.conditions.join(", ") : memory,
        ];
        return el("div", { class: "fleet-pc" },
          el("button", { class: "fleet-card", "data-key": "pc:" + pc.id, "aria-pressed": String(state.pc === pc.id),
            onClick: () => { state.pc = state.pc === pc.id ? "" : pc.id; draw(); } },
          el("span", { class: "fleet-card-top" }, el("b", { text: pc.name }), badge(PC_STATE[pc.state])),
          el("span", { class: "fleet-muted", text: [pc.here ? "This PC" : "", pc.os].filter(Boolean).join(" · ") }),
          lines.filter(Boolean).map((line) => el("span", { text: line }))),
          options.pcActions ? options.pcActions(pc) : null);
      };
      redraw(pcs, all.length ? all.map(card) : [el("p", { class: "fleet-muted", text: "PCs appear here once they join." })]);
    }

    function drawRuns() {
      const shown = state.view.runs.filter((run) => !state.pc || run.pc === state.pc);
      const card = (run) => el("button", { class: "fleet-card", "data-key": "run:" + run.id,
        "aria-pressed": String(state.run === run.id), onClick: () => select(run.id) },
      el("span", { class: "fleet-card-top" }, el("b", { text: run.name }), badge(RUN_STATE[run.state] || RUN_STATE.error)),
      el("span", { class: "fleet-muted", text: run.pc_name + " · " +
        (run.ended ? ago(state.view.at - run.last_report) : duration(run.elapsed)) }),
      el("span", { text: progressText(run) }),
      !run.ended && run.kind !== "roam" && run.steps_total ? progressBar(run) : null);
      const group = (title, list) => list.length ? [el("h3", { text: title }), ...list.map(card)] : [];
      const nodes = [...group("Running", shown.filter((run) => !run.ended)), ...group("Finished", shown.filter((run) => run.ended))];
      redraw(runs, nodes.length ? nodes : [el("p", { class: "fleet-muted",
        text: state.pc ? "This PC hasn't reported a test yet." : "Tests appear here as soon as Argus runs one on any of these PCs." })]);
    }

    function progressText(run) {
      const found = run.findings ? plural(run.findings, "finding") : "";
      if (run.kind === "roam") return [plural(run.actions, "action"), found || (run.ended ? "no findings" : "")].filter(Boolean).join(" · ");
      if (!run.steps_total) return run.ended ? "Ended before its first step" : "Starting";
      return [run.steps_done + " of " + plural(run.steps_total, "step"),
        run.steps_failed ? run.steps_failed + " failed" : "", found].filter(Boolean).join(" · ");
    }

    function progressBar(run) {
      const bar = el("progress", { class: "fleet-progress", max: run.steps_total, "aria-label": progressText(run) });
      bar.value = run.steps_done;
      return bar;
    }

    function drawDetail() {
      const run = state.detail;
      if (!run) {
        return redraw(detail, [el("div", { class: "fleet-empty" },
          el("b", { text: state.run ? "Loading…" : "Pick a test" }),
          el("span", { text: state.run ? "" : "Its steps, findings and live picture show up here." }))]);
      }
      if (state.image) state.image.alt = "Latest picture of the app under test on " + run.pc_name;
      const picture = el("div", { class: "fleet-picture" },
        state.image || el("p", { text: run.picture.reason || "Loading the picture…" }));
      const action = !run.ended && run.last_action && run.last_action.type
        ? el("p", { class: "fleet-now" }, el("b", { text: "Now: " }), ACTION[run.last_action.type] || "Working") : null;
      const steps = run.kind === "roam" ? [] : [el("h3", { text: "Steps" }), run.steps.length
        ? el("ol", { class: "fleet-steps" }, run.steps.map(stepRow)) : el("p", { class: "fleet-muted", text: "No steps reported." })];
      const findings = run.findings ? [el("h3", { text: "Findings" }), el("ul", { class: "fleet-findings" },
        run.findings_list.map((item) => el("li", null, el("b", { text: item.title || "Finding" }),
          el("span", { class: "fleet-muted", text: item.severity }),
          item.description ? el("p", { text: item.description }) : null)))] : [];
      redraw(detail, [
        el("header", { class: "fleet-card-top" }, el("h2", { text: run.name }), badge(RUN_STATE[run.state] || RUN_STATE.error)),
        el("p", { class: "fleet-muted", text: [run.pc_name, ADAPTER[run.adapter] || "", run.kind === "roam" ? "free roam" : "",
          run.environment === "capsule" ? "in a Capsule" : "directly on the PC", (run.ended ? "took " : "") + duration(run.elapsed)].filter(Boolean).join(" · ") }),
        run.state === "unknown" ? el("p", { class: "fleet-note", text: "That PC stopped answering, so this test may still be going. It catches up when the PC is back." }) : null,
        run.state === "interrupted" ? el("p", { class: "fleet-note", text: "Argus closed on that PC before this test finished." }) : null,
        run.target ? el("p", { class: "fleet-target", text: run.target }) : null,
        run.error ? el("p", { class: "fleet-note bad", text: run.error }) : null,
        picture, action, ...steps, ...findings,
        run.details ? null : el("p", { class: "fleet-muted", text: "That PC shares progress only. Step texts and errors stay there." }),
        logSection(run),
      ].filter(Boolean));
    }

    function stepRow(step, index) {
      const kind = STEP_KIND[step.kind] || "Step";
      const note = step.note || {};
      return el("li", null, el("span", { class: "fleet-card-top" },
        el("span", { text: step.text || kind + " " + (index + 1) }), badge(STEP_STATE[step.state] || STEP_STATE.outcome_unknown)),
      step.attempt > 1 || step.seconds != null ? el("span", { class: "fleet-muted",
        text: [step.attempt > 1 ? "Attempt " + step.attempt : "", step.seconds != null ? step.seconds.toFixed(1) + " s" : ""].filter(Boolean).join(" · ") }) : null,
      ["expected", "actual", "note"].filter((key) => note[key]).map((key) => el("span", { class: "fleet-target",
        text: ({ expected: "Expected: ", actual: "Got: ", note: "" })[key] + note[key] })));
    }

    function logSection(run) {
      const box = el("details", { class: "fleet-log", open: state.logOpen },
        el("summary", { "data-key": "log", text: "Evidence log" }));
      box.addEventListener("toggle", () => { if (box.open !== !!state.logOpen) { state.logOpen = box.open; refresh(); } });
      if (state.logOpen) {
        box.append(el("p", { class: "fleet-muted", text: "In the exact order that PC recorded it. Times are that PC's own clock." }),
          el("ol", null, state.log.map((event) => el("li", null,
            el("time", { datetime: event.occurred_at, text: new Date(event.occurred_at).toLocaleTimeString() }), " ",
            event.type.toLowerCase().replaceAll("_", " ")))));
        if (state.log.length < state.logTotal) box.append(el("p", { class: "fleet-muted", text: "Loading more…" }));
      }
      return box;
    }

    function draw() {
      drawSummary();
      if (!state.view) return;
      drawPcs();
      drawRuns();
    }

    // Nothing of the test that was shown before may stay.
    function choose(id) {
      if (state.run === id) return;
      Object.assign(state, { run: id, detail: null, log: [], logTotal: 0, logOpen: false, stamp: "" });
      setPicture(null);
    }

    function select(id) {
      choose(id);
      drawRuns();
      drawDetail();
      refresh();
    }

    function setPicture(url) {
      if (state.picture && state.picture.startsWith("blob:")) URL.revokeObjectURL(state.picture);
      state.picture = url;
      // The same image is drawn again each time. A new one would be empty for a moment.
      state.image = url && el("img", { src: url });
    }

    async function loadDetail() {
      const id = state.run;
      if (!id) return drawDetail();
      const run = await source.run(id);
      if (state.run !== id || state.stopped) return;
      if (!run) { choose(""); drawRuns(); return drawDetail(); }
      if (!run.picture.available) { setPicture(null); state.stamp = ""; }
      else if (run.picture.stamp !== state.stamp) {
        const url = await source.picture(id, run.picture.stamp);
        if (state.run !== id || state.stopped) { if (url && url.startsWith("blob:")) URL.revokeObjectURL(url); return; }
        if (url) { setPicture(url); state.stamp = run.picture.stamp; }
      }
      if (state.logOpen) {
        const more = await source.events(id, state.log.length);
        if (state.run !== id || state.stopped) return;
        if (more) {
          state.log = state.log.concat(more);
          state.logTotal = more.length >= 200 ? Infinity : state.log.length;
        }
      }
      state.detail = run;
      drawDetail();
    }

    async function refresh() {
      if (busy) { again = true; return; }
      busy = true;
      clearTimeout(timer);
      try {
        const view = await source.overview();
        if (state.stopped) return;
        state.view = view;
        state.error = "";
        if (state.pc && !view.pcs.some((pc) => pc.id === state.pc)) state.pc = "";
        // Nothing chosen yet: a test that is running is what people came to see.
        const going = view.runs.find((run) => !run.ended && run.state !== "unknown");
        if (!state.run && going) choose(going.id);
        draw();
        await loadDetail();
      } catch (error) {
        state.error = "Lost contact with Argus on this PC. Trying again…";
        drawSummary();
      } finally {
        busy = false;
        if (!state.stopped) {
          timer = setTimeout(refresh, again || (state.logOpen && state.logTotal === Infinity) ? 0 : document.hidden ? POLL_MS * 5 : POLL_MS);
          again = false;
        }
      }
    }

    // Out of sight it polls slowly; coming back must not show an old picture.
    const seenAgain = () => { if (!document.hidden) refresh(); };
    document.addEventListener("visibilitychange", seenAgain);
    drawDetail();
    refresh();
    return { refresh, stop() {
      state.stopped = true;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", seenAgain);
      setPicture(null);
    } };
  }

  return { mount, el, ago };
})();
