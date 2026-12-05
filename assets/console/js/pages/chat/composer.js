import { api } from "../../core/api.js";
import { el, svgEl } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { mountSelectionRow } from "./composer-row.js";
import { selectionInfo, savePreferredModel } from "./helpers.js";
import { formatBytes, readAttachments } from "./attachments.js";
import { settingsPatch, validateSelection } from "./selection/selection-model.js";

function attachmentChip(chat, item, idx) {
  const remove = el("button", {
    type: "button", class: "chat-attach-remove", "aria-label": `Remove ${item.name}`,
  }, "×");
  remove.addEventListener("click", () => {
    chat.attachments.splice(idx, 1);
    chat.renderAttachments();
    chat.syncSendButton();
  });
  return el("span", { class: "chip chat-attach-chip" },
    item.kind === "image" ? el("img", { class: "chat-attach-thumb", src: item.dataUrl, alt: "" }) : null,
    el("span", {}, item.name),
    el("span", { class: "mono small muted" }, formatBytes(item.size)),
    remove);
}

/** The attach button, the file input, the attachment list; installs `chat.renderAttachments` and returns `addFiles` for paste / drop. */
function buildAttachments(chat) {
  const list = el("div", { class: "chat-attachments", hidden: true });
  const fileInput = el("input", { type: "file", multiple: true, hidden: true, "aria-label": "Attach files" });
  const button = el("button", { type: "button", class: "btn btn-sm chat-attach-btn", "aria-label": "Attach files", title: "Attach files" },
    svgEl("svg", { width: 14, height: 14, viewBox: "0 0 16 16", "aria-hidden": "true", stroke: "currentColor", "stroke-width": 1.8, "stroke-linecap": "round", fill: "none" },
      svgEl("path", { d: "M8 3V13" }),
      svgEl("path", { d: "M3 8H13" })));
  button.addEventListener("click", () => fileInput.click());

  chat.renderAttachments = function() {
    list.hidden = chat.attachments.length === 0;
    if (!chat.attachments.length) {
      list.replaceChildren();
      return;
    }
    const info = selectionInfo(chat);
    const hasUnsupportedImage = !info.supportsImages && chat.attachments.some((item) => item.kind === "image");
    const chips = chat.attachments.map((item, idx) => attachmentChip(chat, item, idx));
    const warn = hasUnsupportedImage
      ? el("p", { class: "error small" }, `${info.driver} does not support image attachments. Switch model or remove images.`)
      : null;
    list.replaceChildren(...[el("div", { class: "chips" }, chips), warn].filter(Boolean));
  };

  async function addFiles(fileList) {
    chat.errorArea.replaceChildren();
    await readAttachments(fileList, () => chat.attachments, (message) => chat.errorArea.replaceChildren(errorLine(message)));
    chat.renderAttachments();
    chat.syncSendButton();
  }

  fileInput.addEventListener("change", async () => {
    if (fileInput.files?.length) await addFiles(fileInput.files);
    fileInput.value = "";
  });
  return { list, fileInput, button, addFiles };
}

/** The message box and Send / Stop button; installs `chat.textarea` and `chat.syncSendButton`. */
function buildMessageInput(chat, addFiles) {
  chat.textarea = el("textarea", {
    class: "input chat-input",
    rows: 2,
    placeholder: "Message…",
    title: "Enter to send, Shift+Enter for a new line",
    "aria-label": "Message",
  });
  // The box grows with its text up to 40% of the window, then scrolls; an empty box returns to its CSS height.
  chat.fitTextarea = () => {
    const { style } = chat.textarea;
    if (!style) return;
    style.height = "";
    if (!chat.textarea.value) return;
    style.height = "auto";
    const limit = Math.round((globalThis.innerHeight || 800) * 0.4);
    if (chat.textarea.scrollHeight) style.height = `${Math.min(chat.textarea.scrollHeight, limit)}px`;
  };
  const sendBtn = el("button", { type: "submit", class: "btn btn-primary chat-send-btn" }, "↑");

  // Why Send is blocked: a small tab on the box's top edge, so the box keeps its height.
  const reasonLine = el("p", { class: "chat-composer-tab", role: "status", hidden: true });

  chat.syncSendButton = function() {
    for (const action of chat.messagesEl?.querySelectorAll(".chat-rewind-action") ?? []) {
      action.hidden = chat.isStreaming();
    }
    const reason = validateSelection(chat.selection, chat.catalog)[0] ?? "";
    reasonLine.textContent = reason;
    // An open picker is where the reason gets fixed, so the tab steps aside meanwhile.
    reasonLine.hidden = Boolean(chat.loadingSelection || !reason || chat.selectionPopupOpen);
    reasonLine.title = reason;
    const action = chat.isStreaming?.() ? (chat.isStopping?.() ? "Stopping" : "Stop")
      : chat.shouldForkOnSend?.() ? "Fork & send" : "Send";
    sendBtn.setAttribute("aria-label", action);
    sendBtn.setAttribute("title", action);
    if (chat.forking) {
      sendBtn.textContent = "↑";
      sendBtn.className = "btn btn-primary chat-send-btn";
      sendBtn.disabled = true;
      return;
    }
    if (chat.isStreaming?.()) {
      const stopping = Boolean(chat.isStopping?.());
      sendBtn.textContent = "■";
      sendBtn.className = "btn btn-danger chat-send-btn";
      sendBtn.disabled = stopping;
      return;
    }
    const info = selectionInfo(chat);
    const blockedByImage = !info.supportsImages && chat.attachments.some((item) => item.kind === "image");
    const hasContent = Boolean(chat.textarea.value.trim() || chat.attachments.length);
    sendBtn.textContent = "↑";
    sendBtn.className = "btn btn-primary chat-send-btn";
    sendBtn.disabled = Boolean(chat.deleting || chat.loadingSelection) || !chat.requestModel() || Boolean(reason) || !hasContent || blockedByImage || chat.forkBlockedReason != null;
  };

  chat.textarea.addEventListener("input", () => {
    chat.syncSendButton();
    chat.fitTextarea();
  });

  chat.textarea.addEventListener("paste", (event) => {
    const files = event.clipboardData?.files;
    if (files && files.length) {
      event.preventDefault();
      void addFiles(files);
    }
  });

  chat.textarea.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing && event.keyCode !== 229) {
      event.preventDefault();
      if (!chat.isStreaming?.() && !sendBtn.disabled) void chat.submitMessage();
    }
  });
  return { sendBtn, reasonLine };
}

function wireComposerForm(chat, addFiles, sendBtn) {
  chat.composerForm.addEventListener("dragover", (event) => { event.preventDefault(); });
  chat.composerForm.addEventListener("drop", (event) => {
    event.preventDefault();
    if (event.dataTransfer?.files?.length) void addFiles(event.dataTransfer.files);
  });
  chat.composerForm.addEventListener("submit", (event) => {
    event.preventDefault();
    if (chat.isStreaming?.()) {
      if (!chat.isStopping?.() && !chat.forking) void chat.stopStream?.();
      return;
    }
    if (!sendBtn.disabled) void chat.submitMessage();
  });
}

export function mountComposer(chat) {
  let pendingSave = Promise.resolve();
  let saveRevision = 0;
  let settingsSaveError = null;
  let savedSettings;
  chat.resetSettingsBaseline = (selection = chat.selection) => { savedSettings = settingsPatch(selection); };
  function applySelection(selection, onlyField = null) {
    const fields = settingsPatch(selection);
    const current = settingsPatch(chat.selection);
    // The connection is not saved with the settings here: the server stores the one each turn asks for, so a reopened
    // conversation resumes on what it ran with. It is compared apart.
    if (!onlyField && selection.alias === chat.selection.alias && selection.connection === chat.selection.connection
      && Object.keys(fields).every((key) => fields[key] === current[key])) return;
    const key = chat.conversationKey;
    const baseline = savedSettings ??= current;
    chat.selection = selection;
    if (key) savePreferredModel(selection.mode === "alias" ? selection.alias : selection.model);
    chat.syncSelectionRow();
    chat.updateHeader();
    chat.renderAttachments();
    void chat.syncHandoffBanner();
    chat.syncSendButton();

    if (!key) return;
    const revision = ++saveRevision;
    const save = pendingSave.then(async () => {
      try {
        const changes = Object.fromEntries(Object.entries(fields).filter(([field, value]) => (!onlyField || field === onlyField) && baseline[field] !== value));
        if (!Object.keys(changes).length) return true;
        await api.putSessionSettings({ conversation_key: key, ...changes });
        Object.assign(baseline, changes);
        if (settingsSaveError && chat.isAlive() && chat.conversationKey === key && revision === saveRevision) {
          settingsSaveError.remove();
          settingsSaveError = null;
        }
        return true;
      } catch (err) {
        if (onlyField) {
          if (chat.isAlive() && chat.conversationKey === key && revision === saveRevision) {
            chat.selection = { ...chat.selection, [onlyField]: baseline[onlyField] };
            chat.syncSelectionRow();
          }
          throw err;
        }
        if (!chat.isAlive() || chat.conversationKey !== key || revision !== saveRevision) return;
        settingsSaveError?.remove();
        settingsSaveError = errorLine(err.message);
        chat.errorArea.append(settingsSaveError);
        return false;
      }
    });
    pendingSave = save.catch(() => {});
    return save;
  }
  chat.moveToProject = (project) => applySelection({ ...chat.selection, project }, "project");
  const attachments = buildAttachments(chat);
  const { sendBtn, reasonLine } = buildMessageInput(chat, attachments.addFiles);
  const { top, row } = mountSelectionRow(chat, (selection) => applySelection(selection), {
    attach: attachments.button, send: sendBtn,
    onPopup: (open) => {
      chat.selectionPopupOpen = open;
      chat.syncSendButton();
    },
  });

  chat.composerForm = el("form", { class: "chat-composer" },
    el("div", { class: "chat-composer-box" },
      reasonLine,
      attachments.list,
      attachments.fileInput,
      top,
      chat.textarea,
      row));
  wireComposerForm(chat, attachments.addFiles, sendBtn);
}
