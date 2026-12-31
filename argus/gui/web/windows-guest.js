/* Windows setup separates offline files, an explicitly authorized installer,
   and publication. Only the verified publication flow can bind a Capsule. */
"use strict";

async function renderWindowsGuest(host, config, slot, blocker, previous) {
  const loading = statusLine();
  host.replaceChildren(loading);
  workspaceStatus(loading, "Checking Windows access and guest tools…");
  let setup;
  try { setup = await api().windows_guest_setup(); }
  catch { setup = { error: "Windows guest settings are unavailable. Reopen Capsules to retry." }; }
  if (!slot.isConnected) return;
  if (!setup.ok) return workspaceStatus(loading, setup.error, "error");
  const saved = setup.settings;
  const form = h("form", { class: "workspace-form" });
  form.addEventListener("submit", e => e.preventDefault());
  const status = statusLine();
  const scanStatus = statusLine();
  const pick = field("ISO file", "iso", config.inspection?.path || saved.iso || "",
    { placeholder: "Choose a Windows 11 x64 ISO" }, null, "iso");
  const file = pick.querySelector("input");
  const editionField = field("Guest edition", "edition", "", { disabled: true }, [["", "Inspect the ISO first"]]);
  const edition = editionField.querySelector("select");
  const scanOutput = h("div", { class: "capsule-media-result" });
  const approved = field("Approved ISO SHA-256", "approved_sha256", "", {
    maxlength: 64, placeholder: "Paste a trusted publisher checksum", autocomplete: "off" });
  const digestInput = approved.querySelector("input");
  const access = field("Internal switch", "switch_name", saved.switch_name || config.capsule.switch_name,
    { disabled: !setup.switches.length }, [["", "Select an Internal switch"], ...setup.switches.map(n => [n, n])]);
  const switchSelect = access.querySelector("select");
  const license = toggle("I have the rights to install this edition in a VM and accept its license terms.",
    "license_confirmed", false);
  const consent = license.querySelector("input");
  consent.autocomplete = "off";
  const note = h("p", { class: "workspace-muted" });
  const save = workspaceButton("Save setup", () => action(save, "save"));
  const prepare = workspaceButton("Prepare guest files", () => action(prepare, "files"), true);
  const install = workspaceButton("Install Windows in a VM", () => action(install, "install"), true);
  const problem = statusLine();
  const terms = h("details", { class: "workspace-details" },
    h("summary", { text: "Install Windows in Hyper-V" }),
    h("div", { class: "workspace-form" },
      h("p", { text: "This creates a temporary installer VM and an unverified disk. The disk stays quarantined until guest security is validated. It cannot run Roam." }),
      access, approved, license, problem, h("div", { class: "workspace-actions" }, install)));
  const scan = workspaceButton("Inspect ISO", () => workspaceAction(scan, scanStatus, async () => {
    const path = file.value.trim();
    clearMedia();
    if (!path) return workspaceStatus(scanStatus, "Choose a Windows ISO first.", "error");
    const result = await api().inspect_installation_iso(path);
    if (!form.isConnected || file.value.trim() !== path) return;
    if (!result.ok) return workspaceStatus(scanStatus, result.error, "error");
    config.inspection = { path, result };
    showMedia(result);
  }, "Reading edition metadata and calculating SHA-256…"));
  const runtime = setup.runtime
    ? h("p", { class: "workspace-muted", text: "Included Argus guest service · " + setup.runtime +
      " · Verified during preparation" })
    : h("div", { class: "workspace-form" },
      field("Approved guest runtime ZIP", "runtime", "", {}, null, "runtime"),
      h("div", { class: "workspace-grid" }, field("Runtime SHA-256", "runtime_sha256", ""),
        field("Runtime version", "runtime_version", "")));
  const evaluation = workspaceButton("Microsoft Evaluation Center ↗", event =>
    workspaceAction(event.currentTarget, status, async () => {
      const opened = await api().windows_evaluation_info();
      workspaceStatus(status, opened ? "" : "Could not open Microsoft Evaluation Center.", "error");
    }, "Opening Microsoft’s website…"));
  const resource = (label, key, value, min, max) =>
    field(label, key, saved[key] || value, { type: "number", required: true, min, max });
  const machine = h("details", { class: "workspace-details" },
    h("summary", { text: "Virtual machine and storage" }),
    h("div", { class: "workspace-form" },
      field("Guest storage folder", "storage", saved.storage || setup.storage, { required: true }, null, "folder"),
      h("div", { class: "workspace-grid workspace-three" },
        resource("Virtual CPUs", "cpu_count", 4, 2, 64),
        resource("RAM (MiB)", "memory_mb", 4096, 4096, 1048576),
        resource("Disk size (GiB)", "disk_size_gib", 64, 64, 4096)),
      h("p", { class: "workspace-muted", text: "Generation 2 · Secure Boot · TPM 2.0 · Isolated network" })));
  function update() {
    const selected = !!edition.value && !!config.inspection;
    prepare.disabled = !selected;
    note.textContent = edition.value === "enterpriseeval"
      ? "Evaluation media has separate terms and an expiry. Sign-in and activation may require network access."
      : "Windows Home has no built-in trial. Microsoft offers a separate 90-day Enterprise evaluation with its own ISO and terms.";
    const reason = setup.host_issue || (!selected ? "Inspect your ISO and select an edition." :
      !switchSelect.value ? "Choose the guest’s Internal switch." :
      digestInput.value.trim().toLowerCase() !== config.inspection.result.sha256 ?
        "The approved checksum must match this ISO." :
        !consent.checked ? "Review the license terms before installing." : "");
    install.disabled = !!reason;
    workspaceStatus(problem, reason, setup.host_issue ? "error" : "");
  }
  function resetApproval() {
    consent.checked = false;
    digestInput.value = "";
    update();
  }
  function clearMedia() {
    delete config.inspection;
    scanOutput.replaceChildren();
    edition.disabled = true;
    edition.replaceChildren(new Option("Inspect the ISO first", ""));
    resetApproval();
  }
  function showMedia(result) {
    const profiles = result.windows_profiles || [];
    scanOutput.replaceChildren(
      h("details", { class: "guest-hash" }, h("summary", { text: result.name + " · " +
        (result.size / (1024 ** 3)).toFixed(2) + " GiB · SHA-256" }),
        h("label", { class: "workspace-field" }, "SHA-256",
          h("input", { value: result.sha256, readonly: true, onFocus: e => e.target.select() })),
        h("p", { class: "workspace-muted", text: result.description })));
    if (profiles.length) {
      edition.replaceChildren(...profiles.map(p => new Option(p.name + " · " + p.release, p.edition)));
      if (profiles.some(p => p.edition === saved.edition)) edition.value = saved.edition;
      edition.disabled = false;
    }
    workspaceStatus(scanStatus, profiles.length ? "" :
      "No supported Windows profiles found. Use a 23H2 or 24H2 English (US) x64 ISO with sources/install.wim.", "error");
    resetApproval();
  }
  function action(button, operation) {
    if (button.disabled || !form.reportValidity()) return;
    const values = formValues(form);
    const isInstall = operation === "install";
    if (isInstall && !window.confirm("Start a temporary Hyper-V VM to install " +
        edition.selectedOptions[0].textContent + " from " + file.value.trim() + "?\n\n" +
        "Windows Setup will accept the terms you confirmed. The disk will remain unverified and cannot run Roam.")) {
      consent.checked = false;
      update();
      return;
    }
    values.iso = file.value.trim();
    if (!values.edition && values.iso === saved.iso) values.edition = saved.edition;
    delete values.license_confirmed;
    delete values.approved_sha256;
    if (operation !== "save") {
      values.operation = operation;
      values.inspected_sha256 = config.inspection.result.sha256;
    }
    if (isInstall) Object.assign(values, { approved_sha256: digestInput.value, license_confirmed: consent.checked,
      install_confirmed: true });
    form.inert = true;
    workspaceAction(button, status, async () => {
      const reply = await api().save_windows_guest_setup(values);
      if (!reply.ok) return workspaceStatus(status, reply.error, "error");
      saved.edition = values.edition;
      saved.iso = values.iso;
      delete form.dataset.changed;
      if (operation === "save") return workspaceStatus(status,
        "Setup saved for this project. License approval is never saved.", "success");
      consent.checked = false;
      const start = await api().prepare_windows_guest(values);
      if (!start.ok) return workspaceStatus(status, start.error, "error");
      if (host.isConnected) renderBuildForm(slot.parentElement, config);
    }, "Saving setup…").finally(() => { form.inert = false; update(); });
  }
  file.addEventListener("input", () => { clearMedia(); workspaceStatus(scanStatus, ""); });
  edition.addEventListener("change", resetApproval);
  form.addEventListener("input", () => { workspaceStatus(status, ""); update(); });
  form.append(h("div", { class: "guest-media" }, pick, scan), scanStatus, scanOutput, editionField,
    runtime, machine,
    h("p", { class: "workspace-muted", text: "Prepare a support ISO and save this setup without installing Windows or starting a VM." }),
    h("div", { class: "workspace-actions" }, prepare, save), status,
    h("div", { class: "guest-evaluation" }, note, evaluation), terms);
  host.replaceChildren(form, h("div", { class: "guest-publication" },
    workspaceButton("Build verified image", null, false, { disabled: true }),
    h("p", { class: "workspace-muted", text: blocker })));
  if (previous.error) workspaceStatus(status, previous.error, "error");
  if (previous.state === "cancelled") workspaceStatus(status, "Guest preparation cancelled.");
  if (config.inspection) showMedia(config.inspection.result);
  update();
}
