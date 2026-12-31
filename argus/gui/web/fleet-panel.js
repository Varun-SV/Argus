/* The PCs screen of the desktop app: setup on top of the shared read-only view. */
"use strict";

(() => {
  const { el } = FleetView;
  const $id = (id) => document.getElementById(id);
  const bridge = () => window.pywebview.api;
  let view = null;       // the mounted FleetView, while watching
  let watchedBefore = "";

  async function ask(name, ...args) {
    const answer = await bridge()[name](...args);
    if (!answer.ok) throw new Error(answer.error);
    return answer;
  }

  const source = {
    overview: async () => (await ask("fleet_overview")).view,
    run: async (id) => (await ask("fleet_run", id)).run,
    events: async (id, after) => (await ask("fleet_events", id, after)).events,
    picture: async (id) => (await ask("fleet_picture", id)).url,
  };

  // Runs one action from a button and reports trouble next to it.
  function action(label, status, work, attrs = {}) {
    const button = el("button", { class: "btn hov", text: label, ...attrs, onClick: async () => {
      button.disabled = true;
      status.className = "fleet-status";
      status.textContent = "Working…";
      try { status.textContent = (await work()) || ""; }
      catch (error) { status.className = "fleet-status error"; status.textContent = error.message || "Argus could not do that. Try again."; }
      finally { button.disabled = false; }
    } });
    return button;
  }
  const statusLine = () => el("p", { class: "fleet-status", role: "status" });

  function joinCard() {
    const status = statusLine();
    const code = el("textarea", { id: "fleet-code", spellcheck: "false", autocomplete: "off", placeholder: "argus-…" });
    const details = el("input", { type: "checkbox", id: "fleet-details" });
    const submit = action("Join", status, async () => {
      if (!code.value.trim()) throw new Error("Paste the join code from the other PC first.");
      const answer = await ask("fleet_join", code.value, details.checked);
      code.value = "";
      render(answer);
    }, { class: "btn dark" });
    return el("section", null, el("h2", { text: "Let another PC watch this one" }),
      el("p", { text: "On the other PC, open this screen and choose Add a PC. Paste its code here." }),
      el("label", { class: "stack", for: "fleet-code" }, "Join code", code),
      el("label", { for: "fleet-details" }, details, el("span", { text: "Also share step text, error text and live pictures of the app under test. This PC's own desktop is never shown." })),
      el("div", { class: "fleet-actions" }, submit), status);
  }

  function reportingCard(reporting) {
    const status = statusLine();
    const text = { connected: "Connected. Tests you run here show up there.", connecting: "Trying to connect. Tests carry on and are sent later.",
      blocked: "Stopped, because a different program answered at that address.", removed: "The other PC removed this one. Join again with a new code.",
      stopped: "Not reporting right now." }[reporting.state] || reporting.state;
    const details = el("input", { type: "checkbox", id: "fleet-share" });
    details.checked = reporting.shares_details;
    details.addEventListener("change", async () => {
      try { await ask("fleet_share", details.checked); status.textContent = details.checked ? "Tests that start from now on include details." : "Details already sent are being deleted there."; }
      catch (error) { status.className = "fleet-status error"; status.textContent = error.message; details.checked = !details.checked; }
    });
    return el("section", null, el("h2", { text: "This PC reports to " + reporting.to }), el("p", { text }),
      reporting.detail && reporting.state !== "connected" ? el("p", { class: "fleet-muted", text: reporting.detail }) : null,
      el("label", { for: "fleet-share" }, details, el("span", { text: "Share step text, error text and live pictures too" })),
      el("div", { class: "fleet-actions" },
        reporting.state === "stopped" ? action("Start reporting", status, async () => render(await ask("fleet_reconnect"))) : null,
        action("Stop letting it watch", status, async () => {
          if (!window.confirm("Stop reporting to " + reporting.to + "?")) return "";
          const answer = await ask("fleet_leave");
          render(answer, answer.told ? "" : reporting.to + " didn't answer. Remove this PC there too.");
        })), status);
  }

  function watchCard() {
    const status = statusLine();
    return el("section", null, el("h2", { text: "Watch your other PCs from here" }),
      el("p", { text: "See each PC, the tests running on it and their results. You can only watch: nothing on another PC can be started or changed from here." }),
      el("p", { class: "fleet-muted", text: "If Windows asks, allow Argus on private networks only." }),
      el("div", { class: "fleet-actions" }, action("Start watching", status, async () => render(await ask("fleet_watch")), { class: "btn dark" })), status);
  }

  async function addPc() {
    const card = $id("fleet-add");
    const status = statusLine();
    try {
      const answer = await ask("fleet_join_code");
      const code = el("textarea", { readonly: true, "aria-label": "Join code", id: "fleet-new-code" });
      code.value = answer.code;
      const copy = el("button", { class: "btn dark", text: "Copy", onClick: async () => {
        code.select();
        let copied = false;
        try { await navigator.clipboard.writeText(code.value); copied = true; } catch (error) { copied = document.execCommand("copy"); }
        status.textContent = copied ? "Copied." : "Press Ctrl+C to copy the selected code.";
      } });
      card.replaceChildren(el("section", null, el("h2", { text: "Add a PC" }),
        el("p", { text: "On the other PC, open Argus, choose PCs, and paste this code under Let another PC watch this one. Without the app, run argus fleet join there." }), code,
        el("p", { class: "fleet-muted", text: "Works once, until " + new Date(answer.expires_at * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) + ". Anyone who has it can add a PC, so share it privately." }),
        el("div", { class: "fleet-actions" }, copy, el("button", { class: "btn hov", text: "Done", onClick: () => { card.hidden = true; card.replaceChildren(); } })), status));
      card.hidden = false;
      code.focus();
      code.select();
    } catch (error) {
      status.className = "fleet-status error";
      status.textContent = error.message;
      card.replaceChildren(status);
      card.hidden = false;
    }
  }

  function pcActions(pc) {
    if (pc.here) return null;
    return el("button", { class: "fleet-remove", "data-key": "remove:" + pc.id, text: "Remove", "aria-label": "Remove " + pc.name, onClick: async () => {
      if (!window.confirm("Remove " + pc.name + "? Its own results stay on that PC.")) return;
      try { await ask("fleet_remove", pc.id); } catch (error) { window.alert(error.message); }
      if (view) view.refresh();
    } });
  }

  function stopView() {
    if (view) view.stop();
    view = null;
    watchedBefore = "";
  }

  function render(status, note = "") {
    if (!$id("fleet-dialog").open) return;
    const watching = status.watching !== "off";
    $id("fleet-add-btn").hidden = !watching;
    $id("fleet-stop-btn").hidden = status.watching !== "here";
    const cards = [];
    if (!watching) cards.push(watchCard());
    if (status.reporting) cards.push(reportingCard(status.reporting));
    else if (!watching) cards.push(joinCard());
    $id("fleet-setup").replaceChildren(...cards);
    $id("fleet-setup").hidden = !cards.length;
    $id("fleet-note").textContent = note;
    if (!watching) { stopView(); $id("fleet-view").replaceChildren(); }
    else if (!view) view = FleetView.mount($id("fleet-view"), source, { pcActions });
    watchedBefore = JSON.stringify(status);
  }

  async function open() {
    const dialog = $id("fleet-dialog");
    if (!dialog.open) dialog.showModal();
    $id("fleet-note").textContent = "";
    try { render(await ask("fleet_status")); }
    catch (error) { $id("fleet-note").textContent = error.message; }
  }

  // The connection state changes on its own; redraw only when it really did,
  // so nothing is lost while somebody is typing a code.
  setInterval(async () => {
    if (!$id("fleet-dialog").open || !watchedBefore) return;
    try {
      const status = await ask("fleet_status");
      if (JSON.stringify(status) !== watchedBefore && !document.activeElement?.closest("#fleet-setup")) render(status);
    } catch (error) { /* the view itself reports a lost connection */ }
  }, 3000);

  $id("fleet-btn").addEventListener("click", open);
  $id("fleet-add-btn").addEventListener("click", addPc);
  $id("fleet-close").addEventListener("click", () => $id("fleet-dialog").close());
  $id("fleet-stop-btn").addEventListener("click", async () => {
    if (!window.confirm("Stop watching? Tests on the other PCs carry on, and you can start again any time.")) return;
    try { render(await ask("fleet_stop_watching")); } catch (error) { $id("fleet-note").textContent = error.message; }
  });
  $id("fleet-dialog").addEventListener("close", () => { stopView(); $id("fleet-add").hidden = true; $id("fleet-add").replaceChildren(); });
})();
