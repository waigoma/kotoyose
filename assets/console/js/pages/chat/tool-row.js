// Shared tool-row normalization, merging, and DOM rendering for both live and historical chat timelines.

import { dot } from "../../components/badge.js";
import { renderDiff } from "../../components/diff-view.js";
import { notice } from "../../components/states.js";
import { el } from "../../core/dom.js";

const NON_ROW_EVENT_KINDS = new Set(["text_delta", "usage", "done", "turn_started"]);
const THINKING_EVENT_KINDS = new Set(["thinking_delta", "thinking"]);

const NAME_TO_TOOL_KIND = Object.freeze({
  bash: "execute",
  shell: "execute",
  commandexecution: "execute",
  execute: "execute",
  edit: "edit",
  write: "write",
  apply_patch: "edit",
  filechange: "edit",
});

const STATUS_TONE = Object.freeze({
  failed: "negative",
  error: "negative",
  completed: "positive",
  succeeded: "positive",
});

/** Determine if a normalized event kind belongs in the per-turn Thinking block. */
export function isThinkingEvent(eventKind) {
  return THINKING_EVENT_KINDS.has(eventKind);
}

/** Determine if a normalized event kind should be skipped from the tool timeline list. */
export function isIgnoredTimelineEvent(eventKind) {
  return NON_ROW_EVENT_KINDS.has(eventKind);
}

/**
 * Normalize either a live SSE event or a historical InteractionEventRow (`{ kind, payload, ... }`)
 * into a uniform internal shape (pure, no DOM).
 */
export function normalizeToolEvent(raw) {
  if (!raw || typeof raw !== "object") {
    return {
      eventKind: "",
      id: null,
      toolKind: null,
      toolName: null,
      title: null,
      status: null,
      ok: null,
      summary: null,
      input: undefined,
      output: undefined,
      text: null,
    };
  }

  const payload = raw.payload && typeof raw.payload === "object" ? raw.payload : null;
  if (payload) {
    const eventKind = payload.type || raw.kind || "";
    const id = payload.id
      || payload.tool_call_id
      || payload.tool_use_id
      || payload.call_id
      || payload.request_id
      || null;
    const toolKind = payload.tool_kind || (eventKind === "tool_call" ? payload.kind : null) || null;
    const ok = typeof payload.ok === "boolean"
      ? payload.ok
      : (typeof payload.is_error === "boolean" ? !payload.is_error : null);
    return {
      eventKind,
      id,
      toolKind,
      toolName: payload.name || raw.tool_name || null,
      title: payload.title || null,
      status: payload.status || null,
      ok,
      summary: payload.summary ?? raw.summary ?? null,
      input: payload.input !== undefined ? payload.input : raw.input,
      output: payload.output !== undefined ? payload.output : raw.output,
      text: payload.text ?? raw.text ?? null,
    };
  }

  const eventKind = raw.kind || raw.type || "";
  const id = raw.id || raw.tool_call_id || raw.call_id || raw.request_id || null;
  const ok = typeof raw.ok === "boolean"
    ? raw.ok
    : (typeof raw.is_error === "boolean" ? !raw.is_error : null);
  return {
    eventKind,
    id,
    toolKind: raw.tool_kind || null,
    toolName: raw.name || raw.tool_name || null,
    title: raw.title || null,
    status: raw.status || null,
    ok,
    summary: raw.summary ?? null,
    input: raw.input,
    output: raw.output,
    text: raw.text ?? null,
  };
}

function resolveStatus(prevStatus, ev) {
  if (ev.status) return ev.status;
  if (ev.ok === true) return "completed";
  if (ev.ok === false) return "failed";
  if (prevStatus) return prevStatus;
  if (ev.eventKind === "tool_call") return "in_progress";
  return null;
}

/** Merge a normalized `tool_call` / `tool_call_update` / `tool_result` event into the row entry. */
export function mergeToolEntry(prev = {}, ev) {
  const title = ev.title
    || prev.title
    || ev.toolName
    || prev.toolName
    || (ev.eventKind === "tool_call" ? ev.summary : null)
    || prev.summary
    || ev.summary
    || ev.eventKind
    || null;
  const status = resolveStatus(prev.status || null, ev);
  const nextSummary = ev.summary && ev.summary !== status && ev.summary !== title
    ? ev.summary
    : (prev.summary || null);
  const nextOutput = ev.output && typeof ev.output === "object"
    ? { ...(prev.output || {}), ...ev.output }
    : prev.output;

  return {
    id: ev.id || prev.id || null,
    kind: ev.eventKind === "tool_call" ? ev.eventKind : (prev.kind || ev.eventKind || null),
    toolKind: ev.toolKind || prev.toolKind || null,
    toolName: ev.toolName || prev.toolName || null,
    title,
    status,
    summary: nextSummary,
    input: ev.input !== undefined ? ev.input : prev.input,
    output: nextOutput,
  };
}

/** Resolve canonical tool kind from explicit `toolKind` or `NAME_TO_TOOL_KIND` table. */
export function resolveToolKind(entry) {
  const explicit = typeof entry?.toolKind === "string" ? entry.toolKind.toLowerCase() : "";
  if (explicit) return explicit;
  const name = typeof entry?.toolName === "string" ? entry.toolName.toLowerCase() : "";
  return NAME_TO_TOOL_KIND[name] || "";
}

function renderJsonInput(input) {
  const formatted = typeof input === "string" ? input : JSON.stringify(input, null, 2);
  return el("pre", { class: "chat-tool-pre mono" }, formatted);
}

function renderExecuteInput(input) {
  const command = typeof input === "string"
    ? input
    : (input && typeof input === "object" && typeof input.command === "string"
      ? input.command
      : (input && typeof input === "object" && typeof input.cmd === "string" ? input.cmd : null));
  if (command !== null) {
    return el("pre", { class: "chat-tool-shell mono" }, `$ ${command}`);
  }
  return renderJsonInput(input);
}

function renderEditInput(input) {
  if (!input || typeof input !== "object") return renderJsonInput(input);
  const path = typeof input.path === "string"
    ? input.path
    : (typeof input.file_path === "string" ? input.file_path : undefined);
  const oldText = input.old_text ?? input.old_string;
  const newText = input.new_text ?? input.new_string ?? input.content;
  const unified = input.unified ?? input.patch;

  if (unified !== undefined || oldText !== undefined || newText !== undefined) {
    return renderDiff({ path, old_text: oldText, new_text: newText, unified });
  }
  return renderJsonInput(input);
}

// Tool-kind -> input renderer lookup table (data-driven dispatch, no if-chain).
const INPUT_RENDERERS = Object.freeze({
  execute: renderExecuteInput,
  edit: renderEditInput,
  write: renderEditInput,
});

function renderInputSection(entry) {
  if (entry.input === undefined || entry.input === null) return null;
  const renderer = INPUT_RENDERERS[resolveToolKind(entry)] || renderJsonInput;
  return el("div", { class: "chat-tool-section" },
    el("div", { class: "chat-tool-label small muted" }, "Input"),
    renderer(entry.input));
}

function renderOutputSection(output) {
  if (!output || typeof output !== "object") return null;
  const parts = [];
  if (output.truncated === true) {
    parts.push(notice("Output truncated", { tone: "warning" }));
  }
  if (typeof output.text === "string" && output.text.length > 0) {
    parts.push(
      el("div", { class: "chat-tool-label small muted" }, "Output"),
      el("pre", { class: "chat-tool-pre mono" }, output.text),
    );
  }
  if (Array.isArray(output.diffs) && output.diffs.length > 0) {
    parts.push(
      el("div", { class: "chat-tool-diffs" }, output.diffs.map((diff) => renderDiff(diff))),
    );
  }
  if (!parts.length) return null;
  return el("div", { class: "chat-tool-section" }, parts);
}

/**
 * Build one collapsible timeline row `<li class="chat-activity-item">` from a merged tool entry.
 * Shared between live streaming (`stream.js`) and historical turn rendering (`timeline.js`).
 */
export function buildToolRow(entry, { isOpen = false, onToggle = null } = {}) {
  const tone = STATUS_TONE[entry.status] || "warning";
  const exitCode = typeof entry.output?.exit_code === "number" ? entry.output.exit_code : null;
  const truncated = entry.output?.truncated === true;
  const kindBadge = entry.toolKind || entry.toolName;

  const summaryNode = el("summary", { class: "chat-tool-summary" },
    dot(tone),
    kindBadge ? el("span", { class: "place-tag" }, kindBadge) : null,
    el("span", { class: "chat-activity-title" }, entry.title || entry.kind || "event"),
    entry.status ? el("span", { class: "mono small muted" }, entry.status) : null,
    exitCode !== null
      ? el("span", { class: `mono small chat-tool-exit${exitCode !== 0 ? " is-error" : ""}` }, `exit ${exitCode}`)
      : null,
    truncated ? el("span", { class: "place-tag chat-tool-truncated-tag" }, "truncated") : null,
    entry.summary ? el("span", { class: "small muted chat-tool-summary-text" }, entry.summary) : null);

  const inputSection = renderInputSection(entry);
  const outputSection = renderOutputSection(entry.output);
  const sections = [inputSection, outputSection].filter(Boolean);
  const bodyNode = sections.length ? el("div", { class: "chat-tool-body" }, sections) : null;

  const details = el("details", {
    class: `chat-tool-row${bodyNode ? "" : " is-empty"}`,
    open: isOpen,
  }, summaryNode, bodyNode);

  if (typeof onToggle === "function") {
    details.addEventListener("toggle", () => onToggle(entry.id, details.open));
  }

  return el("li", { class: "chat-activity-item" }, details);
}
