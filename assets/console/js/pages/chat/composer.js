import { api } from "../../core/api.js";
import { el, svgEl } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { pathPicker } from "../../components/path-picker.js";
import { aliasInfo, pickInitialModel, savePreferredModel, availableModels } from "./helpers.js";
import { formatBytes, readAttachments } from "./attachments.js";

import { REASONING_EFFORTS } from "../../core/reasoning-effort.js";
const CWD_INPUT_DEBOUNCE_MS = 250;

function createSettingsSaver(chat) {
  let saveSeq = 0;
  let debounceTimer = null;
  let hasSettingsError = false;

  async function saveNow() {
    if (debounceTimer) {
      clearTimeout(debounceTimer);
      debounceTimer = null;
    }
    if (!chat.conversationKey || typeof api.putSessionSettings !== "function") return;
    const seq = ++saveSeq;
    try {
      await api.putSessionSettings({
        conversation_key: chat.conversationKey,
        cwd: chat.cwdValue.trim() || null,
        reasoning_effort: chat.effortValue || null,
      });
      if (!chat.isAlive?.() || seq !== saveSeq) return;
      if (hasSettingsError) {
        hasSettingsError = false;
        chat.errorArea?.replaceChildren();
      }
    } catch (err) {
      if (!chat.isAlive?.() || seq !== saveSeq) return;
      hasSettingsError = true;
      chat.errorArea?.replaceChildren(errorLine(err?.message || "Could not save session settings"));
    }
  }

  function scheduleSave() {
    if (debounceTimer) clearTimeout(debounceTimer);
    debounceTimer = setTimeout(() => {
      debounceTimer = null;
      void saveNow();
    }, CWD_INPUT_DEBOUNCE_MS);
  }

  function cancelPending() {
    if (debounceTimer) {
      clearTimeout(debounceTimer);
      debounceTimer = null;
    }
  }

  return { saveNow, scheduleSave, cancelPending };
}

function buildModelSelect(chat) {
  const { config } = chat;
  const { models, pools, all } = availableModels(config);
  const select = el("select", { class: "input chat-model-select", "aria-label": "Model" });
  if (models.length) {
    const group = el("optgroup", { label: "Aliases" });
    for (const name of models) {
      const info = aliasInfo(config, name);
      const suffix = [info.driver, info.on && info.on !== "local" ? info.on : null].filter(Boolean).join(" · ");
      group.append(el("option", { value: name }, suffix ? `${name} (${suffix})` : name));
    }
    select.append(group);
  }
  if (pools.length) {
    const group = el("optgroup", { label: "Combos" });
    for (const name of pools) {
      group.append(el("option", { value: name }, `${name} (combo)`));
    }
    select.append(group);
  }
  if (!all.length) {
    select.append(el("option", { value: "" }, "No aliases configured"));
    select.disabled = true;
  } else {
    select.value = pickInitialModel(config, chat.turns);
  }
  return select;
}

/** The Options toggle and the bar it reveals (cwd, reasoning effort); installs `chat.syncCwdControls`. */
function buildOptions(chat, settingsSaver) {
  const { config } = chat;
  const toggle = el("button", {
    type: "button", class: "btn btn-sm", "aria-expanded": "false", "aria-controls": "chat-options-bar",
  }, "Options");
  const cwdSlot = el("div", { class: "chat-cwd-slot" });
  const effortSelect = el("select", { class: "input", "aria-label": "Reasoning effort" },
    el("option", { value: "" }, "Default effort"),
    ...REASONING_EFFORTS.map((lvl) => el("option", { value: lvl }, lvl)));
  effortSelect.value = chat.effortValue || "";
  effortSelect.addEventListener("change", () => {
    chat.effortValue = effortSelect.value;
    chat.updateHeader?.();
    void settingsSaver.saveNow();
  });
  chat.syncEffortControl = () => {
    effortSelect.value = chat.effortValue || "";
  };

  const bar = el("div", { class: "chat-options", id: "chat-options-bar", hidden: true },
    el("label", { class: "field chat-opt-cwd" }, el("span", { class: "field-label" }, "Working directory (cwd)"), cwdSlot),
    el("label", { class: "field chat-opt-effort" }, el("span", { class: "field-label" }, "Reasoning effort"), effortSelect));

  toggle.addEventListener("click", () => {
    bar.hidden = !bar.hidden;
    toggle.setAttribute("aria-expanded", String(!bar.hidden));
  });

  chat.closeOptions = () => {
    bar.hidden = true;
    toggle.setAttribute("aria-expanded", "false");
  };

  chat.syncCwdControls = function() {
    const info = aliasInfo(config, chat.modelSelect.value);
    const preset = info.preset;
    const isChild = typeof info.on === "string" && info.on.startsWith("child:");
    const roots = Array.isArray(preset?.cwd_allowed_roots) ? preset.cwd_allowed_roots : [];
    const input = el("input", {
      class: "input input-mono",
      type: "text",
      value: chat.cwdValue,
      placeholder: isChild ? (roots[0] || "Child workspace path…") : (preset?.cwd || "Default working directory"),
      "aria-label": "Working directory",
    });
    input.addEventListener("input", () => {
      chat.cwdValue = input.value;
      chat.updateHeader?.();
      settingsSaver.scheduleSave();
    });
    input.addEventListener("change", () => {
      chat.cwdValue = input.value;
      chat.updateHeader?.();
      void settingsSaver.saveNow();
    });
    const chips = roots.length
      ? el("div", { class: "chips chat-root-chips" }, roots.map((root) => {
        const chip = el("button", { type: "button", class: "btn btn-sm" }, root);
        chip.addEventListener("click", () => {
          chat.cwdValue = root;
          input.value = root;
          chat.updateHeader?.();
          void settingsSaver.saveNow();
        });
        return chip;
      }))
      : null;
    const control = !isChild && info.kind === "model"
      ? pathPicker(input, { directories: true, start: preset?.cwd || "" })
      : input;
    const note = preset && preset.allow_cwd_override === false
      ? el("span", { class: "hint" }, "cwd override is disabled on this alias.")
      : null;
    cwdSlot.replaceChildren(...[control, chips, note].filter(Boolean));
  };
  return { toggle, bar };
}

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
  const { config } = chat;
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
    const info = aliasInfo(config, chat.modelSelect.value);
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
  const { config } = chat;
  chat.textarea = el("textarea", {
    class: "input chat-input",
    rows: 2,
    placeholder: "Message… (Enter to send, Shift+Enter for newline)",
    "aria-label": "Message",
  });
  const sendBtn = el("button", { type: "submit", class: "btn btn-primary chat-send-btn" }, "Send");

  chat.syncSendButton = function() {
    if (chat.forking) {
      sendBtn.textContent = "Forking…";
      sendBtn.className = "btn btn-primary chat-send-btn";
      sendBtn.disabled = true;
      return;
    }
    if (chat.isStreaming?.()) {
      const stopping = Boolean(chat.isStopping?.());
      sendBtn.textContent = stopping ? "Stopping…" : "Stop";
      sendBtn.className = "btn btn-danger chat-send-btn";
      sendBtn.disabled = stopping;
      return;
    }
    const info = aliasInfo(config, chat.modelSelect.value);
    const blockedByImage = !info.supportsImages && chat.attachments.some((item) => item.kind === "image");
    const hasContent = Boolean(chat.textarea.value.trim() || chat.attachments.length);
    sendBtn.textContent = chat.shouldForkOnSend() ? "Fork & Send" : "Send";
    sendBtn.className = "btn btn-primary chat-send-btn";
    sendBtn.disabled = Boolean(chat.deleting) || !chat.modelSelect.value || !hasContent || blockedByImage || Boolean(chat.forkBlockedReason);
  };

  chat.textarea.addEventListener("input", () => {
    chat.syncSendButton();
    if (chat.textarea.style) {
      chat.textarea.style.height = "auto";
      if (chat.textarea.scrollHeight) chat.textarea.style.height = `${Math.min(chat.textarea.scrollHeight, 220)}px`;
    }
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
  return sendBtn;
}

function wireComposerForm(chat, addFiles) {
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
    if (!chat.deleting) void chat.submitMessage();
  });
  chat.modelSelect.addEventListener("change", () => {
    savePreferredModel(chat.modelSelect.value);
    chat.syncCwdControls();
    chat.renderAttachments();
    void chat.syncHandoffBanner();
    chat.syncSendButton();
  });
}

export function mountComposer(chat) {
  const settingsSaver = createSettingsSaver(chat);
  chat.composerCleanup = () => settingsSaver.cancelPending();
  chat.modelSelect = buildModelSelect(chat);
  const options = buildOptions(chat, settingsSaver);
  const attachments = buildAttachments(chat);
  const sendBtn = buildMessageInput(chat, attachments.addFiles);

  chat.composerForm = el("form", { class: "chat-composer" },
    options.bar,
    el("div", { class: "chat-composer-box" },
      attachments.list,
      attachments.fileInput,
      chat.textarea,
      el("div", { class: "chat-composer-bar" },
        el("div", { class: "chat-composer-tools" }, attachments.button, chat.modelSelect, options.toggle),
        sendBtn)));
  wireComposerForm(chat, attachments.addFiles);
}
