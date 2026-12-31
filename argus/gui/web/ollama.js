/* Local Ollama library. Downloads belong to this project window, not the dialog. */
"use strict";

const OLLAMA_CATALOG = [
  ["gemma3:4b", "Gemma 3 · 4B", "Text and images", "3.4 GB"],
  ["qwen2.5vl:3b", "Qwen 2.5 VL · 3B", "Text and images", "3.2 GB"],
  ["gemma3:12b", "Gemma 3 · 12B", "Text and images", "8.2 GB"],
  ["qwen2.5:0.5b", "Qwen 2.5 · 0.5B", "Text only", "398 MB"],
  ["gemma3:1b", "Gemma 3 · 1B", "Text only", "806 MB"],
  ["llama3.2:3b", "Llama 3.2 · 3B", "Text only", "2.0 GB"],
];
const ollamaSize = (n) => {
  if (!Number.isFinite(n) || n <= 0) return "";
  const i = Math.min(4, Math.floor(Math.log10(n) / 3));
  return Number((n / Math.pow(1000, i)).toFixed(i ? 2 : 0)) + " " + ["B", "KB", "MB", "GB", "TB"][i];
};
const ollamaKey = (name) => name.toLowerCase().replace(/^library\//, "") + (name.includes(":") ? "" : ":latest");
let libraryPanel = null;
let downloadTimer = null;
let downloadVersion = 0;
let seenDownload = "";

$("ollama-transfer").addEventListener("click", () => openOllamaLibrary());
window.addEventListener("argusollamabusy", () => {
  const message = "Wait for the model download or cancel it in Ollama models before closing Argus.";
  if (libraryPanel?.isConnected) workspaceStatus(libraryPanel.notice, message);
  else window.alert(message);
});

function displayDownload(job) {
  const panel = libraryPanel;
  const visible = panel?.isConnected;
  const badge = $("ollama-transfer");
  const progress = job.total > 0 ? Math.min(100, Math.floor(job.completed * 100 / job.total)) : null;
  const amount = progress === null ? "" : progress + "%";
  badge.hidden = !job.running && visible;
  badge.textContent = job.running ? "Downloading " + (amount || "…") :
    job.status === "success" ? "Model ready" : "View download";
  badge.title = job.model + " · " + job.detail;
  if (!visible) return;
  if (!job.running) {
    panel.transfer.hidden = true;
    return;
  }
  const section = panel.transfer;
  section.hidden = false;
  if (section.dataset.job !== job.id) {
    const cancel = workspaceButton("Cancel download", () => workspaceAction(cancel, panel.notice, async () => {
      const result = await api().ollama_cancel(job.id);
      if (!result.ok) return workspaceStatus(panel.notice, result.error, "error");
      workspaceStatus(panel.notice, "");
      cancel.textContent = "Cancelling…";
      cancel.inert = true;
    }, "Stopping the download…"));
    section.replaceChildren(h("div", { class: "workspace-section-head" },
      h("strong", { text: job.model }), h("span", { class: "ollama-amount" })),
      h("progress", { max: 100, "aria-label": "Download progress" }),
      h("div", { class: "workspace-actions" }, h("small", { class: "ollama-phase" }), cancel));
    section.dataset.job = job.id;
  }
  section.querySelector(".ollama-amount").textContent = progress === null ? "" :
    (ollamaSize(job.completed) || "0 B") + " of " + ollamaSize(job.total) + " · " + amount;
  section.querySelector(".ollama-phase").textContent = job.detail;
  const bar = section.querySelector("progress");
  if (progress === null) bar.removeAttribute("value");
  else bar.value = progress;
}

function trackDownload(job) {
  clearTimeout(downloadTimer);
  const version = ++downloadVersion;
  const poll = async () => {
    if (state.closing || version !== downloadVersion) return;
    try {
      const { job: latest } = await api().ollama_progress();
      if (version !== downloadVersion || !latest || latest.id !== job.id) return;
      displayDownload(latest);
      if (!latest.running) {
        if (libraryPanel?.isConnected) await openOllamaLibrary();
        return;
      }
    } catch {
      if (version !== downloadVersion) return;
      if (libraryPanel?.isConnected) workspaceStatus(libraryPanel.notice, "Checking the download again…");
    }
    if (version === downloadVersion) downloadTimer = setTimeout(poll, 700);
  };
  displayDownload(job);
  downloadTimer = setTimeout(poll, 400);
}

async function openOllamaLibrary(notice = "", style = "success") {
  if (!hasWorkspace() || !canLeaveWorkspace()) return;
  const panel = workspacePanel("Ollama models");
  libraryPanel = panel;
  panel.classList.add("ollama-panel");
  panel.notice = statusLine();
  panel.transfer = h("section", { class: "workspace-card ollama-transfer", hidden: true });
  const refresh = workspaceButton("Refresh", () => openOllamaLibrary());
  const settings = workspaceButton("Model settings", () => openSettings("model"));
  const service = h("div", { class: "ollama-service" }, h("span", { class: "ollama-dot" }),
    h("div", { class: "workspace-row-title" }, h("strong", { text: "Checking Ollama…" }), h("small")));
  const toolbar = h("div", { class: "workspace-actions" }, service, refresh, settings);
  panel.append(toolbar, panel.notice, panel.transfer);
  let data;
  try { data = await api().ollama_library(); }
  catch { data = { ok: false, error: "Could not load the model library. Try Refresh." }; }
  if (!panel.isConnected) return;
  const job = data.job;
  const busy = !!job?.running;
  if (busy) trackDownload(job);
  else {
    $("ollama-transfer").hidden = true;
    if (job && job.id !== seenDownload) {
      seenDownload = job.id;
      if (!notice) {
        const current = data.models?.some(m => ollamaKey(m.name) === ollamaKey(job.model) && m.protected === "In use");
        notice = job.status === "success" ? job.model + " is installed." +
          (current ? " This project is already using it." : " Choose Use model to make it this project’s default.") :
          job.model + " · " + job.detail;
        style = job.status === "success" ? "success" : job.status === "cancelled" ? "" : "error";
      }
    }
  }
  service.classList.toggle("online", !!data.ok);
  service.querySelector("strong").textContent = data.ok ? "Ollama connected" : "Ollama unavailable";
  service.querySelector("small").textContent = data.endpoint || "Check your local endpoint";
  if (!data.ok) {
    workspaceStatus(panel.notice, data.error, "error");
    const start = workspaceButton("Start Ollama", () => workspaceAction(start, panel.notice, async () => {
      const result = await api().ollama_start();
      if (!result.ok) return workspaceStatus(panel.notice, result.error, "error");
      for (let i = 0; i < 12 && panel.isConnected; i++) {
        await new Promise(resolve => setTimeout(resolve, 1000));
        if (!panel.isConnected) return;
        const ready = await api().ollama_library();
        if (panel.isConnected && ready.ok) return openOllamaLibrary();
      }
      workspaceStatus(panel.notice, "Ollama is still unavailable. Check the endpoint, then choose Refresh.", "error");
    }, "Waiting for Ollama to start…"), true);
    const install = workspaceButton("Get Ollama", () => workspaceAction(install, panel.notice, async () => {
      const result = await api().ollama_download_page();
      workspaceStatus(panel.notice, result.ok ? "Install Ollama, then return here and choose Refresh." : result.error);
    }), true);
    const defaultLocal = data.endpoint === "http://127.0.0.1:11434";
    panel.append(h("div", { class: "workspace-actions" }, defaultLocal && data.can_start ? start :
      (data.can_install ? install : null),
      h("span", { class: "workspace-muted", text: data.can_install ?
        "Already installed? Open Ollama and choose Refresh." : "Start the local service to download and use models." })));
  } else if (notice) workspaceStatus(panel.notice, notice, style);
  panel.append(downloadPicker(panel, data, !data.ok || busy));
  if (!data.ok) return;
  if (data.activation_error) panel.append(h("p", { class: "workspace-muted", text: data.activation_error }));
  panel.append(h("div", { class: "workspace-section-head" },
    h("strong", { text: "Installed models" }), h("span", { text: data.models.length + " on this computer" })));
  if (data.models.length) {
    const list = h("div", { class: "workspace-list" });
    panel.append(list);
    const inspect = data.models.map(model => installedRow(panel, list, data, model, busy));
    // Avoid opening a separate HTTP connection for every model at once.
    const next = async () => { while (panel.isConnected && inspect.length) await inspect.shift()(); };
    next(); next();
    panel.append(h("p", { class: "workspace-muted ollama-footnote", text:
      "Use model makes Ollama the default for chat and Roam in this project. Switch models before removing one in use." }));
  } else {
    panel.append(h("div", { class: "workspace-card ollama-empty" },
      h("strong", { text: "No local models yet" }),
      h("span", { text: "Download a model above, then choose Use model." })));
  }
  if (data.skipped) panel.append(h("small", { class: "workspace-muted",
    text: data.skipped + " unsupported or external entries are hidden." }));
}

function downloadPicker(panel, data, disabled) {
  const last = data.job && data.job.status !== "success" ? data.job.model : "";
  const initial = last ? (OLLAMA_CATALOG.some(row => row[0] === last) ? last : "custom") : OLLAMA_CATALOG[0][0];
  const preset = field("Choose a model", "preset", initial, { disabled },
    [...OLLAMA_CATALOG.map(([tag, name]) => [tag, name + "  (" + tag + ")"]), ["custom", "Enter a model name…"]]);
  const select = preset.querySelector("select");
  const custom = field("Model name", "custom", initial === "custom" ? last : "", { disabled, placeholder: "e.g. qwen2.5:3b", maxlength: 255, autocomplete: "off" });
  const input = custom.querySelector("input");
  const details = h("div", { class: "ollama-hint" });
  const tag = () => select.value === "custom" ? input.value.trim() : select.value;
  const download = workspaceButton("Download", () => startDownload(panel, data, tag(), download), true);
  function describe() {
    const item = OLLAMA_CATALOG.find(row => row[0] === select.value);
    custom.hidden = !!item;
    const installed = data.models?.some(row => ollamaKey(row.name) === ollamaKey(tag()));
    download.disabled = disabled || !tag() || !!installed;
    download.textContent = installed ? "Installed" : "Download";
    details.replaceChildren(...(item ? [h("span", { class: "ollama-tag", text: item[2] }),
      h("span", { text: "About " + item[3] + " to download" })] :
      [h("span", { text: "Use a name and tag from Ollama’s library. Download size varies." })]));
  }
  select.addEventListener("change", () => { describe(); if (!custom.hidden) input.focus(); });
  input.addEventListener("input", describe);
  describe();
  return h("div", { class: "workspace-card ollama-picker" },
    h("div", { class: "ollama-picker-row" }, h("div", { class: "ollama-choice" }, preset, custom), download),
    details, h("small", { class: "workspace-muted",
      text: "Models with image support can see screenshots during Roam. Downloads are shared by apps using this Ollama server." }));
}

function startDownload(panel, data, name, button) {
  return workspaceAction(button, panel.notice, async () => {
    const result = await api().ollama_pull(data.revision, name);
    if (!result.ok) return workspaceStatus(panel.notice, result.error, "error");
    if (result.job?.running) trackDownload(result.job);
    if (panel.isConnected) await openOllamaLibrary();
  }, "Requesting " + name + "…");
}

function installedRow(panel, list, data, model, busy) {
  const meta = [ollamaSize(model.size), model.parameters, model.quantization].filter(Boolean);
  const capability = h("small", { text: "Checking capabilities…" });
  const label = model.protected ? h("span", { class: "ollama-tag", text: model.protected }) : null;
  const row = h("div", { class: "workspace-list-row ollama-model-row" },
    h("div", { class: "workspace-row-title" }, h("strong", { text: model.name }),
      h("small", { text: meta.join(" · ") }), capability), label);
  list.append(row);
  const use = workspaceButton("Use model", () => workspaceAction(use, panel.notice, async () => {
    const result = await api().ollama_use(data.revision, model.name, model.digest);
    if (!result.ok) return workspaceStatus(panel.notice, result.error, "error");
    await refreshInfo();
    if (panel.isConnected) await openOllamaLibrary("Using " + model.name + " for chat and Roam in this project.");
  }, "Checking " + model.name + " and saving the project default…"), true,
  { disabled: true, title: "Set as the default for this project" });
  const update = workspaceButton("Update", () => {
    if (window.confirm("Download the latest version of " + model.name + "? This updates the tag for all apps using this Ollama server.")) {
      startDownload(panel, data, model.name, update);
    }
  }, false,
    { disabled: busy, title: "Download the latest files for this tag on this computer" });
  const remove = workspaceButton("Remove", () => workspaceAction(remove, panel.notice, async () => {
    const review = await api().ollama_review_removal(data.revision, model.name, model.digest);
    if (!panel.isConnected) return;
    if (!review.ok) return workspaceStatus(panel.notice, review.error, "error");
    reviewModelRemoval(review);
  }, "Checking the installed model…"), false,
  { class: "btn hov danger", disabled: busy || !model.digest, title: model.digest ? "Review removal" : "Missing model identifier" });
  const current = model.protected === "In use";
  if (!current && !data.activation_error) row.append(use);
  row.append(update);
  if (!model.protected) row.append(remove);
  return async () => {
    try {
      const info = await api().ollama_describe(data.revision, model.name);
      if (!row.isConnected) return;
      if (!info.ok) { capability.textContent = info.error; return; }
      const embedding = !info.chat && info.embedding;
      const eligible = info.chat || (!info.capabilities_known && !embedding);
      capability.textContent = embedding ? "Embedding model · select in Memory settings" :
        !eligible ? "Chat unavailable" : info.vision ? "Text and images" :
        info.capabilities_known ? "Text only" : "Capabilities unverified";
      if (!eligible) use.remove();
      else use.disabled = busy;
    } catch { capability.textContent = "Could not check this model. Choose Refresh to retry."; }
  };
}

function reviewModelRemoval(review) {
  const panel = workspacePanel("Remove this model?");
  panel.classList.add("chat-edit");
  const status = statusLine();
  const cancel = workspaceButton("Cancel", () => openOllamaLibrary());
  const remove = workspaceButton("Remove model", null, false, { class: "btn chat-delete", type: "submit" });
  const form = h("form", { class: "workspace-form" },
    h("div", { class: "workspace-card" }, h("strong", { text: review.model }),
      h("small", { text: ollamaSize(review.size) })),
    h("p", { text: "This removes the model from Ollama for all projects and apps using this server. To use it again, you’ll need to download it again." }),
    h("p", { class: "workspace-muted", text: "Shared model files may stay on disk. Your chats, tests and project memory will stay." }),
    status, h("div", { class: "workspace-actions" }, h("span", { class: "grow" }), cancel, remove));
  panel.append(form);
  cancel.focus();
  form.addEventListener("submit", event => {
    event.preventDefault();
    form.dataset.changed = "true";
    workspaceAction(remove, status, async () => {
      let result;
      try { result = await api().ollama_remove(review.token); }
      finally { delete form.dataset.changed; }
      if (result.ok) return openOllamaLibrary("Removed " + review.model + " from Ollama.");
      remove.hidden = true;
      cancel.textContent = "Back to models";
      workspaceStatus(status, result.error, "error");
    }, "Removing " + review.model + "…");
  });
}
