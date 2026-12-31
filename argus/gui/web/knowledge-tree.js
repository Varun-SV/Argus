/* A read-only view of saved project knowledge. Keep its contents out of chat history. */
"use strict";

async function openKnowledgeTree(target = "", preferences = {}) {
  if (!hasWorkspace() || !canLeaveWorkspace()) return;
  const panel = workspacePanel("Knowledge map");
  panel.classList.add("knowledge-map");
  const status = statusLine();
  panel.append(status);
  workspaceStatus(status, "Reading saved project memory…");
  let data;
  try {
    data = await api().knowledge_tree(target);
  } catch {
    data = { ok: false, error: "Could not read the knowledge map. Check the project’s memory settings." };
  }
  if (!panel.isConnected) return;
  const keys = data.targets || [];
  const pickTarget = choice(keys.length ? keys.map(key => [key, key]) : [["", data.ok ? "No saved targets" : "Targets unavailable"]],
    data.target, { "aria-label": "Saved target", disabled: !keys.length });
  if (keys.length && !keys.includes(data.target)) {
    pickTarget.prepend(new Option("Choose a saved target", "", true, true));
  }
  pickTarget.addEventListener("change", () => openKnowledgeTree(pickTarget.value));
  const tools = h("div", { class: "km-tools" }, h("label", {}, "Target", pickTarget));
  const refresh = workspaceButton("Refresh", () => openKnowledgeTree(data.target || target, preferences));
  const settings = workspaceButton("Memory settings", () => openSettings("knowledge"));
  const foot = h("div", { class: "km-footer" }, h("p", { text:
    "Project memory saves screen states, transitions and issues to guide future runs without retraining the model." }),
    settings);
  panel.replaceChildren(tools, status);
  workspaceStatus(status, data.message || data.error, data.ok ? "" : "error");
  const unlinked = (data.findings || []).filter(issue => !issue.state_id);
  if (unlinked.length) {
    panel.append(h("details", { class: "workspace-details", open: !data.states.length },
      h("summary", { text: "Issues without a matching state (" + unlinked.length + ")" }),
      unlinked.map(knowledgeIssue)));
  }
  if (data.ok && data.states.length) {
    renderKnowledgeMap(data, panel, tools, preferences);
  } else {
    tools.classList.add("km-empty-tools");
    if (!unlinked.length) panel.append(h("div", { class: "km-empty" },
      h("h2", { text: data.ok ? "No saved screens yet" : "Map unavailable" }),
      data.ok ? workspaceButton("Start Roam", () => openRoamForm(), true) : null));
  }
  tools.append(refresh);
  panel.append(foot);
}

// The graph can have loops, disconnected screens and several routes to the
// same screen. Show each state once, and keep every link in its inspector.
function knowledgeForest(data) {
  const nodes = [...data.states].sort((a, b) => (a.first_seen ?? Infinity) - (b.first_seen ?? Infinity))
    .map((s, i) => ({ ...s, number: i + 1, children: [], incoming: [], outgoing: [], issues: [] }));
  const byId = new Map(nodes.map(node => [node.id, node]));
  for (const edge of data.transitions) {
    const source = byId.get(edge.source), dest = byId.get(edge.target);
    if (!source || !dest) continue;
    source.outgoing.push({ edge, other: dest });
    if (source !== dest) dest.incoming.push({ edge, other: source });
  }
  for (const finding of data.findings) byId.get(finding.state_id)?.issues.push(finding);
  const roots = [];
  const seen = new Set();
  for (const root of [...nodes.filter(n => !n.incoming.length), ...nodes]) {
    if (seen.has(root)) continue;
    roots.push(root);
    root.depth = 0;
    seen.add(root);
    const queue = [root];
    for (const node of queue) for (const { other } of node.outgoing) {
      if (seen.has(other)) continue;
      seen.add(other);
      other.parent = node;
      other.depth = node.depth + 1;
      node.children.push(other);
      queue.push(other);
    }
  }
  return { nodes, roots, byId };
}

function knowledgeDate(seconds, brief = false) {
  const date = new Date(seconds * 1000);
  if (seconds == null || !Number.isFinite(date.getTime())) return "Not recorded";
  return date.toLocaleString(undefined, brief ? { dateStyle: "medium" } :
    { dateStyle: "medium", timeStyle: "short" });
}

function firstSeenLabel(seconds) {
  if (seconds == null) return h("span", { text: "Not recorded" });
  const date = new Date(seconds * 1000);
  return h("span", {}, knowledgeDate(seconds, true),
    h("time", { datetime: date.toISOString(), text: date.toLocaleTimeString(undefined, { timeStyle: "medium" }) }));
}

function knowledgeIssue(issue) {
  const info = [issue.severity, issue.timestamp == null ? null : knowledgeDate(issue.timestamp)];
  return h("div", { class: "km-issue" }, h("strong", { text: issue.title }),
    h("small", { text: info.filter(Boolean).join(" · ") }));
}

function renderKnowledgeMap(data, panel, tools, prefs) {
  const { roots, nodes, byId } = knowledgeForest(data);
  const hasIssues = n => n.bug_found || n.issues.length;
  const visits = n => n.visits == null ? "Visits unknown" : fmt(n.visits) + (n.visits === 1 ? " visit" : " visits");
  const search = h("input", { type: "search", "aria-label": "Search knowledge", placeholder: "Search screens, actions and issues",
    value: prefs.query || "", onInput: filterNodes });
  const filter = choice([["all", "All states"], ["issues", "With issues"], ["repeat", "Revisited"]],
    prefs.filter, { "aria-label": "Filter states", onChange: filterNodes });
  tools.append(search, filter);
  const stat = (count, text) => h("span", {}, h("b", { text: fmt(count) }), " " + text);
  const { counts } = data;
  const flagged = nodes.filter(hasIssues).length;
  const totalVisits = nodes.every(n => n.visits != null) ? nodes.reduce((sum, n) => sum + n.visits, 0) : null;
  const peakVisits = Math.max(0, ...nodes.map(n => n.visits ?? 0));
  const summary = h("div", { class: "km-counts" },
    stat(counts.states, counts.states === 1 ? "state" : "states"),
    Number.isSafeInteger(totalVisits) ? stat(totalVisits, totalVisits === 1 ? "visit" : "visits") : null,
    stat(counts.transitions, counts.transitions === 1 ? "transition" : "transitions"),
    stat(flagged, flagged === 1 ? "flagged state" : "flagged states"),
    counts.sessions == null ? null : stat(counts.sessions, counts.sessions === 1 ? "session" : "sessions"),
    h("span", { text: data.backend }));
  const map = workspaceButton("Map", () => switchView(false));
  const timeline = workspaceButton("Timeline", () => switchView(true));
  const matches = h("small", { role: "status" });
  const branches = nodes.filter(n => n.children.length);
  const allOpen = () => branches.every(n => prefs.expanded.has(n.id));
  const expand = workspaceButton("Expand all", () => {
    prefs.expanded = allOpen() ? new Set() : new Set(branches.map(n => n.id));
    render();
  });
  const viewport = h("div", { class: "km-viewport scroll", role: "region", "aria-label": "Saved states", tabindex: 0 });
  const inspector = h("section", { class: "km-inspector scroll", "aria-label": "State details", tabindex: 0 });
  const bar = h("div", { class: "km-bar" }, map, timeline, matches, expand);
  const caption = h("p", { class: "km-caption" });
  panel.append(summary, h("div", { class: "km-body" },
    h("div", { class: "km-left" }, bar, viewport, caption), inspector));

  prefs.expanded ??= new Set(branches.filter(n => n.depth < 2).map(n => n.id));
  let selected = byId.get(prefs.selected) || roots[0];
  const buttons = new Map();
  let results, visible, filtering;

  function switchView(isTimeline) {
    prefs.timeline = isTimeline;
    reveal(selected);
    render();
  }
  function reveal(node) {
    for (let p = node?.parent; p; p = p.parent) prefs.expanded.add(p.id);
  }
  function filterNodes() {
    prefs.query = search.value;
    prefs.filter = filter.value;
    const query = search.value.trim().toLocaleLowerCase();
    filtering = !!query || filter.value !== "all";
    results = nodes.filter(n => {
      if (filter.value === "issues" && !hasIssues(n)) return false;
      if (filter.value === "repeat" && !(n.visits > 1)) return false;
      return !query || [n.title, ...n.issues.map(i => i.title), ...n.outgoing.flatMap(t => t.edge.actions)]
        .some(text => text.toLocaleLowerCase().includes(query));
    });
    visible = new Set(results);
    if (filtering) {
      // Keep the path to each match, even when its parent did not match.
      for (const n of results) for (let p = n.parent; p; p = p.parent) visible.add(p);
    }
    if (!results.includes(selected)) selected = results[0];
    reveal(selected);
    render();
  }
  function navigate(node) {
    selected = node;
    if (!results.includes(node)) {
      search.value = "";
      filter.value = "all";
      filterNodes();
    } else if (!buttons.has(node)) {
      reveal(node);
      render();
    } else {
      showDetails();
    }
    buttons.get(node).focus({ preventScroll: true });
  }
  function stateButton(n) {
    const button = h("button", {
      class: "km-state" + (results.includes(n) ? "" : " km-context"),
      title: n.title, "aria-label": "State " + n.number + " · " + n.title + " · " + visits(n) +
        (hasIssues(n) ? " · Issue recorded" : ""), onClick: () => navigate(n),
    }, h("strong", { text: n.title }),
    h("small", {}, h("span", { text: "#" + n.number }), visits(n),
      hasIssues(n) ? h("b", { text: "Issue" }) : null),
    prefs.timeline && peakVisits && n.visits != null
      ? h("span", { class: "km-visits", "aria-hidden": "true" },
        h("span", { style: { width: (100 * n.visits / peakVisits) + "%" } }))
      : null);
    buttons.set(n, button);
    return button;
  }
  function branch(node) {
    const open = filtering || prefs.expanded.has(node.id);
    const children = node.children.filter(n => visible.has(n));
    const toggle = children.length && !filtering ? h("button", {
      class: "km-toggle", "aria-expanded": String(open), text: open ? "−" : "+",
      "aria-label": (open ? "Collapse " : "Expand ") + node.title, onClick: () => {
        if (open) prefs.expanded.delete(node.id);
        else prefs.expanded.add(node.id);
        selected = node;
        render();
        buttons.get(node).nextElementSibling.focus({ preventScroll: true });
      },
    }) : null;
    return h("li", {}, h("div", { class: "km-node" }, stateButton(node), toggle),
      open && children.length ? h("ul", {}, children.map(branch)) : null);
  }
  function render() {
    buttons.clear();
    map.setAttribute("aria-pressed", String(!prefs.timeline));
    timeline.setAttribute("aria-pressed", String(!!prefs.timeline));
    expand.hidden = prefs.timeline || !branches.length || filtering;
    expand.textContent = allOpen() ? "Collapse all" : "Expand all";
    matches.textContent = filtering ? results.length + " of " + nodes.length : "";
    caption.textContent = prefs.timeline ? "Ordered by first observation." +
      (peakVisits ? " Bars compare visits with the most visited screen." : "") :
      "Lines connect screens by saved transitions. Select a screen for all paths, including return visits.";
    if (!results.length) {
      viewport.replaceChildren(h("div", { class: "km-empty" },
        h("p", { text: "No states match these filters." }), workspaceButton("Clear filters", () => navigate(roots[0]))));
    } else if (prefs.timeline) {
      viewport.replaceChildren(h("ol", { class: "km-timeline" }, results.map(node =>
        h("li", {}, firstSeenLabel(node.first_seen), stateButton(node)))));
    } else {
      viewport.replaceChildren(h("ul", { class: "km-tree" }, roots.filter(n => visible.has(n)).map(branch)));
    }
    while (selected && !buttons.has(selected)) selected = selected.parent;
    showDetails();
  }
  function showDetails() {
    prefs.selected = selected?.id;
    for (const [n, button] of buttons) button.setAttribute("aria-pressed", String(n === selected));
    inspector.replaceChildren();
    if (!selected) return;
    renderStateDetails(inspector, selected, navigate);
    inspector.scrollTop = 0;
    const item = buttons.get(selected).getBoundingClientRect();
    const area = viewport.getBoundingClientRect();
    if (item.left < area.left + 16 || item.right > area.right - 16) viewport.scrollLeft += item.left - area.left - 20;
    if (item.top < area.top || item.bottom > area.bottom) viewport.scrollTop += item.top - area.top - area.height / 2 + item.height / 2;
  }
  filterNodes();
}

function renderStateDetails(box, node, navigate) {
  const heading = text => h("h3", { text });
  const fact = (label, value) => [h("dt", { text: label }), h("dd", { text: value })];
  box.append(h("small", { text: "State " + node.number }), h("h2", { text: node.title }),
    h("dl", {}, fact("Visits", node.visits == null ? "Not recorded" : fmt(node.visits)),
      fact("First seen", knowledgeDate(node.first_seen)), fact("Last seen", knowledgeDate(node.last_seen))));
  if (node.bug_found || node.issues.length) {
    box.append(heading("Recorded issues"));
    box.append(...node.issues.map(knowledgeIssue));
    if (!node.issues.length) box.append(h("p", { text: "Flagged during a run. No issue details are available in this local snapshot." }));
  }
  for (const [title, links] of [["Leads to", node.outgoing], ["Arrived from", node.incoming]]) {
    if (!links.length) continue;
    box.append(heading(title));
    for (const { edge, other } of links) {
      const info = [edge.actions.join(", "), edge.count > 1 ? fmt(edge.count) + " times" : "",
        edge.success == null ? "" : edge.success ? "Succeeded" : "Failed"].filter(Boolean);
      box.append(h("button", { class: "km-path hov", onClick: () => navigate(other) },
        h("span", { text: node === other ? "Same screen" : "#" + other.number + " · " + other.title }),
        h("small", { text: info.join(" · ") })));
    }
  }
  if (!node.outgoing.length && !node.incoming.length) box.append(h("p", { text: "No transitions recorded for this state." }));
}
