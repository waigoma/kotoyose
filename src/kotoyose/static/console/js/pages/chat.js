// Chat: lightweight multi-turn runner with streaming Markdown, live tool timeline,
// inline tool approvals, cwd/effort options, attachments, and cross-model fork.

import { api } from "../api.js";
import { dot, el, errorLine, rowMeta, svgEl } from "../dom.js";
import { count, durationLabel, timeLabel, tokenPair } from "../format.js";
import { renderMarkdown } from "../markdown.js";
import { pathPicker } from "../path-picker.js";

const SESSION_LIMIT = 50;
const SEARCH_DEBOUNCE_MS = 200;
const MAX_IMAGE_BYTES = 20 * 1024 * 1024;
const MAX_TEXT_FILE_BYTES = 256 * 1024;
const MAX_TOTAL_TEXT_BYTES = 512 * 1024;
const IMAGE_MIMES = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);
const IMAGE_UNSUPPORTED_DRIVERS = new Set(["cli.acp", "cli.print", "openai.chat"]);
const STORAGE_MODEL_KEY = "kotoyose.chat.model";

let sidebarQuery = "";
let cachedSessions = [];
let cachedSessionsTotal = 0;
let cachedSidebarQuery = "";
let cachedSidebarScrollTop = 0;

function enc(value) {
  return encodeURIComponent(value);
}

function newConversationKey() {
  const raw = globalThis.crypto?.randomUUID
    ? globalThis.crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  return `chat:${raw}`;
}

function parseRoute(rest) {
  if (!rest || rest.length === 0) return { conversationKey: null, provider: null, runtimeSessionId: null };
  return {
    conversationKey: rest[0] || null,
    provider: rest[1] && rest[1] !== "~" ? rest[1] : null,
    runtimeSessionId: rest[2] && rest[2] !== "~" ? rest[2] : null,
  };
}

function chatHref(session) {
  const key = enc(session.conversation_key || "");
  if (!session.provider && !session.runtime_session_id) return `#/chat/${key}`;
  return `#/chat/${key}/${enc(session.provider || "~")}/${enc(session.runtime_session_id || "~")}`;
}

function executionsHref(conversationKey, provider, runtimeSessionId) {
  const key = enc(conversationKey || "");
  if (!provider && !runtimeSessionId) return `#/executions/session/${key}`;
  return `#/executions/session/${key}/${enc(provider || "~")}/${enc(runtimeSessionId || "~")}`;
}

function aliasInfo(config, name) {
  if (!config || !name) return { kind: "unknown", driver: null, on: "local", supportsImages: true, preset: null };
  if (config.pools && config.pools[name]) {
    return { kind: "pool", driver: "pool", on: "combo", supportsImages: true, preset: config.pools[name] };
  }
  const preset = config.models && config.models[name];
  if (!preset) return { kind: "unknown", driver: null, on: "local", supportsImages: true, preset: null };
  const route = preset.route && config.routes ? config.routes[preset.route] : null;
  const driver = route?.driver || preset.provider || null;
  const on = preset.on || "local";
  return {
    kind: "model",
    driver,
    on,
    supportsImages: !IMAGE_UNSUPPORTED_DRIVERS.has(driver),
    preset,
  };
}

function availableModels(config) {
  const models = Object.keys(config?.models || {}).sort();
  const pools = Object.keys(config?.pools || {}).sort();
  return { models, pools, all: [...models, ...pools] };
}

function pickInitialModel(config, turns = []) {
  const { all } = availableModels(config);
  const lastModel = [...turns].reverse().find((t) => t.model && all.includes(t.model))?.model;
  if (lastModel) return lastModel;
  try {
    const saved = globalThis.sessionStorage?.getItem(STORAGE_MODEL_KEY);
    if (saved && all.includes(saved)) return saved;
  } catch {
    // Ignore storage errors.
  }
  return all[0] || "";
}

function savePreferredModel(name) {
  try {
    if (name) globalThis.sessionStorage?.setItem(STORAGE_MODEL_KEY, name);
  } catch {
    // Ignore storage errors.
  }
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

function readAsDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ""));
    reader.onerror = () => reject(new Error(`Could not read ${file.name}`));
    reader.readAsDataURL(file);
  });
}

function readAsText(file) {
  if (typeof file.text === "function") return file.text();
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ""));
    reader.onerror = () => reject(new Error(`Could not read ${file.name}`));
    reader.readAsText(file);
  });
}

function looksBinary(text) {
  return text.includes("\u0000");
}

function composeOutgoingContent(rawText, attachments) {
  const textAttachments = attachments.filter((item) => item.kind === "text");
  const imageAttachments = attachments.filter((item) => item.kind === "image");
  const prefix = textAttachments
    .map((item) => `<attached_file name="${item.name.replaceAll('"', "'")}">\n${item.text}\n</attached_file>`)
    .join("\n\n");
  const fullText = prefix ? (rawText ? `${prefix}\n\n${rawText}` : prefix) : rawText;
  if (!imageAttachments.length) return fullText;
  const parts = [];
  if (fullText) parts.push({ type: "text", text: fullText });
  for (const img of imageAttachments) {
    parts.push({ type: "image_url", image_url: { url: img.dataUrl } });
  }
  return parts;
}

function buildToolTimeline() {
  const items = new Map();
  const list = el("ul", { class: "chat-activity-list" });
  const summary = el("summary", { class: "chat-activity-summary" }, "Activity");
  const details = el("details", { class: "chat-activity", hidden: true }, summary, list);

  function render() {
    const all = [...items.values()];
    details.hidden = all.length === 0;
    if (!all.length) return;
    const active = all.filter((entry) => entry.status === "in_progress" || entry.status === "pending").length;
    const failed = all.filter((entry) => entry.status === "failed").length;
    const label = active > 0
      ? `Activity · ${active} running (${all.length} total)`
      : failed > 0
        ? `Activity · ${all.length} events (${failed} failed)`
        : `Activity · ${all.length} ${all.length === 1 ? "event" : "events"}`;
    summary.textContent = label;
    list.replaceChildren(...all.map((entry) => {
      const tone = entry.status === "failed"
        ? "negative"
        : entry.status === "completed"
          ? "positive"
          : "warning";
      return el("li", { class: "chat-activity-item" },
        dot(tone),
        entry.toolKind ? el("span", { class: "place-tag" }, entry.toolKind) : null,
        el("span", { class: "chat-activity-title" }, entry.title || entry.kind || "event"),
        entry.status ? el("span", { class: "mono small muted" }, entry.status) : null,
        entry.detail ? el("span", { class: "small muted" }, entry.detail) : null);
    }));
  }

  return {
    node: details,
    open(isOpen = true) { details.open = isOpen; },
    addEvent(ev) {
      const id = ev.tool_call_id || ev.call_id || ev.request_id || `ev-${items.size + 1}`;
      const prev = items.get(id) || {};
      items.set(id, {
        kind: ev.kind || prev.kind,
        toolKind: ev.tool_kind || ev.tool_name || prev.toolKind,
        title: ev.title || ev.summary || prev.title || ev.kind,
        status: ev.status || prev.status || (ev.kind === "tool_call" ? "in_progress" : null),
        detail: ev.kind === "tool_call_update" && ev.summary && ev.summary !== ev.status ? ev.summary : prev.detail,
      });
      render();
    },
    setHistorical(events) {
      items.clear();
      for (const ev of events || []) {
        const key = ev.payload?.tool_call_id || ev.payload?.tool_use_id || `hist-${ev.seq ?? items.size}`;
        const prev = items.get(key) || {};
        items.set(key, {
          kind: ev.kind || prev.kind,
          toolKind: ev.tool_name || prev.toolKind,
          title: ev.summary || ev.tool_name || ev.kind || prev.title,
          status: ev.kind === "tool_result" ? (ev.payload?.is_error ? "failed" : "completed") : (prev.status || null),
          detail: null,
        });
      }
      render();
    },
    count: () => items.size,
  };
}

function buildApprovalCard(ev, onDecide) {
  const status = el("span", { class: "small muted", "aria-live": "polite" }, "Waiting for decision");
  const allowBtn = el("button", { type: "button", class: "btn btn-sm btn-primary" }, "Allow once");
  const rejectBtn = el("button", { type: "button", class: "btn btn-sm btn-quiet-danger" }, "Reject once");

  async function decide(decision) {
    allowBtn.disabled = true;
    rejectBtn.disabled = true;
    status.className = "small muted";
    status.textContent = "Submitting…";
    try {
      await onDecide(ev.request_id, decision);
      card.classList.add(decision === "allow_once" ? "is-allowed" : "is-rejected");
      status.textContent = decision === "allow_once" ? "Allowed" : "Rejected";
      actions.replaceChildren(status);
    } catch (err) {
      allowBtn.disabled = false;
      rejectBtn.disabled = false;
      status.className = "error";
      status.textContent = err.message || "Could not submit approval";
    }
  }

  allowBtn.addEventListener("click", () => decide("allow_once"));
  rejectBtn.addEventListener("click", () => decide("reject_once"));

  const actions = el("div", { class: "chat-approval-actions" }, allowBtn, rejectBtn, status);
  const card = el("div", { class: "chat-approval", role: "region", "aria-label": "Tool approval request" },
    el("div", { class: "chat-approval-head" },
      el("span", { class: "chip chip-state" }, dot("warning"), "Approval required"),
      ev.tool_kind ? el("span", { class: "place-tag" }, ev.tool_kind) : null),
    el("p", { class: "chat-approval-title mono" }, ev.title || ev.tool_call_id || "Tool call"),
    actions);
  return card;
}

function renderHistoricalTurn(turn) {
  const nodes = [];
  if (turn.prompt) {
    nodes.push(el("article", { class: "chat-msg chat-msg--user" },
      el("div", { class: "chat-msg-bubble" },
        el("div", { class: "chat-msg-text" }, turn.prompt))));
  }
  const timeline = buildToolTimeline();
  let loadedEvents = false;
  let eventsBtn = null;
  if (turn.id && typeof api.interactionEvents === "function") {
    eventsBtn = el("button", { type: "button", class: "btn btn-sm chat-events-toggle" }, "Activity");
    eventsBtn.addEventListener("click", async () => {
      if (loadedEvents) {
        timeline.node.hidden = !timeline.node.hidden;
        if (!timeline.node.hidden) timeline.open(true);
        return;
      }
      eventsBtn.disabled = true;
      eventsBtn.textContent = "Loading…";
      try {
        const res = await api.interactionEvents(turn.id);
        loadedEvents = true;
        const list = (res && res.items) || [];
        if (list.length) {
          timeline.setHistorical(list);
          timeline.open(true);
          eventsBtn.textContent = `Activity (${list.length})`;
        } else {
          eventsBtn.textContent = "No activity";
          return;
        }
      } catch {
        eventsBtn.textContent = "Activity unavailable";
        return;
      } finally {
        eventsBtn.disabled = false;
      }
    });
  }

  const metaParts = [
    turn.model || null,
    turn.tokens_in != null || turn.tokens_out != null ? el("span", { class: "mono" }, tokenPair(turn.tokens_in, turn.tokens_out)) : null,
    turn.latency_ms != null ? el("span", { class: "mono" }, durationLabel(turn.latency_ms)) : null,
    turn.received_at ? el("span", { class: "mono" }, timeLabel(turn.received_at)) : null,
  ];
  const body = turn.status === "failed" && !turn.response
    ? errorLine(turn.error_message || "Turn failed")
    : renderMarkdown(turn.response || "");

  nodes.push(el("article", { class: "chat-msg chat-msg--assistant" },
    timeline.node,
    el("div", { class: "chat-msg-bubble" },
      body,
      turn.status === "failed" && turn.response ? errorLine(turn.error_message || "Turn failed") : null),
    el("div", { class: "chat-msg-meta" }, rowMeta(metaParts), eventsBtn)));
  return nodes;
}

export async function renderChat(main, { config, rest }) {
  main.classList.add("main--wide", "main--chat");
  const initialRoute = parseRoute(rest);

  let disposed = false;
  let activeAbort = null;
  let searchTimer = null;
  let sidebarFetchSeq = 0;

  let conversationKey = initialRoute.conversationKey;
  let sourceProvider = initialRoute.provider;
  let sourceRuntimeSessionId = initialRoute.runtimeSessionId;
  let sessionTitle = null;
  let sessionCustomTitle = null;
  let turns = [];
  let sessionLastModel = null;
  let sessions = [];
  let sessionsTotal = 0;
  let loadingMore = false;
  let streaming = false;
  let attachments = [];
  let cwdValue = "";
  let effortValue = "";

  const isAlive = () => !disposed && main.isConnected;
  const { models, pools, all: allModels } = availableModels(config);

  // ── Left sidebar: sessions list ───────────────────────────────────────
  const newChatBtn = el("button", { type: "button", class: "btn btn-sm btn-primary" }, "+ New chat");
  const searchInput = el("input", {
    class: "input",
    type: "search",
    value: sidebarQuery,
    placeholder: "Search chats…",
    "aria-label": "Search chats",
  });
  const listWrap = el("div", { class: "chat-sidebar-list" });
  const listFooter = el("div", { class: "chat-sidebar-foot", hidden: true });

  listWrap.addEventListener("scroll", () => { cachedSidebarScrollTop = listWrap.scrollTop; });

  function renderSessionList() {
    const scrollTop = listWrap.scrollTop;
    listFooter.replaceChildren();
    listFooter.hidden = true;
    if (!sessions.length) {
      listWrap.replaceChildren(el("p", { class: "muted small chat-sidebar-empty" },
        sidebarQuery.trim() ? `No matches for "${sidebarQuery.trim()}".` : "No conversations yet."));
      return;
    }
    listWrap.replaceChildren(...sessions.map((item) => {
      const selected = Boolean(conversationKey && item.conversation_key === conversationKey
        && (!sourceRuntimeSessionId || item.runtime_session_id === sourceRuntimeSessionId));
      const link = el("a", {
        class: "chat-session-item",
        href: chatHref(item),
        "aria-current": selected ? "true" : null,
      },
      el("div", { class: "chat-session-head" },
        item.is_active ? dot("positive") : null,
        el("span", { class: item.title ? "chat-session-title" : "chat-session-title mono" },
          item.title || item.conversation_key || "—")),
      el("div", { class: "chat-session-meta small muted" },
        item.model || "—",
        item.last_seen_at ? ` · ${timeLabel(item.last_seen_at)}` : ""));
      link.addEventListener("click", () => { cachedSidebarScrollTop = listWrap.scrollTop; });
      return link;
    }));
    if (sessions.length < sessionsTotal) {
      const btn = el("button", { type: "button", class: "btn btn-sm", disabled: loadingMore },
        loadingMore ? "Loading…" : `Load more (${count(sessionsTotal - sessions.length)})`);
      btn.addEventListener("click", () => loadSessions({ append: true }));
      listFooter.append(btn);
      listFooter.hidden = false;
    }
    listWrap.scrollTop = scrollTop;
  }

  async function loadSessions({ append = false } = {}) {
    const seq = ++sidebarFetchSeq;
    if (append) {
      loadingMore = true;
      renderSessionList();
    }
    try {
      const res = await api.sessions(append ? SESSION_LIMIT : Math.max(SESSION_LIMIT, cachedSessions.length), append ? sessions.length : 0, { q: sidebarQuery });
      if (!isAlive() || seq !== sidebarFetchSeq) return;
      const items = (res && res.items) || [];
      sessions = append ? [...sessions, ...items] : items;
      sessionsTotal = typeof res?.total === "number" ? res.total : sessions.length;
      cachedSessions = sessions;
      cachedSessionsTotal = sessionsTotal;
      cachedSidebarQuery = sidebarQuery;
    } catch {
      // Keep existing list on transient error.
    } finally {
      if (isAlive() && seq === sidebarFetchSeq) {
        loadingMore = false;
        renderSessionList();
      }
    }
  }

  searchInput.addEventListener("input", () => {
    sidebarQuery = searchInput.value;
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => loadSessions({ append: false }), SEARCH_DEBOUNCE_MS);
  });

  newChatBtn.addEventListener("click", () => {
    if (activeAbort) activeAbort.abort();
    if (location.hash === "#/chat") {
      resetToNewChat();
    } else {
      location.hash = "#/chat";
    }
  });

  const sidebar = el("aside", { class: "card chat-sidebar", "aria-label": "Conversations" },
    el("div", { class: "card-head chat-sidebar-head" },
      el("h2", { class: "card-title" }, "Chats"),
      newChatBtn),
    el("div", { class: "chat-sidebar-search" }, searchInput),
    listWrap,
    listFooter);

  // ── Right pane: header, options, messages, composer ───────────────────
  const titleNode = el("h1", { class: "chat-title" }, "New chat");
  const titleWrap = el("div", { class: "chat-title-wrap" }, titleNode);
  const renameBtn = el("button", { type: "button", class: "btn btn-sm", hidden: true }, "Rename");
  const execLink = el("a", { class: "btn btn-sm", hidden: true, href: "#/executions" }, "Executions");

  const modelSelect = el("select", { class: "input chat-model-select", "aria-label": "Model" });
  if (models.length) {
    const group = el("optgroup", { label: "Aliases" });
    for (const name of models) {
      const info = aliasInfo(config, name);
      const suffix = [info.driver, info.on && info.on !== "local" ? info.on : null].filter(Boolean).join(" · ");
      group.append(el("option", { value: name }, suffix ? `${name} (${suffix})` : name));
    }
    modelSelect.append(group);
  }
  if (pools.length) {
    const group = el("optgroup", { label: "Combos" });
    for (const name of pools) {
      group.append(el("option", { value: name }, `${name} (combo)`));
    }
    modelSelect.append(group);
  }
  if (!allModels.length) {
    modelSelect.append(el("option", { value: "" }, "No aliases configured"));
    modelSelect.disabled = true;
  } else {
    modelSelect.value = pickInitialModel(config, turns);
  }

  const optionsToggle = el("button", {
    type: "button", class: "btn btn-sm", "aria-expanded": "false", "aria-controls": "chat-options-bar",
  }, "Options");

  // Options bar (cwd, reasoning_effort, fork status)
  const cwdSlot = el("div", { class: "chat-cwd-slot" });
  const effortSelect = el("select", { class: "input", "aria-label": "Reasoning effort" },
    el("option", { value: "" }, "Default effort"),
    ...["low", "medium", "high", "xhigh", "max"].map((lvl) => el("option", { value: lvl }, lvl)));
  effortSelect.addEventListener("change", () => { effortValue = effortSelect.value; });

  const optionsBar = el("div", { class: "chat-options", id: "chat-options-bar", hidden: true },
    el("label", { class: "field chat-opt-cwd" }, el("span", { class: "field-label" }, "Working directory (cwd)"), cwdSlot),
    el("label", { class: "field chat-opt-effort" }, el("span", { class: "field-label" }, "Reasoning effort"), effortSelect));

  optionsToggle.addEventListener("click", () => {
    optionsBar.hidden = !optionsBar.hidden;
    optionsToggle.setAttribute("aria-expanded", String(!optionsBar.hidden));
  });

  function syncCwdControls() {
    const info = aliasInfo(config, modelSelect.value);
    const preset = info.preset;
    const isChild = typeof info.on === "string" && info.on.startsWith("child:");
    const roots = Array.isArray(preset?.cwd_allowed_roots) ? preset.cwd_allowed_roots : [];
    const input = el("input", {
      class: "input input-mono",
      type: "text",
      value: cwdValue,
      placeholder: isChild ? (roots[0] || "Child workspace path…") : (preset?.cwd || "Default working directory"),
      "aria-label": "Working directory",
    });
    input.addEventListener("input", () => { cwdValue = input.value; });
    const chips = roots.length
      ? el("div", { class: "chips chat-root-chips" }, roots.map((root) => {
          const chip = el("button", { type: "button", class: "btn btn-sm" }, root);
          chip.addEventListener("click", () => {
            cwdValue = root;
            input.value = root;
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
  }

  // Fork / Handoff banner
  const handoffBanner = el("div", { class: "chat-handoff-banner", hidden: true, "aria-live": "polite" });
  let forkBlockedReason = null;
  let handoffRevision = 0;

  function shouldForkOnSend() {
    if (!conversationKey || !turns.length) return false;
    if (conversationKey.startsWith("import:")) return true;
    return Boolean(sessionLastModel && modelSelect.value && sessionLastModel !== modelSelect.value);
  }

  async function syncHandoffBanner() {
    const rev = ++handoffRevision;
    forkBlockedReason = null;
    if (!shouldForkOnSend()) {
      handoffBanner.hidden = true;
      handoffBanner.replaceChildren();
      syncSendButton();
      return;
    }
    const isImport = conversationKey.startsWith("import:");
    const summary = el("span", { class: "small" }, isImport
      ? `Imported conversation — sending will fork context onto ${modelSelect.value}.`
      : `Model switched (${sessionLastModel} → ${modelSelect.value}) — sending will fork context into a new conversation.`);
    const detail = el("span", { class: "small muted mono" }, "Checking handoff…");
    handoffBanner.replaceChildren(summary, detail);
    handoffBanner.hidden = false;
    if (typeof api.handoffPreview !== "function") return;
    try {
      const preview = await api.handoffPreview({
        source_conversation_key: conversationKey,
        source_provider: sourceProvider,
        source_runtime_session_id: sourceRuntimeSessionId,
        model: modelSelect.value,
      });
      if (!isAlive() || rev !== handoffRevision) return;
      if (preview.policy_blocked_reason) {
        forkBlockedReason = preview.policy_blocked_reason;
        detail.replaceChildren(errorLine(preview.policy_blocked_reason));
      } else {
        detail.textContent = `${preview.handoff_turns_included}/${preview.handoff_turns_total} turns · ${formatBytes(preview.preview_bytes)}${preview.handoff_truncated ? " · truncated" : ""}`;
      }
      syncSendButton();
    } catch {
      if (isAlive() && rev === handoffRevision) detail.textContent = "";
    }
  }

  function updateHeader() {
    titleNode.textContent = sessionTitle || (conversationKey ? conversationKey : "New chat");
    titleNode.className = sessionTitle || !conversationKey ? "chat-title" : "chat-title mono";
    renameBtn.hidden = !conversationKey;
    execLink.hidden = !conversationKey;
    if (conversationKey) {
      execLink.setAttribute("href", executionsHref(conversationKey, sourceProvider, sourceRuntimeSessionId));
    }
  }

  renameBtn.addEventListener("click", () => {
    if (!conversationKey) return;
    const input = el("input", {
      type: "text", class: "input", maxlength: 160, "aria-label": "Chat title",
      value: sessionCustomTitle || sessionTitle || "",
    });
    const save = el("button", { type: "submit", class: "btn btn-sm btn-primary" }, "Save");
    const cancel = el("button", { type: "button", class: "btn btn-sm" }, "Cancel");
    const form = el("form", { class: "chat-rename-form" }, input, save, cancel);
    const restore = () => { titleWrap.replaceChildren(titleNode); };
    cancel.addEventListener("click", restore);
    form.addEventListener("submit", async (event) => {
      event.preventDefault();
      save.disabled = cancel.disabled = input.disabled = true;
      try {
        const nextTitle = input.value.trim() || null;
        const saved = await api.setSessionTitle(conversationKey, nextTitle);
        if (!isAlive()) return;
        sessionCustomTitle = saved.title;
        sessionTitle = saved.title || conversationKey;
        updateHeader();
        restore();
        void loadSessions();
      } catch (err) {
        if (isAlive()) errorArea.replaceChildren(errorLine(err.message));
        save.disabled = cancel.disabled = input.disabled = false;
      }
    });
    titleWrap.replaceChildren(form);
    input.focus();
  });

  // Messages area
  const errorArea = el("div", { class: "chat-error-area" });
  const messagesEl = el("div", { class: "chat-messages", role: "log", "aria-live": "off" });

  function isNearBottom() {
    if (typeof messagesEl.scrollHeight !== "number") return true;
    return messagesEl.scrollHeight - messagesEl.scrollTop - messagesEl.clientHeight < 96;
  }

  function scrollToBottom(force = false) {
    if (force || isNearBottom()) {
      messagesEl.scrollTop = messagesEl.scrollHeight || 0;
    }
  }

  function renderWelcome() {
    messagesEl.replaceChildren(el("div", { class: "chat-empty" },
      el("h2", { class: "chat-empty-title" }, "Start a conversation"),
      el("p", { class: "muted" }, "Choose an alias or combo below, set an optional working directory in Options, and send a message.")));
  }

  function renderTurns() {
    if (!turns.length) {
      renderWelcome();
      return;
    }
    messagesEl.replaceChildren(...turns.flatMap((turn) => renderHistoricalTurn(turn)));
    scrollToBottom(true);
  }

  // Attachments & Composer
  const attachListEl = el("div", { class: "chat-attachments", hidden: true });
  const fileInput = el("input", { type: "file", multiple: true, hidden: true, "aria-label": "Attach files" });
  const attachBtn = el("button", { type: "button", class: "btn btn-sm chat-attach-btn", "aria-label": "Attach files", title: "Attach files" },
    svgEl("svg", { width: 14, height: 14, viewBox: "0 0 16 16", "aria-hidden": "true", stroke: "currentColor", "stroke-width": 1.8, "stroke-linecap": "round", fill: "none" },
      svgEl("path", { d: "M8 3V13" }),
      svgEl("path", { d: "M3 8H13" })));
  attachBtn.addEventListener("click", () => fileInput.click());

  function renderAttachments() {
    attachListEl.hidden = attachments.length === 0;
    if (!attachments.length) {
      attachListEl.replaceChildren();
      return;
    }
    const info = aliasInfo(config, modelSelect.value);
    const hasUnsupportedImage = !info.supportsImages && attachments.some((item) => item.kind === "image");
    const chips = attachments.map((item, idx) => {
      const remove = el("button", {
        type: "button", class: "chat-attach-remove", "aria-label": `Remove ${item.name}`,
      }, "×");
      remove.addEventListener("click", () => {
        attachments.splice(idx, 1);
        renderAttachments();
        syncSendButton();
      });
      return el("span", { class: "chip chat-attach-chip" },
        item.kind === "image" ? el("img", { class: "chat-attach-thumb", src: item.dataUrl, alt: "" }) : null,
        el("span", {}, item.name),
        el("span", { class: "mono small muted" }, formatBytes(item.size)),
        remove);
    });
    const warn = hasUnsupportedImage
      ? el("p", { class: "error small" }, `${info.driver} does not support image attachments. Switch model or remove images.`)
      : null;
    attachListEl.replaceChildren(...[el("div", { class: "chips" }, chips), warn].filter(Boolean));
  }

  async function addFiles(fileList) {
    errorArea.replaceChildren();
    let totalTextBytes = attachments
      .filter((item) => item.kind === "text")
      .reduce((sum, item) => sum + item.size, 0);
    for (const file of Array.from(fileList || [])) {
      if (IMAGE_MIMES.has(file.type)) {
        if (file.size > MAX_IMAGE_BYTES) {
          errorArea.replaceChildren(errorLine(`${file.name} exceeds the 20 MiB image limit.`));
          continue;
        }
        const dataUrl = await readAsDataUrl(file);
        attachments.push({ kind: "image", name: file.name, size: file.size, mime: file.type, dataUrl });
      } else {
        if (file.size > MAX_TEXT_FILE_BYTES) {
          errorArea.replaceChildren(errorLine(`${file.name} exceeds the 256 KiB text attachment limit.`));
          continue;
        }
        if (totalTextBytes + file.size > MAX_TOTAL_TEXT_BYTES) {
          errorArea.replaceChildren(errorLine("Total text attachments exceed 512 KiB."));
          continue;
        }
        const text = await readAsText(file);
        if (looksBinary(text)) {
          errorArea.replaceChildren(errorLine(`${file.name} appears to be binary (only PNG/JPEG/GIF/WebP images and text files are supported).`));
          continue;
        }
        totalTextBytes += file.size;
        attachments.push({ kind: "text", name: file.name, size: file.size, text });
      }
    }
    renderAttachments();
    syncSendButton();
  }

  fileInput.addEventListener("change", async () => {
    if (fileInput.files?.length) await addFiles(fileInput.files);
    fileInput.value = "";
  });

  const textarea = el("textarea", {
    class: "input chat-input",
    rows: 2,
    placeholder: "Message… (Enter to send, Shift+Enter for newline)",
    "aria-label": "Message",
  });
  const sendBtn = el("button", { type: "submit", class: "btn btn-primary chat-send-btn" }, "Send");

  function syncSendButton() {
    if (streaming) {
      sendBtn.textContent = "Stop";
      sendBtn.className = "btn btn-quiet-danger chat-send-btn";
      sendBtn.disabled = false;
      return;
    }
    const info = aliasInfo(config, modelSelect.value);
    const blockedByImage = !info.supportsImages && attachments.some((item) => item.kind === "image");
    const hasContent = Boolean(textarea.value.trim() || attachments.length);
    sendBtn.textContent = shouldForkOnSend() ? "Fork & Send" : "Send";
    sendBtn.className = "btn btn-primary chat-send-btn";
    sendBtn.disabled = !modelSelect.value || !hasContent || blockedByImage || Boolean(forkBlockedReason);
  }

  textarea.addEventListener("input", () => {
    syncSendButton();
    if (textarea.style) {
      textarea.style.height = "auto";
      if (textarea.scrollHeight) textarea.style.height = `${Math.min(textarea.scrollHeight, 220)}px`;
    }
  });

  textarea.addEventListener("paste", (event) => {
    const files = event.clipboardData?.files;
    if (files && files.length) {
      event.preventDefault();
      void addFiles(files);
    }
  });

  textarea.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing && event.keyCode !== 229) {
      event.preventDefault();
      if (!streaming && !sendBtn.disabled) void submitMessage();
    }
  });

  const composerForm = el("form", { class: "chat-composer" },
    optionsBar,
    el("div", { class: "chat-composer-box" },
      attachListEl,
      fileInput,
      textarea,
      el("div", { class: "chat-composer-bar" },
        el("div", { class: "chat-composer-tools" }, attachBtn, modelSelect, optionsToggle),
        sendBtn)));

  composerForm.addEventListener("dragover", (event) => { event.preventDefault(); });
  composerForm.addEventListener("drop", (event) => {
    event.preventDefault();
    if (event.dataTransfer?.files?.length) void addFiles(event.dataTransfer.files);
  });

  composerForm.addEventListener("submit", (event) => {
    event.preventDefault();
    if (streaming) {
      activeAbort?.abort();
      return;
    }
    void submitMessage();
  });

  modelSelect.addEventListener("change", () => {
    savePreferredModel(modelSelect.value);
    syncCwdControls();
    renderAttachments();
    void syncHandoffBanner();
    syncSendButton();
  });

  function resetToNewChat() {
    conversationKey = null;
    sourceProvider = null;
    sourceRuntimeSessionId = null;
    sessionTitle = null;
    sessionCustomTitle = null;
    sessionLastModel = null;
    turns = [];
    attachments = [];
    errorArea.replaceChildren();
    renderAttachments();
    updateHeader();
    renderWelcome();
    void syncHandoffBanner();
    renderSessionList();
    syncSendButton();
    textarea.focus();
  }

  async function runForkTurn(rawText) {
    const currentAttachments = attachments.slice();
    const outgoing = composeOutgoingContent(rawText, currentAttachments);
    const promptText = typeof outgoing === "string" ? outgoing : rawText;
    const model = modelSelect.value;

    attachments = [];
    textarea.value = "";
    renderAttachments();
    streaming = true;
    syncSendButton();
    errorArea.replaceChildren();

    const userMsg = el("article", { class: "chat-msg chat-msg--user" },
      el("div", { class: "chat-msg-bubble" }, el("div", { class: "chat-msg-text" }, rawText)));
    const pendingBody = el("div", { class: "chat-msg-bubble muted" }, "Forking conversation…");
    const assistantMsg = el("article", { class: "chat-msg chat-msg--assistant" }, pendingBody);
    messagesEl.append(userMsg, assistantMsg);
    scrollToBottom(true);

    try {
      const payload = {
        source_conversation_key: conversationKey,
        source_provider: sourceProvider,
        source_runtime_session_id: sourceRuntimeSessionId,
        model,
        message: promptText,
      };
      if (cwdValue.trim()) payload.cwd = cwdValue.trim();
      if (effortValue) payload.reasoning_effort = effortValue;
      const data = await api.continueSession(payload);
      if (!isAlive()) return;
      conversationKey = data.conversation_key;
      sourceProvider = null;
      sourceRuntimeSessionId = null;
      sessionLastModel = model;
      sessionTitle = null;
      sessionCustomTitle = null;
      if (globalThis.history?.replaceState) {
        globalThis.history.replaceState(null, "", `#/chat/${enc(conversationKey)}`);
      }
      pendingBody.className = "chat-msg-bubble";
      pendingBody.replaceChildren(renderMarkdown(data.response || ""));
      updateHeader();
      void syncHandoffBanner();
      await loadSessions();
    } catch (err) {
      if (isAlive()) {
        pendingBody.replaceChildren(errorLine(err.message || "Fork failed"));
      }
    } finally {
      if (isAlive()) {
        streaming = false;
        syncSendButton();
        textarea.focus();
      }
    }
  }

  async function submitMessage() {
    if (streaming) return;
    const rawText = textarea.value.trim();
    if (!rawText && !attachments.length) return;
    if (!modelSelect.value) return;
    if (shouldForkOnSend()) {
      await runForkTurn(rawText);
      return;
    }

    const currentAttachments = attachments.slice();
    const content = composeOutgoingContent(rawText, currentAttachments);
    const model = modelSelect.value;
    const isFresh = !conversationKey;
    if (!conversationKey) {
      conversationKey = newConversationKey();
      sessionTitle = rawText.split("\n")[0].slice(0, 80) || conversationKey;
      if (globalThis.history?.replaceState) {
        globalThis.history.replaceState(null, "", `#/chat/${enc(conversationKey)}`);
      }
      updateHeader();
    }
    if (!turns.length) messagesEl.replaceChildren();

    attachments = [];
    textarea.value = "";
    if (textarea.style) textarea.style.height = "";
    renderAttachments();
    errorArea.replaceChildren();

    const userMsg = el("article", { class: "chat-msg chat-msg--user" },
      el("div", { class: "chat-msg-bubble" },
        currentAttachments.length
          ? el("div", { class: "chips chat-msg-attachments" }, currentAttachments.map((item) =>
              el("span", { class: "chip" }, item.name)))
          : null,
        rawText ? el("div", { class: "chat-msg-text" }, rawText) : null));

    const timeline = buildToolTimeline();
    const approvalsWrap = el("div", { class: "chat-approvals-wrap" });
    const bodyWrap = el("div", { class: "chat-msg-bubble" }, el("span", { class: "muted small" }, "Thinking…"));
    const metaWrap = el("div", { class: "chat-msg-meta" });
    const assistantMsg = el("article", { class: "chat-msg chat-msg--assistant" },
      timeline.node, approvalsWrap, bodyWrap, metaWrap);

    messagesEl.append(userMsg, assistantMsg);
    scrollToBottom(true);

    const controller = new AbortController();
    activeAbort = controller;
    streaming = true;
    syncSendButton();

    const startedAt = Date.now();
    let answerText = "";
    let usage = null;
    let sessionEvent = null;
    let resolvedModel = null;

    const payload = {
      model,
      stream: true,
      messages: [{ role: "user", content }],
    };
    if (cwdValue.trim()) payload.cwd = cwdValue.trim();
    if (effortValue) payload.reasoning_effort = effortValue;

    try {
      const response = await api.chatStream(payload, {
        conversationKey,
        events: true,
        approvals: true,
        signal: controller.signal,
      });
      sessionEvent = response.headers?.get?.("x-session-event") || null;
      resolvedModel = response.headers?.get?.("x-resolved-model") || null;

      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";

      const handleData = (rawJson) => {
        if (!rawJson || rawJson === "[DONE]") return;
        let parsed;
        try { parsed = JSON.parse(rawJson); } catch { return; }
        if (parsed.error) {
          throw new Error(parsed.error.message || "Chat stream failed");
        }
        if (parsed.object === "kotoyose.event") {
          if (parsed.kind === "permission_request" && parsed.request_id) {
            const card = buildApprovalCard(parsed, (id, decision) => api.decideChatApproval(id, decision));
            approvalsWrap.append(card);
            scrollToBottom();
          } else {
            timeline.addEvent(parsed);
            timeline.open(true);
            scrollToBottom();
          }
          return;
        }
        const delta = parsed.choices?.[0]?.delta?.content;
        if (typeof delta === "string" && delta) {
          answerText += delta;
          bodyWrap.replaceChildren(renderMarkdown(answerText));
          scrollToBottom();
        }
        if (parsed.usage) usage = parsed.usage;
      };

      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        let splitIdx;
        while ((splitIdx = buffer.indexOf("\n\n")) !== -1) {
          const block = buffer.slice(0, splitIdx);
          buffer = buffer.slice(splitIdx + 2);
          for (const line of block.split("\n")) {
            if (line.startsWith("data: ")) handleData(line.slice(6).trim());
          }
        }
      }
      if (buffer.trim()) {
        for (const line of buffer.split("\n")) {
          if (line.startsWith("data: ")) handleData(line.slice(6).trim());
        }
      }
      if (!isAlive()) return;
      if (!answerText) bodyWrap.replaceChildren(el("span", { class: "muted small" }, "(empty response)"));
      if (timeline.count() > 0) timeline.open(false);
      sessionLastModel = model;
      turns.push({ prompt: rawText, response: answerText, model: resolvedModel || model });
      const elapsed = Date.now() - startedAt;
      const metaRow = rowMeta([
        resolvedModel ? `${model} → ${resolvedModel}` : model,
        usage ? el("span", { class: "mono" }, tokenPair(usage.prompt_tokens, usage.completion_tokens)) : null,
        el("span", { class: "mono" }, durationLabel(elapsed)),
        sessionEvent ? el("span", { class: "place-tag" }, sessionEvent) : null,
      ]);
      metaWrap.replaceChildren(...[metaRow].filter(Boolean));
      if (isFresh) void loadSessions();
    } catch (err) {
      if (!isAlive()) return;
      if (err && err.name === "AbortError") {
        if (!answerText) bodyWrap.replaceChildren(el("span", { class: "muted small" }, "Stopped."));
        metaWrap.replaceChildren(el("span", { class: "small muted" }, "Generation stopped"));
      } else {
        const msg = err?.message || String(err);
        if (answerText) bodyWrap.append(errorLine(msg));
        else bodyWrap.replaceChildren(errorLine(msg));
      }
    } finally {
      if (activeAbort === controller) activeAbort = null;
      if (isAlive()) {
        streaming = false;
        syncSendButton();
        textarea.focus();
      }
    }
  }

  // Assemble workspace
  const stage = el("section", { class: "card chat-stage", "aria-label": "Active conversation" },
    el("header", { class: "card-head chat-header" },
      el("div", { class: "chat-header-left" }, titleWrap, renameBtn),
      el("div", { class: "chat-header-right" }, execLink)),
    handoffBanner,
    errorArea,
    messagesEl,
    composerForm);

  main.replaceChildren(el("div", { class: "chat-layout" }, sidebar, stage));
  syncCwdControls();
  updateHeader();
  syncSendButton();

  if (cachedSessions.length && cachedSidebarQuery === sidebarQuery) {
    sessions = cachedSessions;
    sessionsTotal = cachedSessionsTotal;
    const scrollTop = cachedSidebarScrollTop;
    renderSessionList();
    listWrap.scrollTop = scrollTop;
    if (typeof globalThis.requestAnimationFrame === "function") {
      globalThis.requestAnimationFrame(() => {
        if (isAlive()) listWrap.scrollTop = cachedSidebarScrollTop;
      });
    }
  }

  // Initial load: sessions list + current conversation if specified in URL
  const tasks = [loadSessions()];
  if (conversationKey) {
    messagesEl.replaceChildren(el("p", { class: "loading", role: "status" }, "Loading conversation…"));
    tasks.push((async () => {
      try {
        const detail = await api.sessionDetail(conversationKey, {
          provider: sourceProvider,
          runtimeSessionId: sourceRuntimeSessionId,
        });
        if (!isAlive()) return;
        turns = (detail && detail.turns) || [];
        sessionTitle = detail?.title || null;
        sessionCustomTitle = detail?.custom_title || null;
        sessionLastModel = [...turns].reverse().find((t) => t.model)?.model || null;
        const picked = pickInitialModel(config, turns);
        if (picked) modelSelect.value = picked;
        syncCwdControls();
        updateHeader();
        renderTurns();
        await syncHandoffBanner();
        renderSessionList();
        syncSendButton();
      } catch (err) {
        if (isAlive()) {
          messagesEl.replaceChildren(errorLine(`Could not load conversation: ${err.message}`));
        }
      }
    })());
  } else {
    renderWelcome();
  }
  await Promise.allSettled(tasks);

  return function cleanup() {
    cachedSidebarScrollTop = listWrap.scrollTop;
    disposed = true;
    if (searchTimer) clearTimeout(searchTimer);
    if (activeAbort) activeAbort.abort();
  };
}
