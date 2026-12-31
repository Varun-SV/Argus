/* Read-only host checks and a separate, explicit guest test. */
"use strict";

async function checkCapsuleBeforeRun(options, conv) {
  if ((options.environment || state.info?.environment) !== "capsule") return true;
  const { sayError, setFollowups, withThinking } = inConv(conv);
  const requested = options.capsule_provider || state.info?.capsule_provider || "auto";
  const result = await withThinking(() => api().capsule_readiness(requested));
  if (!result?.ready) {
    sayError("Capsule could not start. " + (result?.error || result?.summary || "Check the guest settings.") +
      " Nothing ran locally.");
    setFollowups([{ label: "Capsule setup", intent: I("workspace", { panel: "capsules" }) }]);
    return false;
  }
  // Never pick up a switch back to Local while we waited for the host.
  options.environment = "capsule";
  options.capsule_provider = result.provider;
  return true;
}

function capsuleSwitchField(value, names) {
  const switches = field("Hyper-V internal switch (if used)", "switch_name", value);
  if (names?.length) {
    const input = switches.querySelector("input");
    const id = input.id + "-choices";
    input.setAttribute("list", id);
    switches.append(h("datalist", { id }, names.map(name => h("option", { value: name }))));
  }
  return switches;
}

function isoInspector(config) {
  const status = statusLine();
  const output = h("div", { class: "capsule-media-result" });
  const media = field("ISO file", "media_path", config.inspection?.path || "", { placeholder: "Choose a local .iso file" }, null, "iso");
  const input = media.querySelector("input");
  input.addEventListener("input", () => { delete config.inspection; output.replaceChildren(); workspaceStatus(status, ""); });
  const check = workspaceButton("Inspect ISO", (event) => workspaceAction(event.currentTarget, status, async () => {
    output.replaceChildren();
    const path = input.value.trim();
    if (!path) return workspaceStatus(status, "Choose an installation ISO first.", "error");
    const result = await api().inspect_installation_iso(path);
    if (!output.isConnected || input.value.trim() !== path) return;
    if (!result.ok) return workspaceStatus(status, result.error, "error");
    config.inspection = { path, result };
    workspaceStatus(status, "");
    output.replaceChildren(h("strong", { text: result.name + " · " + fmt(result.size) + " bytes" }),
      h("label", {}, "SHA-256", h("input", { value: result.sha256, readonly: true, onFocus: e => e.target.select() })),
      h("p", { class: "workspace-muted", text: result.description }));
    if (result.windows_profiles?.length) output.append(
      h("p", { text: "Available profiles · " + result.windows_profiles.map(p => p.name + " " + p.release).join(", ") }),
      h("p", { class: "workspace-muted", text: "Choose Build from ISO to prepare guest files with this installer." }));
  }, "Reading the ISO and calculating its SHA-256…"));
  return h("details", { class: "workspace-details" },
    h("summary", { text: "Inspect installation media" }),
    h("div", { class: "workspace-form" },
      h("p", { class: "workspace-muted", text: "Read a local ISO without mounting or installing it. This does not create a virtual disk." }),
      media, h("div", { class: "workspace-actions" }, check), status, output));
}

function renderCapsuleChecks(detail, config, select) {
  const status = statusLine();
  const report = h("div", { class: "capsule-report", "aria-live": "polite" });
  const header = h("div", { class: "capsule-heading" });
  const check = workspaceButton("Check readiness", () => refresh(), true);
  header.append(h("div", {}, h("h2", { text: "Capsule readiness" }),
    h("p", { class: "workspace-muted", text: "Checks the saved setup. No VM starts during this check." })), check);

  function render(result) {
    if (!report.isConnected) return;
    if (!result.ok) return workspaceStatus(status, result.error, "error");
    const windows = result.provider === "hyperv";
    const failed = result.checks.filter(row => !row.ok);
    const passed = result.checks.filter(row => row.ok);
    const group = rows => h("ul", { class: "capsule-list" }, rows.map(row =>
      h("li", { class: row.ok ? "passed" : "blocked" },
        h("span", { "aria-label": row.ok ? "Passed" : "Needs attention", text: row.ok ? "✓" : "!" }),
        h("div", {}, h("strong", { text: row.label }), h("p", { text: row.detail })))));
    const provider = windows ? "Hyper-V" : "libvirt/KVM";
    config.switches = result.switches;
    const bootStatus = statusLine();
    const boot = workspaceButton("Test guest boot", () => {
      if (!window.confirm("Start a disposable " + provider + " VM, check the guest connection, then remove the test VM? No model or test target will run.")) return;
      workspaceAction(boot, bootStatus, async () => {
        check.disabled = true;
        try {
          const reply = await api().test_capsule_boot(config.revision, result.provider);
          workspaceStatus(bootStatus, reply.error || reply.summary, reply.booted ? "success" : "error");
        } finally { check.disabled = false; }
      }, "Starting the disposable guest and verifying its connection. This can take several minutes…");
    }, true, { disabled: !result.ready });
    workspaceStatus(status, "");
    report.replaceChildren(
      h("h3", { text: provider + (failed.length ? " · " + failed.length + " checks need attention" : " · Checks passed") }),
      failed.length ? group(failed) : h("p", { class: "workspace-muted", text: result.summary }),
      passed.length ? h("details", { class: "workspace-details" },
        h("summary", { text: passed.length + " checks passed" }), group(passed)) : "",
      h("div", { class: "workspace-actions" }, boot,
        workspaceButton("Execution defaults", () => openSettings("defaults"))), bootStatus,
      h("div", { class: "workspace-card" }, h("h2", { text: "Getting a guest ready" }),
        h("p", { text: windows
          ? "Use an authorized Windows account and a dedicated Internal switch. The Windows disk must already have the Argus guest agent running at sign-in, a trusted HTTPS certificate and its matching bootstrap token."
          : "Use Linux with libvirt/KVM, a host-only network and an Argus guest. Choose a prepared disk or verify a published image." }),
        windows && config.hosts?.["windows-11"] ? h("p", { class: "workspace-muted",
          text: "Build from ISO can prepare Windows guest files offline. Running an ISO-derived guest remains blocked until startup credential protection is verified." }) : "",
        h("div", { class: "workspace-actions" },
          windows ? workspaceButton("Prepare from ISO", () => select("build")) : null,
          workspaceButton("Set up prepared disk", () => select("disk")),
          workspaceButton("Machine settings", () => openSettings("machine")))));
  }

  function refresh() {
    report.replaceChildren();
    return workspaceAction(check, status, async () => render(await api().capsule_readiness(null)),
      "Checking host access, network and saved guest settings…");
  }
  detail.replaceChildren(header, isoInspector(config), status, report);
  refresh();
}
