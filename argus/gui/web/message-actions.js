/* Message tools in the desktop conversation. Only a user click writes the clipboard. */
"use strict";

const MESSAGE_ICONS = {
  copy: '<rect x="8" y="8" width="12" height="13" rx="2"/><path d="M5 16H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
  edit: '<path d="m4 16-1 5 5-1L21 7l-4-4L4 16Zm10-10 4 4"/>',
  branch: '<circle cx="6" cy="5" r="2.5"/><circle cx="6" cy="19" r="2.5"/><circle cx="18" cy="5" r="2.5"/><path d="M6 8v8m12-8c0 6-12 2-12 8"/>',
  fresh: '<path d="M13 4H6a3 3 0 0 0-3 3v9a3 3 0 0 0 3 3h2l4 3v-3h5a3 3 0 0 0 3-3v-4M19 2v7m-3.5-3.5h7"/>',
  done: '<path d="m4 12 5 5L20 6"/>',
};

for (const [name, shape] of Object.entries(MESSAGE_ICONS)) {
  ICON["message-" + name] = '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">' + shape + '</svg>';
}
const messageIcon = name => iconEl("message-" + name);

function messageText(msg, body) {
  if (typeof msg.text === "string" && ["text", "user"].includes(msg.kind)) return msg.text;
  if (msg.kind === "spec" && msg.draft?.yaml) return msg.draft.yaml;
  // Copy visible card information without button labels or hidden controls.
  const copy = body.cloneNode(true);
  copy.querySelectorAll("button, [hidden], svg").forEach(node => node.remove());
  copy.classList.add("copy-snapshot");
  document.body.append(copy);
  try { return copy.innerText.trim(); }
  finally { copy.remove(); }
}

async function copyPlainText(text) {
  if (!text) return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    // Some embedded browsers disable the async clipboard API.
    const previous = document.activeElement;
    const input = h("textarea", { class: "copy-snapshot", readonly: true, tabindex: -1 });
    input.value = text;
    document.body.append(input);
    try {
      input.select();
      return document.execCommand("copy");
    } catch { return false; }
    finally {
      input.remove();
      previous?.focus({ preventScroll: true });
    }
  }
}

function messageActions(msg, body) {
  const group = h("section", { class: "message-tools", role: "group", "aria-label": "Message actions" });
  const status = h("span", { class: "copy-status", role: "status", "aria-live": "polite" });
  const button = (name, label, handler) => h("button", {
    class: "message-tool hov", title: label, "aria-label": label, onClick: handler,
  }, messageIcon(name));
  let reset;
  const copy = button("copy", "Copy message", async () => {
    clearTimeout(reset);
    copy.disabled = true;
    const ok = await copyPlainText(messageText(msg, body));
    copy.disabled = false;
    copy.replaceChildren(messageIcon(ok ? "done" : "copy"));
    status.textContent = ok ? "Copied" : "Copy failed. Select the text and press Ctrl+C.";
    status.classList.toggle("err", !ok);
    reset = setTimeout(() => {
      status.textContent = "";
      copy.replaceChildren(messageIcon("copy"));
    }, ok ? 1700 : 5500);
  });
  group.append(copy);
  if (msg.kind === "user") group.append(button("edit", "Edit message", () => editChatMessage(state.conv, msg)));
  if (["user", "text"].includes(msg.kind) && !msg.review && typeof msg.text === "string") {
    group.append(button("branch", "Branch from here", () => branchChat(state.conv, msg)),
      button("fresh", "Use in new chat", () => {
        if (state.closing || !state.conv.msgs.includes(msg)) return;
        newChat();
        prefill(msg.text);
      }));
  }
  group.append(status);
  return group;
}
