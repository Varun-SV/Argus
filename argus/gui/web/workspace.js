/* Native desktop workflows over the same project bridge as chat. */
"use strict";

const TEST_TYPES = [["cli", "Command"], ["browser", "Browser"], ["desktop-gui", "Desktop app"]];
const TEST_CHECKS = {
  cli: [["exit_code_is", "Exit code is"], ["stdout_contains", "Output contains"],
    ["stderr_contains", "Error output contains"], ["text_visible", "Any output contains"]],
  browser: [["page_title_contains", "Page title contains"], ["url_contains", "URL contains"],
    ["text_visible", "Text is visible"], ["element_exists", "Element exists"]],
  "desktop-gui": [["text_visible", "Text is visible"], ["window_title_contains", "Window title contains"],
    ["element_exists", "Element exists"], ["process_running", "Process is running"],
    ["dialog_open", "Dialog is open"]],
};
const CHECK_NAMES = Object.fromEntries(Object.values(TEST_CHECKS).flat());
const CAPSULE_PROVIDERS = [["auto", "Automatic"], ["libvirt", "libvirt / KVM"], ["hyperv", "Hyper-V"]];
let workspaceInputId = 0;

function workspaceButton(text, action, primary = false, extra = {}) {
  return h("button", { class: "btn hov" + (primary ? " workspace-primary" : ""), text, onClick: action, ...extra });
}

function statusLine() {
  return h("p", { class: "workspace-status", role: "status", "aria-live": "polite", hidden: true });
}

function workspaceStatus(line, message, style = "") {
  line.hidden = !message;
  line.textContent = message || "";
  line.className = "workspace-status" + (style ? " " + style : "");
}

function workspacePanel(title) {
  closeMenu();
  const dialog = $("workspace-dialog");
  $("workspace-title").textContent = title;
  $("workspace-context").textContent = state.info?.project_name || "Argus";
  const panel = h("div", { class: "workspace-panel" });
  $("workspace-content").replaceChildren(panel);
  $("workspace-content").scrollTop = 0;
  if (!dialog.open) dialog.showModal();
  return panel;
}

function trackWorkspaceEdits(form, except = "") {
  form.addEventListener("input", (event) => {
    if (!except || event.target.name !== except) form.dataset.changed = "true";
  });
}

function canLeaveWorkspace() {
  if ($("workspace-content").querySelector("form[data-signing-in]")) {
    if (!window.confirm("Cancel ChatGPT sign-in?")) return false;
    api().chatgpt_cancel();
  }
  const form = unsavedForm();
  return !form || (!form.inert && window.confirm("Discard your unsaved changes?"));
}

function closeWorkspace() {
  if (!canLeaveWorkspace()) return;
  const dialog = $("workspace-dialog");
  if (dialog.open) dialog.close();
  // Discard secret fields and stop dialog-scoped polls.
  $("workspace-content").replaceChildren();
}

function unsavedForm() {
  return $("workspace-content").querySelector("form[data-changed]");
}

/* The window was asked to close over an edited form: say so in the form, which covers the chat. */
function keepUnsavedForm() {
  $("workspace-unsaved")?.remove();
  const note = statusLine();
  note.id = "workspace-unsaved";
  workspaceStatus(note, "Argus stayed open because this form has unsaved changes. Save them, or close this form, then close the window again.", "error");
  $("workspace-content").firstElementChild?.prepend(note);
  $("workspace-content").scrollTop = 0;
}

function hasWorkspace() {
  if (state.info && !state.info.project_required) return true;
  openProject();
  return false;
}

function workspaceAction(button, line, action, progress = "Working…") {
  if (button.disabled) return;
  const form = button.type === "submit" ? button.form : null;
  if (form) form.inert = true;
  button.disabled = true;
  state.pendingActions++;
  workspaceStatus(line, progress);
  return Promise.resolve().then(action).catch(() => {
    workspaceStatus(line, "The desktop service could not complete this request. Try again.", "error");
  }).finally(() => {
    if (form) form.inert = false;
    button.disabled = false;
    state.pendingActions--;
  });
}

function choice(options, value, attrs = {}) {
  // Show a saved value that the list doesn't have. Falling back to the first option
  // would change it without a word on the next save.
  const known = value == null || value === "" || options.some(([key]) => key === String(value));
  const all = known ? options : [...options, [String(value), String(value)]];
  const input = h("select", attrs, all.map(([key, text]) => h("option", { value: key, text })));
  input.value = value;
  if (input.selectedIndex === -1 && all.length) input.selectedIndex = 0;
  return input;
}

function savedNote(message, result) {
  return message + (result.backup ? " The form can't keep comments, so the earlier file, with its comments, is at " + result.backup + "." : "");
}

function field(label, name, value, attrs = {}, options = null, browse = null, help = "") {
  const id = "workspace-field-" + ++workspaceInputId;
  const props = { id, name, ...attrs };
  const input = options ? choice(options, value, props) : h(attrs.rows ? "textarea" : "input", props);
  if (!options) input.value = value ?? "";
  const feedback = statusLine();
  const browseButton = browse ? workspaceButton("Browse…", (event) => workspaceAction(event.currentTarget, feedback, async () => {
    const result = await api().pick_input(typeof browse === "function" ? browse() : browse);
    if (!result.ok) return workspaceStatus(feedback, result.error, "error");
    if (result.path) {
      input.value = result.path;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    }
    workspaceStatus(feedback, "");
  }, "Opening file picker…")) : null;
  if (help) input.setAttribute("aria-describedby", id + "-help");
  return h("div", { class: "workspace-field" }, h("label", { for: id, text: label }),
    h("div", { class: "workspace-input-row" }, input, browseButton),
    help ? h("small", { id: id + "-help", text: help }) : null, browse ? feedback : null);
}

function toggle(label, name, checked) {
  return h("label", { class: "workspace-toggle" }, h("input", { name, type: "checkbox", checked }), label);
}

function formValues(form) {
  return Object.fromEntries(new FormData(form));
}

function settingsTabs(section) {
  const tabs = [["model", "Model"], ["defaults", "Project"], ["knowledge", "Memory"],
    ["runtime", "Runtime"], ["capsules", "Capsules"], ["machine", "Machine"]];
  return h("nav", { class: "workspace-tabs", "aria-label": "Settings sections" },
    tabs.map(([key, text]) => workspaceButton(text, () => openSettings(key), false,
      { "aria-pressed": String(section === key) })));
}

async function openSettings(section = "model") {
  if (!hasWorkspace() || !canLeaveWorkspace()) return;
  const panel = workspacePanel("Project settings");
  panel.classList.add("preferences");
  const body = h("div", { class: "workspace-body" }, h("p", { class: "workspace-muted", text: "Loading settings…" }));
  panel.append(settingsTabs(section), body);
  try {
    const config = await api().desktop_settings();
    if (!body.isConnected) return;
    if (!config.ok) {
      const status = statusLine();
      workspaceStatus(status, config.error, "error");
      body.replaceChildren(status);
      if (config.recoverable) {
        body.append(h("p", { text: "Argus will keep a private copy of your current settings. Tests, run history, and conversations stay available." }),
          workspaceButton("Restore project defaults", (event) => {
            if (!window.confirm("Back up these settings and restore the project defaults?")) return;
            workspaceAction(event.currentTarget, status, async () => {
              const result = await api().restore_desktop_settings(config.revision);
              if (!result.ok) return workspaceStatus(status, result.error, "error");
              await refreshInfo();
              await refreshTests();
              if (!body.isConnected) return;
              await openSettings(section);
              const saved = statusLine();
              workspaceStatus(saved, "Project defaults restored. Your earlier settings are at " + result.backup + ".", "success");
              $("workspace-content").firstElementChild?.prepend(saved);
            }, "Restoring project settings…");
          }, true));
      }
      return;
    }
    if (section === "model") renderModelSettings(body, config);
    else if (section === "defaults") renderProjectDefaults(body, config);
    else if (section === "knowledge") renderKnowledgeSettings(body, config);
    else if (section === "machine") renderMachineSettings(body, config);
    else if (section === "runtime") await renderRuntimeSettings(body);
    else if (section === "capsules") await renderCapsuleSettings(body, config);
    if (config.host_controls.length) {
      body.prepend(h("details", { class: "workspace-details policy" },
        h("summary", { text: "Host settings can override this project" }),
        h("p", { text: config.host_controls.join(", ") }),
        h("small", { text: "Restart Argus after changing a system environment variable." })));
    }
  } catch {
    body.replaceChildren(h("p", { class: "workspace-status error", role: "alert", text: "Could not load project settings." }));
  }
}

function renderModelSettings(body, config, selected = config.provider) {
  const provider = config.providers.find((item) => item.id === selected) || config.providers[0];
  const form = h("form", { class: "workspace-form", autocomplete: "off" });
  const status = statusLine();
  const providerField = field("Provider", "provider", provider.id, {}, config.providers.map((p) => [p.id, p.label]));
  providerField.querySelector("select").addEventListener("change", (event) => {
    if (!canLeaveWorkspace()) event.target.value = provider.id;
    else renderModelSettings(body, config, event.target.value);
  });
  if (provider.id === "chatgpt") return renderChatGPTSettings(body, config, provider, form, providerField, status);
  const endpointPlaceholder = {
    ollama: "http://localhost:11434", openai: "https://api.openai.com/v1",
    gemini: "Google Gemini OpenAI-compatible endpoint", azure: "https://your-resource.openai.azure.com/openai/v1",
    litellm: "https://your-provider.example/v1",
  };
  const hosted = provider.id !== "ollama";
  const endpointRequired = ["azure", "litellm"].includes(provider.id);
  const submit = workspaceButton("Save model settings", null, true, { type: "submit" });
  const inventory = h("div", { class: "workspace-actions" });
  const find = workspaceButton("Find local models", (event) => workspaceAction(event.currentTarget, status, async () => {
    inventory.replaceChildren(find);
    const result = await api().local_models(form.elements.endpoint.value);
    if (!result.ok) return workspaceStatus(status, result.error, "error");
    if (!result.models.length) return workspaceStatus(status, "No models installed. Choose Manage Ollama models to download one.");
    const select = choice([["", "Choose an installed model"], ...result.models.map((name) => [name, name])],
      "", { "aria-label": "Installed models" });
    select.addEventListener("change", () => {
      if (!select.value) return;
      form.elements.model.value = select.value;
      form.elements.model.dispatchEvent(new Event("input", { bubbles: true }));
      workspaceStatus(status, "Save to use this model. Only chat models can run Roam.");
    });
    inventory.append(select);
    workspaceStatus(status, "Choose a chat model. Embedding models are for memory only.");
  }, "Looking for installed models…"));
  inventory.append(find);
  const check = workspaceButton("Check saved model", (event) => workspaceAction(event.currentTarget, status, async () => {
    if (form.dataset.changed) return workspaceStatus(status, "Save your changes before checking this model.");
    const result = await api().test_model_connection(provider.id);
    workspaceStatus(status, result.ok ? "Connected to " + result.model + " · Vision: " + result.vision : result.error,
      result.ok ? "success" : "error");
  }, "Checking the model…"));
  form.append(h("h2", { text: "Model connection" }),
    h("p", { class: "workspace-muted", text: "Argus uses a model for Roam, test drafts, and instructions. Explicit checks can run on their own." }),
    config.provider_pin ? h("p", { class: "workspace-status", text: "Host policy selects " + config.effective_provider + " · " + config.effective_model + "." }) : "",
    h("div", { class: "workspace-grid" }, providerField, field("Model or deployment ID", "model", provider.model, { required: true })),
    provider.id !== "anthropic" ? field("Endpoint", "endpoint", provider.endpoint,
      { placeholder: provider.endpoint_kept ? "Saved endpoint not shown" : endpointPlaceholder[provider.id],
        required: endpointRequired && !provider.endpoint_kept, type: "url" }, null, null,
      provider.endpoint_kept ? "This project's endpoint can't be shown or edited here. A blank field keeps it." : "") : "",
    provider.endpoint_kept && !endpointRequired ? toggle("Remove the saved endpoint", "clear_endpoint", false) : "",
    hosted ? "" : inventory,
    hosted ? "" : workspaceButton("Manage Ollama models", () => {
      if (form.dataset.changed) return workspaceStatus(status, "Save your model settings before opening the library.");
      openOllamaLibrary();
    }, false, { class: "btn hov ollama-launch" }),
    workspaceButton("Use a ChatGPT plan", () => {
      if (canLeaveWorkspace()) renderModelSettings(body, config, "chatgpt");
    }, false, { class: "btn hov plan-shortcut" }),
    hosted ? field("API key", "api_key", "", { type: "password", autocomplete: "new-password",
      maxlength: 4096, placeholder: provider.has_key ? "Credential available" : "Enter API key" }, null, null,
    provider.has_key ? provider.key_source + ". A blank field keeps the current key." : "Saved in the per-user Argus secret store.") : "",
    hosted && (provider.has_key || provider.key_kept) ? toggle("Clear the saved project credential", "clear_key", false) : "",
    toggle("Use as the default provider", "use_by_default", provider.id === config.provider),
    h("div", { class: "workspace-actions" }, submit, check), status,
    h("p", { class: "workspace-muted", text: "Checking sends a short prompt and may test image support. No project data is sent." }));
  trackWorkspaceEdits(form, "provider");
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const values = formValues(form);
    values.use_by_default = values.use_by_default === "on";
    values.clear_key = values.clear_key === "on";
    values.clear_endpoint = values.clear_endpoint === "on";
    workspaceAction(submit, status, async () => {
      const result = await api().save_desktop_settings("model", config.revision, values);
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      await refreshInfo();
      if (!form.isConnected) return;
      renderModelSettings(body, result, provider.id);
      workspaceStatus(body.querySelector('[role="status"]'), savedNote("Model settings saved.", result), "success");
    }, "Saving model settings…");
  });
  body.replaceChildren(form);
}

function manageUsageButton() {
  return workspaceButton("Manage usage", () => api().chatgpt_usage(), false,
    { title: "Open ChatGPT usage settings in your browser" });
}

function welcomeToPlan() {
  const dialog = h("dialog", { class: "plan-welcome", "aria-labelledby": "plan-title" },
    h("h2", { id: "plan-title", text: "Your ChatGPT plan is connected" }),
    h("p", { text: "When you use a ChatGPT model in Argus, requests count toward your plan allowance or credits. You can review usage and set limits in ChatGPT settings." }),
    h("div", { class: "workspace-actions" }, manageUsageButton(),
      workspaceButton("Got it", () => dialog.close(), true)));
  document.body.append(dialog);
  dialog.addEventListener("close", () => dialog.remove(), { once: true });
  dialog.showModal();
}

function renderChatGPTSettings(body, config, provider, form, providerField, status) {
  const controls = h("div", { class: "workspace-form" });
  const modelSlot = h("div", { class: "workspace-form" });
  const submit = workspaceButton("Save model settings", null, true, { type: "submit", disabled: true });
  const check = workspaceButton("Check saved model", (event) => workspaceAction(event.currentTarget, status, async () => {
    if (form.dataset.changed) return workspaceStatus(status, "Save your selection before checking it.");
    const result = await api().test_model_connection("chatgpt");
    workspaceStatus(status, result.ok ? "Connected to " + result.model + " · Vision: " + result.vision :
      result.error, result.ok ? "success" : "error");
  }, "Checking the saved model…"));
  const note = h("p", { class: "workspace-muted", text: "Use an eligible ChatGPT plan for model requests. Prompts and supported screenshots go to OpenAI. Plan limits and credits apply. Argus never switches to an API key automatically." });
  const saveRow = h("div", { class: "workspace-actions" }, submit, check);
  form.append(h("h2", { text: "Model connection" }), providerField, note, controls, modelSlot,
    status, saveRow, h("div", { class: "workspace-actions" }, manageUsageButton()));
  body.replaceChildren(form);
  trackWorkspaceEdits(form, "provider");
  let profiles = [];
  let selected = "";
  let current = "";
  let generation = 0;
  async function loadModels(account, message = "") {
    const request = ++generation;
    current = account;
    submit.disabled = true;
    check.disabled = true;
    modelSlot.replaceChildren();
    const profile = profiles.find((p) => p.id === account);
    const picker = field("ChatGPT account", "account", account, {},
      [["", "Add another account"], ...profiles.map((p) => [p.id, p.label + (p.connected ? "" : " · Signed out")])]);
    picker.querySelector("select").addEventListener("change", (e) => {
      form.dataset.changed = "true";
      loadModels(e.target.value);
    });
    const cancel = workspaceButton("Cancel sign-in", () => api().chatgpt_cancel(), false, { hidden: true });
    const login = workspaceButton(profile?.connected ? "Reconnect" : "Continue with ChatGPT", (event) => {
      cancel.hidden = false;
      form.dataset.signingIn = "true";
      picker.querySelector("select").disabled = true;
      modelSlot.hidden = saveRow.hidden = true;
      workspaceAction(event.currentTarget, status, async () => {
        const result = await api().chatgpt_login(account);
        if (!form.isConnected) return;
        if (!result.ok) return workspaceStatus(status, result.error, "error");
        if (result.first) welcomeToPlan();
        form.dataset.changed = "true";
        await loadProfiles(result.account);
      }, "Finish sign-in and approve plan use in your browser.").finally(() => {
        delete form.dataset.signingIn;
        cancel.hidden = true;
        picker.querySelector("select").disabled = false;
        modelSlot.hidden = saveRow.hidden = false;
      });
    }, false, { class: profile?.connected ? "btn hov" : "btn plan-login", "data-oai-siwc-button": true });
    const logout = workspaceButton("Sign out", (event) => {
      if (!window.confirm("Sign out of this ChatGPT account for all Argus projects on this computer?")) return;
      workspaceAction(event.currentTarget, status, async () => {
        const result = await api().chatgpt_logout(account);
        if (!result.ok) return workspaceStatus(status, result.error, "error");
        await refreshInfo();
        delete form.dataset.changed;
        await loadProfiles(account, result.revoked ? "Signed out." :
          "Signed out locally. Open ChatGPT settings to confirm disconnection.");
      }, "Signing out…");
    });
    controls.replaceChildren(...(profiles.length ? [picker] : []),
      h("div", { class: "workspace-actions" }, login, cancel, profile?.connected ? logout : null));
    saveRow.hidden = !profile?.connected;
    if (!profile?.connected) return workspaceStatus(status, message);
    workspaceStatus(status, "Loading models available on this account…");
    try {
      const result = await api().chatgpt_models(account);
      if (request !== generation || !form.isConnected) return;
      if (!result.ok || !result.models.length) return workspaceStatus(status,
        result.error || "This account has no models available to Argus.", "error");
      const choices = result.models.map((m) => [m.id, m.label]);
      const model = field("ChatGPT model", "model", selected === account ? provider.model : "", { required: true },
        [["", "Select a model"], ...choices]);
      const input = model.querySelector("select");
      input.addEventListener("change", () => { submit.disabled = !input.value; });
      submit.disabled = !input.value;
      check.disabled = selected !== account || !input.value;
      modelSlot.replaceChildren(model, toggle("Use as the default provider", "use_by_default", true));
      workspaceStatus(status, message || (selected === account ? "Saved for this project." : "Choose a model and save to use it for this project."));
    } catch { workspaceStatus(status, "Could not list models. Reconnect or try again.", "error"); }
  }
  async function loadProfiles(preferred, message) {
    try {
      const result = await api().chatgpt_profiles();
      if (!form.isConnected) return;
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      profiles = result.accounts;
      selected = result.selected;
      await loadModels(preferred ?? (selected || profiles[0]?.id || ""), message);
    } catch { workspaceStatus(status, "Could not load ChatGPT accounts.", "error"); }
  }
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (submit.disabled || !current) return;
    const values = formValues(form);
    values.use_by_default = values.use_by_default === "on";
    workspaceAction(submit, status, async () => {
      const result = await api().save_desktop_settings("model", config.revision, values);
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      selected = current;
      provider.model = values.model;
      config.revision = result.revision;
      delete form.dataset.changed;
      check.disabled = false;
      await refreshInfo();
      workspaceStatus(status, savedNote("ChatGPT model saved for this project.", result), "success");
    }, "Saving model settings…");
  });
  workspaceStatus(status, "Loading ChatGPT accounts…");
  loadProfiles();
}

function renderProjectDefaults(body, config) {
  const form = h("form", { class: "workspace-form" });
  trackWorkspaceEdits(form);
  const submit = workspaceButton("Save project defaults", null, true, { type: "submit" });
  const status = statusLine();
  form.append(h("h2", { text: "Execution defaults" }),
    h("p", { class: "workspace-muted", text: state.info.project }),
    field("Run tests on", "environment", config.environment, {},
      [["local", "Local machine"], ["capsule", "Capsule virtual machine"]]),
    config.environment_pin ? h("p", { class: "workspace-muted", text: "Host policy controls the active execution location." }) : "",
    h("div", { class: "workspace-grid" },
      field("Time budget (minutes)", "time_minutes", config.time_minutes, { type: "number", min: ".01", max: 240, step: "any" }, null, null, "Leave blank for no test time limit."),
      field("Token budget", "max_tokens", config.max_tokens, { type: "number", min: 1, step: 1 }, null, null, "Optional for hosted models. Ollama uses the time limit.")),
    toggle("Retain a Failure Capsule when a Capsule test fails", "retain", config.capsule.retain_on_failure),
    h("p", { class: "workspace-muted", text: "Local tests share your computer. Capsule tests need a prepared virtual machine and stop if isolation is unavailable." }),
    h("div", { class: "workspace-actions" }, submit), status);
  let revision = config.revision;
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const values = formValues(form);
    values.retain = values.retain === "on";
    workspaceAction(submit, status, async () => {
      const result = await api().save_desktop_settings("defaults", revision, values);
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      revision = result.revision;
      delete form.dataset.changed;
      await refreshInfo();
      workspaceStatus(status, savedNote("Project defaults saved.", result), "success");
    }, "Saving project defaults…");
  });
  body.replaceChildren(form);
}

function settingsForm(body, config, section, label, message, fields, transform = () => {}) {
  const form = h("form", { class: "workspace-form" });
  trackWorkspaceEdits(form);
  const submit = workspaceButton(label, null, true, { type: "submit" });
  const status = statusLine();
  form.append(...fields, h("div", { class: "settings-footer" }, submit, status));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const values = formValues(form);
    for (const input of form.querySelectorAll("input[type=checkbox]")) values[input.name] = input.checked;
    transform(values);
    workspaceAction(submit, status, async () => {
      const result = await api().save_desktop_settings(section, config.revision, values);
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      config.revision = result.revision;
      delete form.dataset.changed;
      await refreshInfo();
      workspaceStatus(status, savedNote(message, result), "success");
    }, "Saving…");
  });
  body.replaceChildren(form);
}

function renderKnowledgeSettings(body, config) {
  const k = config.knowledge;
  const backend = field("Memory backend", "type", k.type === "qdrant" ? "docker" : k.type, {},
    [["json", "Local keyword search"], ["semantic", "Local semantic search"], ["auto", "Automatic"], ["local", "Local vectors · Chroma"],
      ["docker", "Project-managed Qdrant"], ["external", "External Qdrant"]]);
  const endpoint = field("Qdrant endpoint", "vector_url", k.vector_url, { type: "url" }, null, null,
    k.vector_url_kept ? "This project's endpoint can't be shown or edited here. A blank field keeps it." : "");
  const embedding = field("Embedding model", "embedding_model", k.embedding_model);
  const service = field("Embedding service", "embedding_backend", k.embedding_backend, {},
    [["ollama", "Ollama on this computer"], ["sentence-transformers", "Sentence Transformers · optional"]]);
  const url = field("Ollama address", "embedding_url", k.embedding_url, { type: "url" });
  const testStatus = statusLine();
  const testButton = workspaceButton("Check embedding model", (event) => {
    const form = event.currentTarget.form;
    const values = formValues(form);
    workspaceAction(event.currentTarget, testStatus, async () => {
      const result = await api().check_embeddings(values);
      if (["embedding_model", "embedding_backend", "embedding_url", "type"].some(
        (key) => values[key] !== form.elements[key].value)) return workspaceStatus(testStatus, "");
      workspaceStatus(testStatus, result.ok ? "Received a vector with " + result.dimensions + " dimensions."
        : result.error, result.ok ? "success" : "error");
    }, "Checking with sample text…");
  });
  const provider = service.querySelector("select");
  const model = embedding.querySelector("input");
  const note = h("p", { class: "workspace-muted" });
  const select = backend.querySelector("select");
  function update() {
    endpoint.hidden = select.value !== "external";
    service.hidden = embedding.hidden = select.value === "json";
    url.hidden = testButton.hidden = service.hidden || provider.value !== "ollama";
    for (const node of [endpoint, service, embedding, url]) {
      const control = node.querySelector("input,select");
      control.disabled = node.hidden;
      control.required = !node.hidden && !(node === endpoint && k.vector_url_kept);
    }
    workspaceStatus(testStatus, "");
    note.textContent = select.value === "json"
      ? "Keyword search works offline and needs no embedding model."
      : select.value === "semantic"
      ? "Argus saves vectors alongside observations in the memory folder. It uses keywords if the model is unavailable or vectors do not match. Choose an embedding model, separate from your chat model."
      : "Vector search needs the matching optional backend. Check Knowledge to see the store in use. If unavailable, Argus can fall back to keyword search.";
  }
  function changeService() {
    if (provider.value === k.embedding_backend) model.value = k.embedding_model;
    else model.value = provider.value === "ollama" ? "" : "all-MiniLM-L6-v2";
    update();
  }
  select.addEventListener("change", () => {
    if (select.value === "semantic" && k.type === "json" && provider.value !== "ollama") {
      provider.value = "ollama";
      changeService();
    }
    update();
  });
  provider.addEventListener("change", changeService);
  for (const input of [model, url]) input.addEventListener("input", () => workspaceStatus(testStatus, ""));
  update();
  settingsForm(body, config, "knowledge", "Save memory settings", "Memory settings saved.", [
    h("h2", { text: "Project memory" }),
    toggle("Store observations and findings across runs", "enabled", k.enabled),
    backend, note, endpoint, service, url, embedding, testButton, testStatus,
    field("Memory folder", "persist_dir", k.persist_dir, { placeholder: ".argus/knowledge" }, null, "folder",
      "Leave blank for the project default. Changing folders leaves existing data where it is."),
  ]);
}

function renderMachineSettings(body, config) {
  const cc = config.capsule;
  const grid = (...children) => h("div", { class: "workspace-grid" }, ...children);
  const text = (label, key, attrs = {}) => field(label, key, cc[key], attrs);
  const select = (label, key, options) => field(label, key, cc[key], {}, options);
  const check = (label, key) => toggle(label, key, cc[key]);
  const number = (label, key, min, attrs = {}) => text(label, key, { type: "number", min, step: 1, ...attrs });
  const modes = [["isolated", "Isolated"], ["shared_user", "Shared user"]];
  const network = select("Network", "network_mode", [["host_only", "Host only"], ["allowlist", "Allowlist · Hyper-V"]]);
  const prefixes = field("Allowed networks", "egress_allowlist", cc.egress_allowlist.join("\n"),
    { rows: 3, placeholder: "10.2.0.0/16" }, null, null, "Enter one network prefix per line.");
  const update = () => { prefixes.hidden = network.querySelector("select").value !== "allowlist"; };
  network.addEventListener("change", update);
  update();
  const group = (label, ...children) => h("details", { class: "workspace-details" },
    h("summary", { text: label }), h("div", { class: "workspace-form" }, ...children));
  settingsForm(body, config, "machine", "Save machine settings", "Machine settings saved.", [
    h("h2", { text: "Capsule machine" }),
    h("p", { class: "workspace-muted", text: "These settings apply to virtual machines. Leave CPU and memory blank to use the image defaults. Published images require matching resources." }),
    grid(number("Virtual CPUs", "cpu_count", 1, { placeholder: "Image default" }),
      number("Memory (MB)", "memory_mb", 1024, { placeholder: "Image default" })),
    grid(select("Guest OS", "guest_os", [["auto", "Automatic"], ["windows", "Windows"], ["linux", "Linux"]]),
      select("Guest input", "guest_input_mode", [["physical", "Physical inside VM"], ["semantic", "Semantic"], ["safe", "Safe"], ["legacy", "Legacy"]])),
    group("Connection and timeouts",
      grid(text("Guest IP address", "guest_address", { placeholder: "Discover automatically" }),
        number("Guest port", "guest_port", 1, { max: 65535, required: true })),
      grid(number("Boot timeout (seconds)", "boot_timeout_seconds", 0.01, { step: "any", required: true }),
        number("Agent timeout (seconds)", "agent_timeout_seconds", 0.01, { step: "any", required: true })),
      field("VM storage folder", "vm_root", cc.vm_root, {}, null, "folder"),
      field("Control registry", "control_root", cc.control_root, {}, null, "folder", "Choose a directory inside .argus.")),
    group("Network and file access", grid(network, text("Internal switch", "switch_name")), prefixes,
      check("Allow DHCP", "allow_dhcp"), check("Disable guest file copy", "disable_guest_file_copy")),
    group("Execution and recovery", select("Default execution mode", "default_execution_mode", modes),
      ...modes.map(([key, label]) => toggle("Permit " + label.toLowerCase() + " mode", key, cc.allowed_execution_modes.includes(key))),
      check("Allow model requests to change execution mode", "allow_llm_mode_change"),
      check("Allow reconnection to retained failures", "failure_allow_reconnect"),
      check("Allow model requests to reconnect", "failure_allow_llm_reconnect")),
    group("Linux · libvirt", grid(text("Connection URI", "libvirt_uri"), text("QEMU access group", "libvirt_qemu_group")),
      grid(select("Architecture", "libvirt_arch", [["", "Automatic"], ["x86_64", "x86_64"], ["aarch64", "aarch64"]]),
        text("Machine type", "libvirt_machine")), text("Private /24 network", "libvirt_network_cidr")),
    group("Control safeguards", h("p", { class: "workspace-muted", text: "Secure Capsules require HTTPS, rotating credentials and an internal network. Set the guest key under Capsules." }),
      h("dl", { class: "workspace-facts" }, [["Transport", cc.guest_transport], ["Key source", cc.has_guest_key ? "Configured" : cc.guest_token_env],
        ["Session rotation", cc.rotate_session_token ? "On" : "Off"], ["Insecure HTTP", cc.allow_insecure_http ? "Allowed" : "Blocked"],
        ["External switch", cc.allow_external_switch ? "Allowed" : "Blocked"]].flatMap(([k, v]) => [h("dt", { text: k }), h("dd", { text: v })]))),
  ], (values) => {
    values.allowed_execution_modes = modes.map(([key]) => key).filter((key) => values[key]);
    delete values.isolated;
    delete values.shared_user;
  });
}

async function renderRuntimeSettings(body) {
  const result = await api().runtime_status();
  if (!body.isConnected) return;
  const status = statusLine();
  const launch = workspaceButton(result.browser.state === "installable" ? "Install Chromium" : "Check Chromium",
    (event) => workspaceAction(event.currentTarget, status, async () => {
      const wasInstall = result.browser.state === "installable";
      state.chromiumSetup = true;
      const reply = await api().chromium(wasInstall).finally(() => { state.chromiumSetup = false; });
      workspaceStatus(status, reply.ok ? reply.detail : reply.error, reply.ok ? "success" : "error");
      if (reply.ok && wasInstall) {
        result.browser.state = "installed";
        launch.textContent = "Check Chromium";
      }
    }, result.browser.state === "installable" ? "Downloading and checking Chromium…" : "Starting Chromium…"), true);
  body.replaceChildren(h("div", { class: "workspace-form" },
    h("div", { class: "workspace-card" }, h("h2", { text: "Browser tests" }),
      h("p", { class: "workspace-muted", text: result.browser.detail }),
      result.browser.state !== "unavailable" ? h("div", { class: "workspace-actions" }, launch) : "", status),
    h("div", { class: "workspace-card" }, h("h2", { text: "Desktop app tests" }),
      h("p", { class: "workspace-muted", text: result.desktop.detail })),
    h("div", { class: "workspace-card" }, h("h2", { text: "Command tests" }),
      h("p", { class: "workspace-muted", text: "Run commands and check their output in the project folder." }))));
}

function openTestLibrary() {
  if (!hasWorkspace() || !canLeaveWorkspace()) return;
  const panel = workspacePanel("Tests");
  const filter = h("input", { type: "search", placeholder: "Find a test…", "aria-label": "Find a test" });
  const list = h("div", { class: "workspace-list" });
  const actions = h("div", { class: "workspace-actions" },
    workspaceButton("New test", () => openTestEditor(), true),
    workspaceButton("Run all", () => { closeWorkspace(); runChip("Run all tests", I("run", { tests: "all" })); },
      false, { disabled: !state.tests.length }),
    workspaceButton(state.watchOn ? "Stop watching" : "Watch for changes", () => {
      closeWorkspace();
      runChip(state.watchOn ? "Stop watching" : "Watch for changes", I("watch", { action: state.watchOn ? "stop" : "start" }));
    }));
  panel.append(actions, filter, list);
  function renderList() {
    const query = filter.value.trim().toLowerCase();
    const rows = state.tests.filter((test) => (test.name + " " + test.file).toLowerCase().includes(query));
    list.replaceChildren(...rows.map((test) => h("div", { class: "workspace-list-row" },
      h("div", { class: "workspace-row-title" }, h("strong", { text: test.name }),
        h("small", { text: test.error || adapterShort(test.adapter) + " · " + test.steps + " steps" })),
      test.last ? h("span", { class: "badge " + test.last, text: STATUS_LABEL[test.last] || test.last }) : "",
      workspaceButton("Edit", () => openTestEditor(test.file), false, { disabled: !!test.error, "aria-label": "Edit " + test.name }),
      workspaceButton("Preview", () => { closeWorkspace(); runChip("Preview " + test.name, I("dry_run", { tests: [test.file] })); },
        false, { disabled: !!test.error, "aria-label": "Preview " + test.name }),
      workspaceButton("Run", () => { closeWorkspace(); runChip("Run " + test.name, I("run", { tests: [test.file] })); },
        false, { disabled: !!test.error, "aria-label": "Run " + test.name }))));
    if (!rows.length) list.append(h("p", { class: "workspace-muted", text: query ? "No matching tests." : "Create a test to get started." }));
  }
  filter.addEventListener("input", renderList);
  renderList();
}

function targetField(testType, value = "", allowFileUrl = false, args = []) {
  const browser = testType === "browser";
  const cli = testType === "cli";
  const input = field(browser ? "Website URL" : (cli ? "Command" : "Application to launch"), "target", value, {
    required: true, maxlength: 4096, placeholder: browser ? "https://example.com" : (cli ? "python app.py --version" : "Choose an executable"),
  }, null, browser ? null : (cli ? "cli-command" : "desktop-command"),
  browser ? (allowFileUrl ? "You can also use a file:// URL for a local test fixture." :
    "Domains use HTTPS by default. Localhost and 127.0.0.1 use HTTP unless you specify a scheme.") :
    (cli ? "Local commands run in the project folder." : ""));
  if (browser) return input;
  return h("div", { class: "workspace-form" }, input,
    h("details", { class: "workspace-details", ...(args.length ? { open: true } : {}) }, h("summary", { text: "Launch arguments" }),
      field("Arguments", "arguments", args.join("\n"), { rows: 3 }, null, null,
        "For an executable path, use one argument per line without quotes. Leave blank if your command already includes arguments.")));
}

function launchArguments(values) {
  return (values.arguments || "").split(/\r?\n/).filter((line) => line.length > 0);
}

async function openTestEditor(file = "", draft = "") {
  if (!hasWorkspace() || !canLeaveWorkspace()) return;
  const panel = workspacePanel(file ? "Edit test" : (draft ? "Review test draft" : "New test"));
  const status = statusLine();
  panel.append(status);
  workspaceStatus(status, "Loading test…");
  let reply;
  try { reply = await api().test_form(file, draft); }
  catch { return workspaceStatus(status, "Could not open this test.", "error"); }
  if (!panel.isConnected) return;
  if (!reply.ok) return workspaceStatus(status, reply.error, "error");
  workspaceStatus(status, "");
  const source = reply.form;
  const form = h("form", { class: "workspace-form" });
  const adapterField = field("Test type", "adapter", source.adapter, {}, TEST_TYPES);
  const adapter = adapterField.querySelector("select");
  const target = h("div", {}, targetField(adapter.value, source.target, true, source.arguments));
  const plan = h("div", { class: "workspace-plan" });
  const transfers = h("div", { class: "workspace-plan" });
  const rows = source.rows.slice();
  const staging = source.staging.map((row) => ({ ...row }));
  const actions = h("div", { class: "workspace-actions" });
  const save = workspaceButton("Save test", null, true, { type: "submit" });
  const saveRun = workspaceButton("Save & run", null, false, { type: "submit" });
  trackWorkspaceEdits(form);
  actions.append(save, saveRun, workspaceButton("Back to tests", () => openTestLibrary()));
  form.append(h("div", { class: "workspace-grid" }, field("Test name", "name", source.name, { required: true, maxlength: 200 }), adapterField),
    target, h("div", { class: "workspace-section-head" }, h("h2", { text: "Steps and checks" }),
      h("span", { class: "workspace-muted", text: "Setup → Test → Teardown" })),
    h("p", { class: "workspace-muted", text: "An instruction counts as proven only when a check directly after it holds." }),
    plan, h("div", { class: "workspace-actions" },
      workspaceButton("Add check", () => addStep("assert")),
      workspaceButton("Add instruction", () => addStep("instruction"))),
    h("details", { class: "workspace-details" }, h("summary", { text: "Retries and Capsule files" }),
      field("Retries", "retries", source.retries, { type: "number", min: 0, max: 20, step: 1, required: true }),
      toggle("Continue after a failed check", "continue_on_failure", source.continue_on_failure),
      h("h3", { text: "Files to copy into a Capsule" }), transfers,
      workspaceButton("Add a project file", () => { staging.push({ source: "", destination: "", sha256: "" }); renderTransfers(true); }),
      field("Artifacts to collect (one guest path per line)", "collect", source.collect.join("\n"), { rows: 3 })),
    state.watchOn ? h("p", { class: "workspace-status", text: "Watch mode is active. Saving a test can run it immediately." }) : "",
    actions, status);
  panel.replaceChildren(form);
  adapter.addEventListener("change", () => {
    const value = target.querySelector("input").value;
    target.replaceChildren(targetField(adapter.value, value, true));
    for (const row of rows) {
      if (row.kind === "assert" && !(TEST_CHECKS[adapter.value] || []).some(([key]) => key === row.assertion)) {
        row.assertion = (TEST_CHECKS[adapter.value] || TEST_CHECKS.cli)[0][0];
        row.value = row.assertion === "exit_code_is" ? "0" : "";
      }
    }
    renderRows();
  });

  function addStep(kind) {
    const assertion = (TEST_CHECKS[adapter.value] || TEST_CHECKS.cli)[0][0];
    rows.push({ phase: "steps", kind, assertion, value: kind === "assert" && assertion === "exit_code_is" ? "0" : "" });
    renderRows();
    plan.lastElementChild?.querySelector("select")?.focus();
  }

  function renderRows() {
    if (form.dataset.ready) form.dataset.changed = "true";
    plan.replaceChildren(...rows.map((row, index) => {
      const phase = choice([["setup", "Setup"], ["steps", "Test"], ["teardown", "Teardown"]], row.phase,
        { "aria-label": "Phase of step " + (index + 1) });
      phase.addEventListener("change", () => { row.phase = phase.value; });
      let checkType = null;
      if (row.kind === "assert") {
        const listed = TEST_CHECKS[adapter.value] || [];
        const options = listed.some(([key]) => key === row.assertion) ? listed
          : [...listed, [row.assertion, CHECK_NAMES[row.assertion] || row.assertion]];
        checkType = choice(options, row.assertion, { "aria-label": "Check " + (index + 1) });
        checkType.addEventListener("change", () => {
          row.assertion = checkType.value;
          row.value = row.assertion === "exit_code_is" ? "0" : (row.assertion === "process_running" ? "true" : "");
          renderRows();
          plan.children[index].querySelector("select:nth-child(2)")?.focus();
        });
      }
      const setValue = (event) => { row.value = event.target.value; };
      const label = (row.kind === "assert" ? "Expected value for step " : "Instruction for step ") + (index + 1);
      let expected;
      if (row.assertion === "process_running" && row.kind === "assert") {
        expected = choice([["true", "Running"], ["false", "Stopped"]], String(row.value), { "aria-label": label, onChange: setValue });
      } else if (row.assertion === "element_exists" && row.kind === "assert") {
        if (typeof row.value !== "object" || !row.value) row.value = { name: row.value ?? "", control_type: "" };
        expected = h("div", { class: "workspace-grid" },
          h("input", { "aria-label": "Element name", placeholder: "Element name", value: row.value.name ?? "",
            onInput: (event) => { row.value.name = event.target.value; } }),
          h("input", { "aria-label": "Control type", placeholder: "Control type (optional)", value: row.value.control_type ?? "",
            onInput: (event) => { row.value.control_type = event.target.value; } }));
      } else {
        expected = h("input", { "aria-label": label, type: row.kind === "assert" && row.assertion === "exit_code_is" ? "number" : "text",
          required: true, value: row.value ?? "", placeholder: label, onInput: setValue });
      }
      return h("div", { class: "workspace-step" },
        h("div", { class: "workspace-step-head" }, phase, checkType || h("span", { class: "workspace-muted", text: "Model instruction" }),
          h("span", { class: "workspace-step-actions" },
            workspaceButton("↑", () => moveRow(index, -1), false, { disabled: index === 0, "aria-label": "Move step " + (index + 1) + " up" }),
            workspaceButton("↓", () => moveRow(index, 1), false, { disabled: index === rows.length - 1, "aria-label": "Move step " + (index + 1) + " down" }),
            workspaceButton("Remove", () => { rows.splice(index, 1); renderRows(); }, false, { "aria-label": "Remove step " + (index + 1) }))),
        expected,
        row.kind === "assert" ? h("label", { class: "workspace-within" }, "Wait up to (seconds)",
          h("input", { type: "number", min: 0, max: 3600, step: "any", value: row.within ?? "", placeholder: "5",
            "aria-label": "Seconds to wait for check " + (index + 1),
            onInput: (event) => { row.within = event.target.value === "" ? null : Number(event.target.value); } })) : null);
    }));
  }

  function moveRow(index, offset) {
    const destination = index + offset;
    [rows[destination], rows[index]] = [rows[index], rows[destination]];
    renderRows();
    plan.children[destination].querySelector("select").focus();
  }

  function renderTransfers(changed = false) {
    if (changed) form.dataset.changed = "true";
    transfers.replaceChildren(...staging.map((row, index) => h("div", { class: "workspace-step" },
      h("div", { class: "workspace-grid" },
        field("Project-relative file", "", row.source), field("Destination in guest", "", row.destination)),
      field("Approved SHA-256 (optional)", "", row.sha256),
      workspaceButton("Remove file", () => { staging.splice(index, 1); renderTransfers(true); }))));
    transfers.querySelectorAll(".workspace-step").forEach((item, index) => {
      item.querySelectorAll("input").forEach((input, j) => input.addEventListener("input", () => {
        staging[index][["source", "destination", "sha256"][j]] = input.value;
      }));
    });
  }

  let saving = false;
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (saving) return;
    saving = true;
    const button = event.submitter || save;
    const other = button === saveRun ? save : saveRun;
    other.disabled = true;
    const value = formValues(form);
    Object.assign(value, { rows, staging, arguments: launchArguments(value), collect: value.collect.split("\n").map((path) => path.trim()).filter(Boolean),
      continue_on_failure: value.continue_on_failure === "on" });
    workspaceAction(button, status, async () => {
      const result = await api().save_test_form(value, file, reply.revision || "", draft);
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      if (draft) markDraftSaved(draft, result.file);
      delete form.dataset.changed;
      await refreshTests();
      if (!form.isConnected) return;
      closeWorkspace();
      if (button === saveRun) runChip("Run " + value.name, I("run", { tests: [result.file] }));
      else {
        openTestLibrary();
        const saved = statusLine();
        workspaceStatus(saved, savedNote("Saved " + value.name + ".", result), "success");
        $("workspace-content").firstElementChild.prepend(saved);
      }
    }, "Saving test…")?.finally(() => { saving = false; other.disabled = false; });
  });
  renderRows();
  renderTransfers();
  form.dataset.ready = "true";
  form.elements.namedItem("name").focus();
}

function renderIdlePanel(info) {
  const shortcut = (name, detail, onClick) => h("button", { class: "idle-link hov", onClick },
    h("span", {}, h("strong", { text: name }), h("small", { text: detail })), h("span", { text: "›", "aria-hidden": "true" }));
  $("live-empty").replaceChildren(
    h("div", { class: "idle-preview" }, iconEl("logoBig"), h("b", { text: "Live preview" }),
      h("span", { text: "Screenshots and actions appear here during a run." })),
    h("div", { class: "idle-options" },
      h("p", { class: "home-eyebrow", text: "This session" }),
      shortcut("Execution", info.env_label, () => openSettings("defaults")),
      shortcut(info.provider === "chatgpt" ? "ChatGPT plan" : "Model", info.model + (info.model_credential_ready ? "" : " · Needs setup"), () => openSettings("model")),
      shortcut("Project memory", info.memory ? "Enabled" : "Off", () => openSettings("knowledge")),
      shortcut("Test adapters", "Check desktop and browser setup", () => openSettings("runtime")),
      shortcut("Token usage", fmt(info.tokens.total_tokens) + " tokens", () => runChip("Token usage", I("tokens")))));
}

function openDraftForm() {
  if (!hasWorkspace()) return;
  const panel = workspacePanel("Draft a test");
  const form = h("form", { class: "workspace-form" },
    h("p", { class: "workspace-muted", text: "Describe the app, the task and what should happen. " +
      state.info.model + " will create a draft for you to review before saving or running." }),
    field("Scenario", "description", "", { rows: 6, required: true, maxlength: 4000,
      placeholder: "Open my app, submit an empty form and check that the email field shows a required message." }),
    h("div", { class: "workspace-actions" }, workspaceButton("Create draft", null, true, { type: "submit" }),
      workspaceButton("Model settings", () => openSettings("model"))));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const description = formValues(form).description.trim();
    if (!description) return;
    closeWorkspace();
    runChip("Draft a test · " + description, I("write_test", { description }));
  });
  panel.append(form);
  form.querySelector("textarea").focus();
}

function openRoamForm() {
  if (!hasWorkspace()) return;
  const panel = workspacePanel("Start Roam");
  const form = h("form", { class: "workspace-form" });
  const last = state.info.last_target || "";
  const adapterField = field("Target type", "adapter", state.info.last_adapter || (/^https?:\/\//i.test(last) ? "browser" : "desktop-gui"), {}, TEST_TYPES);
  const adapter = adapterField.querySelector("select");
  const target = h("div", {}, targetField(adapter.value, last));
  adapter.addEventListener("change", () => target.replaceChildren(targetField(adapter.value, target.querySelector("input").value)));
  const launch = workspaceButton("Start Roam", null, true, { type: "submit" });
  form.append(h("p", { class: "workspace-muted", text: "Let Argus explore a target using the selected model." }),
    h("div", { class: "workspace-grid" }, adapterField,
      field("Duration (minutes)", "minutes", state.info.time_minutes || 10, {
        type: "number", min: ".01", max: 240, step: "any", required: true,
      })),
    target, state.info.memory_enabled ? toggle("Use project memory", "memory", state.info.memory) :
      h("p", { class: "workspace-muted", text: "Memory is disabled in project settings." }),
    h("div", { class: "workspace-context-bar" }, h("span", { text: state.info.env_label }),
      h("span", { text: state.info.provider + " · " + state.info.model })),
    !state.info.model_credential_ready ? h("p", { class: "workspace-status error", text: "Check your model connection in Settings before starting Roam." }) : "",
    h("div", { class: "workspace-actions" }, launch, workspaceButton("Model settings", () => openSettings("model"))));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const value = formValues(form);
    closeWorkspace();
    runChip("Roam " + value.target, I("roam", {
      target: value.target, arguments: launchArguments(value), adapter: value.adapter, minutes: Number(value.minutes), memory: value.memory === "on",
    }));
  });
  panel.append(form);
}

async function openRunHistory(notice = "", limit = 60) {
  if (!hasWorkspace()) return;
  const panel = workspacePanel("Run history");
  const status = statusLine();
  workspaceStatus(status, "Loading results…");
  panel.append(status);
  try {
    const runs = await api().recent_runs(limit);
    if (!panel.isConnected) return;
    workspaceStatus(status, typeof notice === "string" ? notice : "", "success");
    if (!runs.length) {
      panel.append(h("p", { class: "workspace-muted", text: "Run a test or start Roam to see results and evidence here." }));
      return;
    }
    const filter = h("input", { type: "search", placeholder: "Search tests and Roam sessions", "aria-label": "Search run history" });
    const clear = workspaceButton("Clear history", () => reviewHistoryDeletion(), false, { class: "btn danger hov" });
    const list = h("div", { class: "workspace-list" });
    panel.append(h("div", { class: "workspace-input-row" }, filter, clear), list);
    if (runs.length === limit && limit < 500) panel.append(workspaceButton("Show older results", () => openRunHistory("", 500)));
    const show = () => {
      const term = filter.value.trim().toLowerCase();
      clear.disabled = !!term;
      const matches = runs.filter(run => (run.test + " " + (STATUS_LABEL[run.status] || run.status)).toLowerCase().includes(term));
      list.replaceChildren(...matches.map((run) => h("div", { class: "workspace-list-row" },
      h("div", { class: "workspace-row-title" }, h("strong", { text: run.test.replace(/\.test\.yaml$/, "") }),
        h("small", { text: [run.started_at ? new Date(run.started_at * 1000).toLocaleString() : "",
          run.kind === "roam" ? fmt(run.actions) + " actions" + (run.skipped ? " · " + fmt(run.skipped) + " skipped" : "")
            + " · " + fmt(run.findings) + " findings" : run.steps + " steps passed",
          run.duration + "s", fmt(run.tokens) + " tokens"].filter(Boolean).join(" · ") })),
      h("span", { class: "badge " + run.status, text: runLabel(run.status, run.unproven) }),
      workspaceButton("Details", () => showRunDetails(run)),
      run.evidence_key ? workspaceButton("Evidence", () => runEvidence(run.evidence_key)) : "",
      run.retained ? workspaceButton("Inspect Capsule", () => inspectRetainedCapsule(run.id)) :
        workspaceButton("Delete", () => reviewHistoryDeletion(run), false, { class: "btn danger hov", title: "Delete this run and its evidence" }))));
      if (!matches.length) list.append(h("p", { class: "workspace-muted", text: "No matching results" }));
    };
    filter.addEventListener("input", show);
    show();
  } catch {
    workspaceStatus(status, "Run history could not be loaded.", "error");
  }
}

async function reviewHistoryDeletion(run = null) {
  if (!hasWorkspace() || !canLeaveWorkspace()) return;
  const panel = workspacePanel(run ? "Delete this result?" : "Clear run history?");
  panel.classList.add("chat-edit");
  const back = workspaceButton("Cancel", () => openRunHistory());
  const status = statusLine();
  workspaceStatus(status, "Checking the saved reports and evidence…");
  panel.append(status, back);
  try {
    if (run === "latest") {
      run = (await api().recent_runs(1))[0];
      if (!run) return workspaceStatus(status, "There are no saved results.");
    }
    const selection = run ? run.id : "all";
    const plan = await api().preview_run_history(selection);
    if (!panel.isConnected) return;
    if (!plan.ok) return workspaceStatus(status, plan.error, "error");
    workspaceStatus(status, "");
    const label = plan.count === 1 ? "Delete result" : "Delete " + plan.count + " results";
    const confirm = workspaceButton(label, null, false, { class: "btn chat-delete", type: "submit" });
    const form = h("form", { class: "workspace-form" },
      run ? h("div", { class: "workspace-card" }, h("strong", { text: run.test }),
        h("small", { text: run.started_at ? new Date(run.started_at * 1000).toLocaleString() : "Saved result" })) :
        h("strong", { text: "All eligible tests and Roam results in this project, including older entries." }),
      h("p", { text: "This permanently deletes " + plan.count + (plan.count === 1 ? " result" : " results") +
        ", associated reports, screenshots and " + plan.evidence_count +
        (plan.evidence_count === 1 ? " verified evidence bundle." : " verified evidence bundles.") }),
      h("p", { class: "workspace-muted", text: "Result cards will be removed from chats. Messages, saved tests and project memory will stay. This cannot be undone." }),
      plan.skipped ? h("p", { class: "workspace-muted", text: plan.skipped + " protected or unverifiable entries will stay." }) : "",
      plan.shared ? h("p", { class: "workspace-muted", text: "Evidence shared with other results will stay." }) : "",
      status, h("div", { class: "workspace-actions" }, h("span", { class: "grow" }), back, confirm));
    panel.replaceChildren(form);
    back.focus();
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      if (state.pendingActions || allConversations().some(chatInFlight)) {
        return workspaceStatus(status, "Wait for active replies and jobs to finish, then try again.", "error");
      }
      form.dataset.changed = "true";
      workspaceAction(confirm, status, async () => {
        try {
          if (state.pollDone) await state.pollDone;
          const saved = await flushConversations();
          if (!saved.ok) return workspaceStatus(status, "Could not save your chats. No results were deleted.", "error");
          const result = await api().delete_run_history(selection, plan.snapshot);
          if (result.deleted) {
            for (const change of result.changed_chats || []) {
              const conv = allConversations().find(c => c.id === change.id);
              if (!conv) continue;
              for (const msg of conv.msgs) nodeCache.delete(msg.id);
              conv.msgs = change.msgs;
              conv.followups = [];
            }
            state.liveShown = null;
            state.liveTs = 0;
            $("screen-img").removeAttribute("src");
            $("screen-img").hidden = true;
            $("screen-ph").textContent = "";
            $("live-action").textContent = "";
            renderAll();
            await Promise.all([refreshTests(), refreshInfo(), updateLive()]);
          }
          if (!result.ok) {
            confirm.hidden = true;
            back.textContent = "Back to history";
            return workspaceStatus(status, result.error, "error");
          }
          await openRunHistory(result.deleted === 1 ? "Result deleted." : result.deleted + " results deleted.");
        } finally { delete form.dataset.changed; }
      }, "Deleting the selected results…");
    });
  } catch { workspaceStatus(status, "Could not review the stored results. Try reopening Run history.", "error"); }
}

async function showRunDetails(run) {
  const panel = workspacePanel(run.test.replace(/\.test\.yaml$/, ""));
  const status = statusLine();
  panel.append(status);
  workspaceStatus(status, "Loading steps…");
  try {
    const result = await api().run_details(run.id);
    if (!result.ok) return workspaceStatus(status, result.error, "error");
    const unproven = result.steps.filter((step) => step.verdict === "unproven").length;
    panel.replaceChildren(h("div", { class: "workspace-context-bar" },
      h("strong", { text: runLabel(result.status, unproven) }),
      h("span", { text: adapterShort(result.adapter) }),
      h("span", { text: result.kind === "roam" ? result.findings + " findings" : result.assertions + " assertions evaluated" }),
      h("span", { text: result.actions + (result.kind === "roam" ? " completed actions" : " recorded actions") })),
      ...result.notes.map((text) => h("p", { class: "workspace-muted", text })),
      h("div", { class: "workspace-list" }, result.steps.map((step) =>
        h("div", { class: "workspace-list-row" }, h("span", { class: "badge " + step.status, text: STATUS_LABEL[step.status] || step.status }),
          h("div", { class: "workspace-row-title" }, h("strong", { text: step.text }), h("small", { text: [step.note,
            step.verdict === "unproven" ? "unproven: no check confirmed this step" : ""].filter(Boolean).join(" · ") }))))),
      h("div", { class: "workspace-actions" }, workspaceButton("Run history", openRunHistory),
        run.evidence_key ? workspaceButton("Evidence", () => runEvidence(run.evidence_key), true) : "",
        state.tests.some((test) => test.file === run.test) ? workspaceButton("Edit current test", () => openTestEditor(run.test)) : "",
        run.retained ? null : workspaceButton("Delete result", () => reviewHistoryDeletion(run), false, { class: "btn danger hov" })));
  } catch { workspaceStatus(status, "Could not load the saved result.", "error"); }
}

function runEvidence(key) {
  closeWorkspace();
  return runChip("Verify run evidence", I("evidence", { key }));
}

function inspectRetainedCapsule(key) {
  const panel = workspacePanel("Inspect Failure Capsule");
  const status = statusLine();
  panel.append(h("p", { text: "Argus will reconnect to the same virtual machine, capture an observation, and return it to quarantine." }),
    workspaceButton("Reconnect and inspect", (event) => workspaceAction(event.currentTarget, status, async () => {
      const reply = await api().inspect_failure_capsule(key);
      if (!reply.ok) return workspaceStatus(status, reply.error, "error");
      panel.replaceChildren(h("p", { class: "workspace-status success", text: "Capsule quarantined · Generation " + reply.generation }),
        h("p", { class: "workspace-muted", text: reply.title || reply.capsule_id }),
        reply.screenshot ? h("img", { class: "workspace-capture", alt: "Retained Capsule observation",
          src: "data:image/png;base64," + reply.screenshot }) : "",
        workspaceButton("Run history", openRunHistory));
    }, "Reconnecting to the retained Capsule…"), true), status);
}

async function renderCapsuleSettings(body, config) {
  const detail = h("div", { class: "workspace-form" });
  const actions = h("div", { class: "workspace-actions capsule-tabs" });
  const tabs = [["check", "Readiness"], ["disk", "Prepared disk"], ["build", "Build from ISO"], ["published", "Published image"]];
  function select(tab) {
    if (!canLeaveWorkspace()) return;
    $("workspace-content").scrollTop = 0;
    actions.replaceChildren(...tabs.map(([key, text]) => workspaceButton(text, () => select(key), false,
      { "aria-pressed": String(tab === key) })));
    if (tab === "check") renderCapsuleChecks(detail, config, select);
    else if (tab === "disk") renderDiskForm(detail, config);
    else if (tab === "published") renderPublishedForm(detail, config);
    else renderBuildForm(detail, config);
  }
  body.replaceChildren(actions, detail);
  const build = await api().image_build_status();
  if (!body.isConnected) return;
  config.hosts = build.hosts;
  config.preferredOS = build.preferred_os;
  select(["running", "ready"].includes(build.state) ? "build" : "check");
}

function renderDiskForm(detail, config) {
  const cc = config.capsule;
  const form = h("form", { class: "workspace-form" });
  trackWorkspaceEdits(form);
  const status = statusLine();
  const submit = workspaceButton("Save prepared disk", null, true, { type: "submit" });
  form.append(h("h2", { text: "Use a prepared guest" }),
    h("p", { class: "workspace-muted", text: "Select a disk with an installed OS and the Argus guest agent. Hyper-V needs a Generation 2 Windows VHDX and an Internal switch." }),
    field("Hypervisor", "provider", cc.provider, {}, CAPSULE_PROVIDERS),
    field("Virtual disk", "image", cc.image, { required: true }, null, "disk"),
    field("Guest HTTPS CA certificate", "guest_ca_cert", cc.guest_ca_cert, { required: true }, null, "ca"),
    field("Guest bootstrap token", "guest_token", "", { type: "password", autocomplete: "new-password", maxlength: 4096 },
      null, null, "Leave blank to keep the configured credential."),
    field("VM storage folder", "vm_root", cc.vm_root, {}, null, "folder"),
    h("div", { class: "workspace-grid" },
      capsuleSwitchField(cc.switch_name, config.switches),
      field("Linux QEMU access group (if used)", "libvirt_qemu_group", cc.libvirt_qemu_group)),
    h("div", { class: "workspace-actions" }, submit), status);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    workspaceAction(submit, status, async () => {
      const result = await api().save_desktop_settings("disk", config.revision, formValues(form));
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      await refreshInfo();
      if (form.isConnected) {
        config.revision = result.revision;
        config.capsule = result.capsule;
        form.elements.namedItem("guest_token").value = "";
        delete form.dataset.changed;
        workspaceStatus(status, savedNote("Prepared disk saved. Open Readiness to check the host and settings.", result), "success");
      }
    }, "Saving Capsule settings…");
  });
  detail.replaceChildren(form);
}

function renderPublishedForm(detail, config) {
  const cc = config.capsule;
  const form = h("form", { class: "workspace-form" });
  const status = statusLine();
  const submit = workspaceButton("Verify and select image", null, true, { type: "submit" });
  form.append(h("h2", { text: "Use a published image" }),
    h("p", { class: "workspace-muted", text: "Argus verifies the image and its ATES evidence before making it available to Capsule tests." }),
    field("Environment definition", "environment_definition", cc.environment_definition, { required: true }, null, "definition"),
    field("Image library", "image_cache_root", cc.image_cache_root, { required: true }, null, "folder"),
    field("Provisioning evidence folder", "provisioning_evidence_root", cc.provisioning_evidence_root, {}, null, "folder",
      "Leave blank if evidence is kept in the image library."),
    field("VM storage folder", "vm_root", cc.vm_root, {}, null, "folder"),
    h("div", { class: "workspace-grid" }, field("Hypervisor", "provider", cc.provider, {}, CAPSULE_PROVIDERS),
      field("Disk format", "image_format", cc.image_format, {}, [["", "Automatic"], ["qcow2", "QCOW2"], ["raw", "RAW"], ["vhdx", "VHDX"]]),
      field("Hyper-V internal switch (if used)", "switch_name", cc.switch_name),
      field("Linux QEMU access group (if used)", "libvirt_qemu_group", cc.libvirt_qemu_group)),
    h("div", { class: "workspace-actions" }, submit), status);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    workspaceAction(submit, status, async () => {
      const result = await api().select_image(config.revision, formValues(form));
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      config.revision = result.revision;
      await refreshInfo();
      workspaceStatus(status, savedNote("Verified image selected. Choose Capsule under Execution defaults when ready to run.", result), "success");
    }, "Verifying image and evidence…");
  });
  detail.replaceChildren(form);
}

const BUILD_STAGES = {
  inspect_windows: "Checking the Windows edition and rechecking the ISO digest",
  guest_runtime: "Verifying the offline Argus guest service",
  support_media: "Creating the guest support ISO",
  saving_setup: "Finalizing setup files",
  quarantine: "Isolating the unverified guest disk",
  preflight: "Checking the selected files and host",
  cache_verification: "Verifying the existing image and evidence",
  media_verified: "Verifying the ISO and offline guest runtime",
  provider_selected: "Checking the hypervisor contract",
  installation: "Installing the OS and Argus runtime",
  baseline_validated: "Booting disposable Capsules to verify the image",
  image_hashed: "Hashing the immutable image",
  publication: "Publishing and verifying ATES evidence",
};

async function renderBuildForm(detail, config) {
  const slot = h("div", { class: "workspace-form" }, h("p", { class: "workspace-muted", text: "Checking host capabilities…" }));
  detail.replaceChildren(slot);
  try {
    const build = await api().image_build_status();
    if (!slot.isConnected) return;
    const status = statusLine();
    if (build.state === "running") {
      const cancel = workspaceButton("Cancel build", (event) => workspaceAction(event.currentTarget, status, async () => {
        const reply = await api().cancel_image_build();
        workspaceStatus(status, reply.ok ? "Cancellation requested. Waiting for verified cleanup." : reply.error,
          reply.ok ? "" : "error");
      }, "Requesting cancellation…"), false, { disabled: build.cancelling ||
        ["publication", "saving_setup", "quarantine"].includes(build.stage) });
      workspaceStatus(status, build.cancelling ? "Waiting for verified cleanup…" : BUILD_STAGES[build.stage] || BUILD_STAGES.preflight);
      slot.replaceChildren(h("h2", { text: "Image build in progress" }), h("progress", { "aria-label": "Image build in progress" }), status, cancel);
      setTimeout(() => { if (slot.isConnected) renderBuildForm(detail, config); }, 1200);
      return;
    }
    if (["files_ready", "pending_validation"].includes(build.state)) {
      const files = build.state === "files_ready";
      slot.replaceChildren(h("h2", { text: files ? "Guest files prepared" : "Installer stopped · Verification pending" }),
        h("p", { text: files ? "Argus created a guest support ISO and profile.json. No Windows installation or VM started." :
          "The disk is quarantined. Windows setup and guest security still need independent verification. This disk cannot be used for Roam." }),
        h("label", { class: "workspace-field" }, files ? "Guest support ISO" : "Unverified disk",
          h("input", { value: build.output, readonly: true, onFocus: e => e.target.select() })),
        h("div", { class: "workspace-actions" }, workspaceButton("Back to setup", () => buildInputs(slot, build.hosts, config))));
      return;
    }
    if (build.state === "ready") {
      const use = workspaceButton("Use verified image", (event) => workspaceAction(event.currentTarget, status, async () => {
        const result = await api().select_image(config.revision);
        if (!result.ok) return workspaceStatus(status, result.error, "error");
        await refreshInfo();
        config.revision = result.revision;
        workspaceStatus(status, savedNote("Image selected. Choose Capsule under Execution defaults when ready to run.", result), "success");
      }, "Verifying the published image…"), true);
      slot.replaceChildren(h("h2", { text: build.name }), h("p", { class: "workspace-status success", text: "Image and ATES evidence verified." }),
        h("dl", { class: "workspace-facts" },
          h("dt", { text: "Environment" }), h("dd", { text: build.environment_id }),
          h("dt", { text: "Image SHA-256" }), h("dd", { text: build.image_sha256 }),
          h("dt", { text: "ATES run" }), h("dd", { text: build.evidence_run_id })),
        h("div", { class: "workspace-actions" }, use, workspaceButton("Build another", () => buildInputs(slot, build.hosts, config))), status);
      return;
    }
    buildInputs(slot, build.hosts, config, build);
  } catch {
    slot.replaceChildren(h("p", { class: "workspace-status error", role: "alert", text: "Could not check image build status." }));
  }
}

function buildInputs(slot, hosts, config, previous = {}) {
  const form = h("form", { class: "workspace-form" });
  const profile = field("Operating system", "os", config.preferredOS || "ubuntu", {},
    [["ubuntu", "Ubuntu x86-64"], ["windows-11", "Windows 11 x86-64"]]);
  const status = statusLine();
  const readiness = statusLine();
  const fields = h("fieldset", { class: "workspace-build-fields" });
  const submit = workspaceButton("Build verified image", null, true, { type: "submit" });
  const cc = config.capsule;
  const suffix = { required: true, minlength: 64, maxlength: 64, pattern: "[0-9a-fA-F]{64}" };
  const iso = field("Installation ISO", "iso", "", { required: true }, null, "iso");
  const bundle = field("Approved offline guest runtime ZIP", "runtime", "", { required: true }, null, "runtime");
  const preset = h("div", { class: "workspace-grid" });
  fields.append(field("Image name", "name", "", { required: true, maxlength: 100 }), preset,
    h("div", { class: "workspace-grid" }, iso, field("Approved ISO SHA-256", "iso_sha256", "", suffix),
      bundle, field("Approved runtime SHA-256", "runtime_sha256", "", suffix)),
    field("Runtime version", "runtime_version", "", { required: true, placeholder: "Version from the runtime bundle" }),
    h("div", { class: "workspace-grid workspace-three" },
      field("Virtual CPUs", "cpu_count", 4, { required: true, type: "number", min: 1 }),
      field("RAM (MiB)", "memory_mb", 4096, { required: true, type: "number", min: 1024 }),
      field("Disk size (GiB)", "disk_size_gib", 40, { required: true, type: "number", min: 16 })),
    h("div", { class: "workspace-grid" },
      field("Image library", "cache_root", cc.image_cache_root, { required: true }, null, "folder"),
      field("VM storage folder", "vm_root", cc.vm_root, { required: true }, null, "folder")));
  const guidance = h("p", { class: "workspace-muted" });
  const inspect = isoInspector(config);
  const guest = h("div", { class: "workspace-form" });
  const actions = h("div", { class: "workspace-actions" }, submit);
  form.append(h("h2", { text: "Build from an approved ISO" }), profile, readiness, guidance, status);
  const profileSelect = profile.querySelector("select");
  function renderProfile() {
    const windows = profileSelect.value === "windows-11";
    const blocker = hosts[profileSelect.value];
    const preparing = windows && !!blocker;
    if (preparing) {
      fields.remove();
      actions.remove();
      inspect.remove();
      slot.append(guest);
    } else {
      guest.remove();
      status.before(fields, actions);
      slot.append(inspect);
    }
    if (preparing && !guest.childElementCount) renderWindowsGuest(guest, config, slot, blocker, previous);
    workspaceStatus(readiness, preparing ? "" : blocker, "error");
    guidance.hidden = preparing;
    status.hidden = preparing || !status.textContent;
    guidance.textContent = !blocker
      ? "Choose a host-only network and supply approved digests for your installation media and offline runtime."
      : "Review the host requirements in Readiness. You can still inspect your installation media below.";
    const disk = fields.querySelector('[name="disk_size_gib"]');
    disk.min = windows ? 64 : 16;
    if (windows && disk.valueAsNumber < 64) disk.value = 64;
    fields.hidden = !!blocker;
    inspect.hidden = !blocker || preparing;
    fields.disabled = !!blocker;
    submit.disabled = !!blocker;
    preset.replaceChildren(
      windows ? field("Release", "release", "24H2", {}, [["24H2", "24H2"], ["23H2", "23H2"]])
        : field("Release", "release", "24.04", { required: true }),
      windows ? field("Edition", "edition", "core", {},
        [["core", "Home"], ["professional", "Professional"], ["education", "Education"],
          ["enterprise", "Enterprise"], ["enterpriseeval", "Enterprise Evaluation"]])
        : field("Flavor", "flavor", "server", {}, [["server", "Server"], ["desktop", "Desktop"]]),
      field("Disk format", "format", windows ? "vhdx" : "qcow2", {},
        windows ? [["vhdx", "VHDX"]] : [["qcow2", "QCOW2"], ["raw", "RAW"]]),
      field("Host-only network", "network", windows ? cc.switch_name : cc.network_name, { required: true }),
      windows ? "" : field("Linux QEMU access group", "qemu_group", cc.libvirt_qemu_group, { required: true }),
      windows ? "" : field("Host-reachable Ubuntu package mirror", "mirror", "", { required: true, type: "url" }));
  }
  profileSelect.addEventListener("change", renderProfile);
  if (previous.error) workspaceStatus(status, previous.error, "error");
  if (previous.state === "cancelled") workspaceStatus(status, "Image build cancelled.");
  slot.replaceChildren(form);
  renderProfile();
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    workspaceAction(submit, status, async () => {
      const result = await api().start_image_build(formValues(form));
      if (!result.ok) return workspaceStatus(status, result.error, "error");
      if (slot.isConnected) renderBuildForm(slot.parentElement, config);
    }, "Starting the image build…");
  });
}
