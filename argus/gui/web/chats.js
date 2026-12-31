/* Project chat controls. Test results, evidence and project memory live separately. */
"use strict";

$("manage-chats").addEventListener("click", () => openChatManager());

function recentChatRow(chat) {
  const current = chat === state.conv;
  return h("div", { class: "chat-recent" + (current ? " current" : "") },
    h("button", {
      class: "recent" + (current ? " current" : ""), title: chat.title, text: chat.title,
      "aria-current": current ? "true" : null, onClick: () => openConversation(chat.id),
    }),
    h("button", {
      class: "chat-options hov", title: "Rename or delete chat", "aria-label": "Chat options for " + chat.title,
      "aria-haspopup": "dialog", onClick: () => editChatName(chat),
    }, h("span", { text: "•••", "aria-hidden": "true" })));
}

const savedChats = () => byActivity(allConversations().filter((chat) => chat.msgs.length));
const chatName = (chat) => chat.title || "Untitled chat";
const chatDate = (chat) => {
  const date = new Date(chat.updated);
  return Number.isFinite(date.getTime()) ? date.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }) : "";
};

function openChatManager(query = "", notice = "") {
  if (!hasWorkspace() || !canLeaveWorkspace()) return;
  const panel = workspacePanel("Manage chats");
  const search = h("input", { type: "search", "aria-label": "Search chats", placeholder: "Search titles and messages",
    autocomplete: "off", value: query, onInput: showMatches });
  const list = h("div", { class: "workspace-list" });
  const count = h("span", { class: "workspace-muted", role: "status" });
  const status = statusLine();
  const back = (message) => openChatManager(search.value, message);
  const clear = workspaceButton("Clear chats", () => confirmClearChats(back), false, { class: "btn danger hov" });
  panel.append(h("div", { class: "workspace-input-row" }, search, clear), status, count, list);
  function showMatches() {
    workspaceStatus(status, "");
    const chats = savedChats();
    const needle = search.value.trim().toLocaleLowerCase();
    const matches = (text) => typeof text === "string" && text.toLocaleLowerCase().includes(needle);
    const results = chats.filter((chat) => !needle || matches(chatName(chat)) || chat.msgs.some((msg) => matches(msg.text)));
    // A filtered list must never look like the scope of a project-wide clear.
    clear.disabled = !!needle || !chats.some((chat) => !chatInFlight(chat));
    clear.title = needle ? "Clear the search to manage all chats" : "Delete idle chats in this project";
    count.textContent = (needle ? results.length + " of " : "") + chats.length + (chats.length === 1 ? " chat" : " chats");
    list.replaceChildren(...results.map((chat) => {
      const busy = chatInFlight(chat);
      const meta = [chat === state.conv ? "Current" : "", busy ? "In progress" : "", chatDate(chat)].filter(Boolean);
      const open = workspaceButton("", () => {
        closeWorkspace();
        openConversation(chat.id);
        $("input").focus();
      }, false, { class: "chat-open workspace-row-title hov", "aria-label": "Open " + chatName(chat) });
      open.append(h("strong", { text: chatName(chat) }), h("small", { text: meta.join(" · ") }));
      return h("div", { class: "workspace-list-row" }, open,
        workspaceButton("Rename", () => editChatName(chat, back)),
        workspaceButton("Delete", () => confirmChatDeletion(chat, back), false, {
          class: "btn danger hov", disabled: busy, title: busy ? "Wait for the reply, run or watch to finish" : null,
        }));
    }));
    if (!results.length) list.append(h("p", { class: "workspace-muted", text: needle ? "No matching chats" : "No saved chats yet." }));
  }
  showMatches();
  workspaceStatus(status, notice, "success");
  search.focus();
}

function editChatName(chat, back = null) {
  const panel = workspacePanel(back ? "Rename chat" : "Chat options");
  panel.classList.add("chat-edit");
  const name = field("Chat name", "title", chat.title, { required: true, maxlength: 120, autocomplete: "off" });
  const input = name.querySelector("input");
  const actions = h("div", { class: "workspace-actions" });
  if (!back) actions.append(workspaceButton("Delete chat", () => confirmChatDeletion(chat), false, {
    class: "btn danger hov", disabled: chatInFlight(chat), title: "Delete this conversation",
  }));
  actions.append(h("span", { class: "grow" }), workspaceButton("Cancel", () => back ? back() : closeWorkspace()));
  const save = workspaceButton("Save name", null, true, { type: "submit" });
  actions.append(save);
  const status = statusLine();
  const form = h("form", { class: "workspace-form" }, name, status, actions);
  if (!back && chatInFlight(chat)) form.append(h("p", { class: "workspace-muted",
    text: "You can delete this chat after the reply, run or watch finishes." }));
  panel.append(form);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const title = input.value.trim();
    if (!title) return workspaceStatus(status, "Enter a name for this chat.", "error");
    saveChatChanges(save, status, { rename: chat, title, ready: (chats) => chats.includes(chat) },
      () => back ? back("Chat renamed.") : closeWorkspace());
  });
  input.select();
}

function confirmChatDeletion(chat = state.conv, back = null) {
  confirmChatRemoval([chat], false, back);
}

function confirmClearChats(back = null) {
  confirmChatRemoval(savedChats(), true, back);
}

function confirmChatRemoval(chats, bulk, back) {
  if (!hasWorkspace() || !canLeaveWorkspace()) return;
  // Freeze the reviewed set. Chats that finish in the background while the
  // prompt is open must survive a bulk delete.
  const targets = chats.filter((chat) => chat.msgs.length && !chatInFlight(chat));
  const reviewed = targets.map((chat) => ({ chat, count: chat.msgs.length, updated: chat.updated }));
  const label = bulk ? "Delete " + targets.length + (targets.length === 1 ? " chat" : " chats") : "Delete chat";
  const panel = workspacePanel(targets.length ? label + "?" : "No chats to delete");
  panel.classList.add("chat-edit");
  const cancel = workspaceButton("Cancel", () => back ? back() : closeWorkspace());
  if (!targets.length) {
    panel.append(h("p", { text: chats.length && chats.some(chatInFlight) ?
      "Wait for the reply, run or watch to finish before deleting." : "There are no saved messages to delete." }), cancel);
    cancel.focus();
    return;
  }
  const preview = h("ul", { class: "chat-review scroll" }, targets.map((chat) =>
    h("li", {}, h("strong", { text: chatName(chat) }), h("small", { text: chatDate(chat) }))));
  const status = statusLine();
  const remove = workspaceButton(label, null, false, { type: "submit", class: "btn chat-delete" });
  const form = h("form", { class: "workspace-form" }, preview,
    h("p", { text: "Messages will be permanently deleted from this project’s chat history. Tests, run history, evidence and project memory will stay." }),
    targets.length < chats.length ? h("p", { class: "workspace-muted", text: "Chats with work in progress will stay." }) : null,
    status, h("div", { class: "workspace-actions" }, h("span", { class: "grow" }), cancel, remove));
  panel.append(form);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    saveChatChanges(remove, status, {
      remove: new Set(targets),
      ready: (saved) => reviewed.every(({ chat, count, updated }) =>
        saved.includes(chat) && chat.msgs.length === count && chat.updated === updated && !chatInFlight(chat)),
    }, () => {
      if (back) back(targets.length === 1 ? "Chat deleted." : targets.length + " chats deleted.");
      else { closeWorkspace(); $("input").focus(); }
    });
  });
  cancel.focus();
}

function saveChatChanges(button, status, edit, done) {
  // Keep this form in the foreground while the write is pending. workspaceAction
  // also holds up native close so it cannot flush an obsolete snapshot.
  const form = button.form;
  form.dataset.changed = "true";
  return workspaceAction(button, status, async () => {
    let result;
    try { result = await flushConversations(edit); }
    finally { delete form.dataset.changed; }
    if (result.ok) done();
    else workspaceStatus(status, result.error, "error");
  }, "Saving changes…");
}

function applyChatEdit(edit) {
  if (edit.branch) {
    state.conversations.unshift(edit.branch);
    state.conv = edit.branch;
  }
  if (edit.rename) edit.rename.title = edit.title;
  if (edit.remove) {
    state.conversations = state.conversations.filter((chat) => !edit.remove.has(chat));
    for (const chat of edit.remove) for (const msg of chat.msgs) nodeCache.delete(msg.id);
    if (edit.remove.has(state.conv)) state.conv = newConversation();
  }
  renderAll();
}

// Copy text only. Past controls, job IDs, pending questions and action proposals
// belong to the original conversation and must never become runnable in a copy.
function branchTurn(msg) {
  if ((msg.kind === "user" || msg.kind === "text") && typeof msg.text === "string" && !msg.review) {
    const user = msg.kind === "user";
    const turn = { role: user ? "user" : "argus", kind: msg.kind, text: msg.text, copied: true };
    if (msg.error) turn.error = true;
    else if (msg.dialogue === true) turn.dialogue = true;
    if (typeof msg.resultKey === "string") turn.resultKey = msg.resultKey;
    return turn;
  }
  if ((msg.kind !== "run" && msg.kind !== "roam") || isActiveCard(msg)) return null;
  const snap = msg.snap;
  const resultKey = snap.result?.ates_run_id || snap.evidence_key || snap.key;
  if (typeof resultKey !== "string" || !resultKey) return null;
  const status = STATUS_LABEL[snap.status] || "Outcome unknown";
  const text = msg.kind === "run" ? "Test " + snap.file + " · " + status :
    "Roam · " + status + " · " + (snap.actions_taken ?? "Unknown") + " completed actions";
  return { role: "argus", kind: "text", text, resultKey, dialogue: true };
}

function branchProblem(chat, msg) {
  if (!chat || chat !== state.conv || !chat.msgs.includes(msg) || msg.review ||
      !["user", "text"].includes(msg.kind) || typeof msg.text !== "string") {
    return "Open a saved message in the current chat to try again.";
  }
  if (chatInFlight(chat)) return "Wait for the reply, run or watch in this chat to finish first.";
  if (savedChats().length >= MAX_CONVERSATIONS) {
    return "This project has reached its limit of " + MAX_CONVERSATIONS + " saved chats. " +
      "Use Manage chats to make room before creating a branch.";
  }
  return "";
}

function prepareBranch(chat, msg, replacement = null) {
  const branch = newConversation();
  const index = chat.msgs.indexOf(msg);
  const editing = replacement !== null;
  branch.title = editing ? "Edit · " + replacement.replace(/\s+/g, " ").slice(0, 60) :
    ("Branch of " + chatName(chat)).slice(0, 120);
  for (const original of chat.msgs.slice(0, editing ? index : index + 1)) {
    const turn = branchTurn(original);
    if (turn) pushIn(branch, turn);
  }
  // Persist the edited request before asking the provider. An unsuccessful
  // save must leave both the original and the editor intact, with no call.
  if (editing) pushIn(branch, { role: "user", kind: "user", dialogue: true, text: replacement });
  return {
    branch,
    ready: (saved) => saved.includes(chat) && !branchProblem(chat, msg) && chat.msgs[index] === msg,
  };
}

function showBranchProblem(title, message) {
  const panel = workspacePanel(title);
  panel.classList.add("chat-edit");
  const status = statusLine();
  workspaceStatus(status, message, "error");
  panel.append(status, h("div", { class: "workspace-actions" },
    workspaceButton("Close", closeWorkspace), workspaceButton("Manage chats", () => openChatManager())));
}

async function branchChat(chat, msg) {
  if (state.closing || $("workspace-dialog").open || $("app").inert) return;
  const problem = branchProblem(chat, msg);
  if (problem) return showBranchProblem("Branch chat", problem);
  const edit = prepareBranch(chat, msg);
  // Until the save finishes, keep the origin selected and prevent a second
  // click from branching the wrong chat. Leave the composer draft untouched.
  $("app").inert = true;
  state.pendingActions++;
  let result;
  try { result = await flushConversations(edit); }
  finally {
    state.pendingActions--;
    $("app").inert = false;
  }
  if (!result.ok) return showBranchProblem("Branch chat", result.error);
  $("input").focus();
}

function editChatMessage(chat, msg) {
  if (state.closing || $("workspace-dialog").open || $("app").inert || msg?.kind !== "user") return;
  const problem = branchProblem(chat, msg);
  if (problem) return showBranchProblem("Edit message", problem);
  const panel = workspacePanel("Edit message");
  panel.classList.add("chat-edit", "message-editor");
  const fieldBox = field("Message", "message", msg.text, { rows: 6, autocomplete: "off" });
  const input = fieldBox.querySelector("textarea");
  const status = statusLine();
  const send = workspaceButton("Save & send", null, true, { type: "submit" });
  const form = h("form", { class: "workspace-form" },
    h("p", { class: "workspace-muted",
      text: "This starts a new chat with the messages before this one. The original chat stays unchanged." }),
    fieldBox, status, h("div", { class: "workspace-actions" },
      h("span", { class: "grow" }), workspaceButton("Cancel", closeWorkspace), send));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    // Also trim whitespace recognized by Python's str.strip() on the bridge.
    const text = input.value.replace(/^[\s\u001c-\u001f\u0085]+|[\s\u001c-\u001f\u0085]+$/g, "");
    if (!text) return workspaceStatus(status, "Enter a message before sending.", "error");
    if (text.startsWith("/")) return workspaceStatus(status,
      "Slash commands cannot be sent from the editor. Describe the task in your own words.", "error");
    const blocked = branchProblem(chat, msg);
    if (blocked) return workspaceStatus(status, blocked, "error");
    const edit = prepareBranch(chat, msg, text);
    saveChatChanges(send, status, edit, () => {
      closeWorkspace();
      sendText(text, edit.branch.msgs.at(-1));
      $("input").focus();
    });
  });
  panel.append(form);
  input.focus();
  input.setSelectionRange(input.value.length, input.value.length);
}
