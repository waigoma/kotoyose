// Pure tool-event normalization, merging, status classification, text-block assembly,
// and header/activity summary formatting (no DOM).

import { TURN_STATUS } from "./turn-status.js";
import { latestComponentCatalog } from "../../core/api.js";
import { findModel, modelLabel } from "../../components/model-label.js";

export const SUMMARY_MAX_CHARS = 120;
export const OUTPUT_PREVIEW_LINES = 20;
const ACTIVITY_SUMMARY_MAX_TOOLS = 6;

const NON_ROW_EVENT_KINDS = new Set(["run_target",
  "text_delta",
  "text_block_start",
  "usage",
  "done",
  "turn_started",
  "error",
  "permission_request",
]);
const THINKING_EVENT_KINDS = new Set(["thinking_delta", "thinking"]);

/**
 * ライブ (eventLog) と履歴 (interaction_events) で共有する Trajectory 行種別テーブル。
 * ここに記載のない制御イベント (turn_started / done / text_delta / text_block_start 等) は行にしない。
 */
export const TRAJECTORY_ROW_KINDS = Object.freeze({
  thinking_delta: "thinking",
  thinking: "thinking",
  tool_call: "tool",
  tool_call_update: "tool",
  tool_result: "tool",
  subagent_progress: "tool",
  permission_request: "event",
  usage: "event",
  error: "error",
});
const ACTIVE_STATUSES = new Set(["in_progress", "pending", "running"]);
const FAILED_STATUSES = new Set(["failed", "error"]);
const STOPPED_STATUSES = new Set(["stopped", "cancelled", "canceled"]);
const GENERIC_EVENT_TITLES = new Set(["tool_call", "tool_call_update", "tool_result"]);

/** Terminal turn statuses that close still-active tool calls as `stopped` (policy as data). */
export const TERMINAL_OPEN_TOOL_STATUS = Object.freeze({
  [TURN_STATUS.STOPPED]: "stopped",
  [TURN_STATUS.FAILED]: "stopped",
});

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

/** Human-readable labels for raw driver item types and fallback tool kinds (policy as data). */
export const TOOL_NAME_LABELS = Object.freeze({
  commandexecution: "Command",
  filechange: "Edit",
  mcptoolcall: "MCP tool",
  websearch: "Web search",
  dynamictoolcall: "Tool",
  apply_patch: "Edit",
  execute: "Command",
  read: "Read",
  edit: "Edit",
  write: "Write",
  search: "Search",
  fetch: "Fetch",
  think: "Think",
  subagent_progress: "Subagent",
});

const STATUS_LABELS = Object.freeze({
  in_progress: "running",
  succeeded: "completed",
  stopped: "stopped",
});

/** Ordered data table mapping input fields to structured collapsed header descriptors. */
export const INPUT_SUMMARY_RULES = Object.freeze([
  Object.freeze({ type: "command", keys: Object.freeze(["command", "cmd"]) }),
  Object.freeze({
    type: "path",
    keys: Object.freeze(["file_path", "path", "notebook_path", "target_file", "filename"]),
  }),
  Object.freeze({ type: "text", keys: Object.freeze(["pattern", "query", "glob", "url"]) }),
]);

const SHELL_WRAPPER_RE = /^(?:(?:\/[\w./-]+)?(?:sh|bash|zsh|dash|fish|ash|ksh))\s+(?:-[a-zA-Z]*c[a-zA-Z]*|-[a-zA-Z]+\s+-c)\s+([\s\S]+)$/;

function clampSingleLine(text, maxChars = SUMMARY_MAX_CHARS) {
  const singleLine = String(text || "").trim().replace(/\s+/g, " ");
  if (!singleLine) return null;
  if (singleLine.length <= maxChars) return singleLine;
  return `${singleLine.slice(0, maxChars - 1)}…`;
}

/** Strip outer `<shell> -lc '<cmd>'` / `bash -c "<cmd>"` wrapper for readable display. */
export function stripShellWrapper(raw) {
  if (typeof raw !== "string") return "";
  const trimmed = raw.trim();
  const match = SHELL_WRAPPER_RE.exec(trimmed);
  if (!match) return trimmed;
  const inner = match[1].trim();
  if (inner.length >= 2) {
    const first = inner[0];
    const last = inner[inner.length - 1];
    if ((first === "'" && last === "'") || (first === '"' && last === '"')) {
      return inner.slice(1, -1).trim();
    }
  }
  return inner;
}

/** Split a file path into dimmed directory prefix and emphasised basename. */
export function splitDisplayPath(fullPath) {
  const text = String(fullPath || "").trim();
  const slashIdx = Math.max(text.lastIndexOf("/"), text.lastIndexOf("\\"));
  if (slashIdx === -1) return { dir: "", name: text, full: text };
  return {
    dir: text.slice(0, slashIdx + 1),
    name: text.slice(slashIdx + 1),
    full: text,
  };
}

/** Determine whether a kind badge should be rendered (drops case-insensitive duplicates of title). */
export function shouldShowKindBadge(rawBadge, titleText) {
  if (typeof rawBadge !== "string" || !rawBadge.trim()) return false;
  if (typeof titleText !== "string" || !titleText.trim()) return true;
  return rawBadge.trim().toLowerCase() !== titleText.trim().toLowerCase();
}

/** Determine if a normalized event kind belongs in the per-turn Thinking block. */
export function isThinkingEvent(eventKind) {
  return THINKING_EVENT_KINDS.has(eventKind);
}

/** Determine if a normalized event kind should be skipped from the tool timeline list. */
export function isIgnoredTimelineEvent(eventKind) {
  return NON_ROW_EVENT_KINDS.has(eventKind);
}

/** イベント種別に対応する Trajectory 行カテゴリを返す（行対象外は null）。 */
export function trajectoryRowCategory(eventKind) {
  if (typeof eventKind !== "string" || !eventKind) return null;
  return Object.hasOwn(TRAJECTORY_ROW_KINDS, eventKind) ? TRAJECTORY_ROW_KINDS[eventKind] : null;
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
      block: null,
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
      ...delegateFields(eventKind, payload),
      id,
      toolKind,
      toolName: payload.name || raw.tool_name || null,
      title: payload.title || payload.alias || raw.alias || null,
      status: payload.status || null,
      ok,
      summary: payload.summary ?? raw.summary ?? null,
      input: payload.input !== undefined ? payload.input : raw.input,
      output: payload.output !== undefined ? payload.output : raw.output,
      text: payload.text ?? raw.text ?? null,
      block: payload.block ?? raw.block ?? null,
    };
  }

  const eventKind = raw.kind || raw.type || "";
  const id = raw.id || raw.tool_call_id || raw.call_id || raw.request_id || null;
  const ok = typeof raw.ok === "boolean"
    ? raw.ok
    : (typeof raw.is_error === "boolean" ? !raw.is_error : null);
  return {
    eventKind,
    ...delegateFields(eventKind, raw),
    id,
    toolKind: raw.tool_kind || null,
    toolName: raw.name || raw.tool_name || null,
    title: raw.title || raw.alias || null,
    status: raw.status || null,
    ok,
    summary: raw.summary ?? null,
    input: raw.input,
    output: raw.output,
    text: raw.text ?? null,
    block: raw.block ?? null,
  };
}

function delegateFields(kind, event) {
  if (kind !== "subagent_progress") return {};
  return {
    conversationKey: event.conversation_key,
    compose: event.compose,
    mode: event.mode ?? null,
  };
}

function resolveStatus(prevStatus, ev) {
  const incoming = ev.status
    || (ev.ok === true ? "completed" : (ev.ok === false ? "failed" : (ev.eventKind === "tool_call" ? "in_progress" : null)));
  // Out-of-order late tool_call must not revert a completed/failed status back to active.
  if (prevStatus && !ACTIVE_STATUSES.has(prevStatus) && ACTIVE_STATUSES.has(incoming)) {
    return prevStatus;
  }
  return incoming || prevStatus || null;
}

/** Merge a normalized `tool_call` / `tool_call_update` / `tool_result` event into the row entry. */
export function mergeToolEntry(prev = {}, ev) {
  const nextKind = ev.eventKind === "tool_call" ? ev.eventKind : (prev.kind || ev.eventKind || null);
  const prevTitle = prev.title && !GENERIC_EVENT_TITLES.has(prev.title) ? prev.title : null;
  const title = ev.title
    || prevTitle
    || ev.toolName
    || prev.toolName
    || (ev.eventKind === "tool_call" ? ev.summary : null)
    || prev.summary
    || ev.summary
    || nextKind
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
    kind: nextKind,
    toolKind: ev.toolKind || prev.toolKind || null,
    toolName: ev.toolName || prev.toolName || null,
    title,
    status,
    summary: nextKind === "subagent_progress" ? (ev.summary ?? prev.summary ?? null) : nextSummary,
    ...delegateFields(nextKind, {
      conversation_key: ev.conversationKey ?? prev.conversationKey,
      compose: ev.compose ?? prev.compose,
      mode: ev.mode ?? prev.mode,
    }),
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

/** Determine whether a merged entry is currently active/running. */
export function isEntryActive(entry) {
  return ACTIVE_STATUSES.has(entry?.status);
}

/** Determine whether a merged entry ended in a stopped/cancelled state. */
export function isEntryStopped(entry) {
  return STOPPED_STATUSES.has(entry?.status);
}

/**
 * Finalize a merged tool entry when its owning turn reaches a terminal status.
 * Reuses `mergeToolEntry` so open tool calls become `stopped` on stopped/failed turns.
 * Async subagent rows (`mode === "async"`) outlive the parent turn and stay active.
 */
export function finalizeToolEntryForTurnStatus(entry, turnStatus) {
  const closedStatus = TERMINAL_OPEN_TOOL_STATUS[turnStatus];
  if (!closedStatus || !isEntryActive(entry)) return entry;
  if (entry?.kind === "subagent_progress" && entry.mode === "async") return entry;
  return mergeToolEntry(entry, { eventKind: "tool_call_update", status: closedStatus });
}

/**
 * 記録済みの interaction_events は書き換えずに、Agents API の最新状態を
 * 入れ子の `subagent_progress` 行へ重ね合わせる。
 */
export function overlayAgentEntry(entry, agent) {
  if (!entry || entry.kind !== "subagent_progress" || !agent || typeof agent !== "object") return entry;
  if (!isEntryActive(entry)) return entry;
  const nextStatus = typeof agent.status === "string" && agent.status.trim()
    ? agent.status.trim().toLowerCase()
    : entry.status;
  // The summary the row had before any overlay; later polls restore it instead of keeping a stale tool line.
  const baseSummary = Object.hasOwn(entry, "agentBaseSummary") ? entry.agentBaseSummary : (entry.summary ?? null);
  let nextSummary = baseSummary;
  if (nextStatus === "running" && agent.tool && typeof agent.tool === "object") {
    const toolTitle = typeof agent.tool.title === "string" && agent.tool.title.trim()
      ? agent.tool.title.trim()
      : (typeof agent.tool.name === "string" ? agent.tool.name.trim() : "");
    const rawToolStatus = typeof agent.tool.status === "string" ? agent.tool.status.trim() : "";
    const toolStatus = formatToolStatus(rawToolStatus) || rawToolStatus;
    if (toolTitle && toolStatus) nextSummary = `${toolTitle} — ${toolStatus}`;
    else if (toolTitle) nextSummary = toolTitle;
  } else if ((nextStatus === "failed" || nextStatus === "cancelled") && typeof agent.error === "string" && agent.error.trim()) {
    nextSummary = agent.error.trim();
  }
  const effectiveStatus = nextStatus === "running" && entry.status === "in_progress" ? "in_progress" : nextStatus;
  if (effectiveStatus === entry.status && nextSummary === (entry.summary ?? null)) return entry;
  return {
    ...entry,
    status: effectiveStatus,
    summary: nextSummary,
    agentBaseSummary: baseSummary,
  };
}

/** Determine whether a merged entry has failed (status or non-zero exit_code). */
export function isEntryFailed(entry) {
  const exitCode = typeof entry?.output?.exit_code === "number" ? entry.output.exit_code : null;
  return FAILED_STATUSES.has(entry?.status) || (exitCode !== null && exitCode !== 0);
}

/** Map internal status codes to human-friendly Console labels. */
export function formatToolStatus(status) {
  if (!status) return null;
  return STATUS_LABELS[status] || status;
}

/** Whether `entry.output.diffs` carries at least one diff block. */
export function hasOutputDiffs(entry) {
  return Array.isArray(entry?.output?.diffs) && entry.output.diffs.length > 0;
}

/** Clean display title for a tool row (strips shell wrapper if driver used raw command as title). */
export function formatToolTitle(entry, catalog = latestComponentCatalog) {
  if (entry?.kind === "subagent_progress" && entry.compose) {
    const { model, toolset, place, effort } = entry.compose;
    return [modelLabel(findModel(catalog, model) || { model_ref: model }), toolset || "—", place, effort].filter(Boolean).join(" · ");
  }
  const rawTitle = entry?.title || entry?.toolName || entry?.kind || "event";
  if (resolveToolKind(entry) === "execute") {
    const cleaned = stripShellWrapper(rawTitle);
    if (cleaned) return cleaned;
  }
  return rawTitle;
}

/**
 * Format the collapsed row header summary:
 * - Drops summary when it matches `output.text`
 * - Collapses line breaks and clamps to `SUMMARY_MAX_CHARS`
 */
export function formatHeaderSummary(entry) {
  if (typeof entry?.summary !== "string") return null;
  const trimmed = entry.summary.trim();
  if (!trimmed) return null;
  if (typeof entry.output?.text === "string" && trimmed === entry.output.text.trim()) {
    return null;
  }
  return clampSingleLine(trimmed, SUMMARY_MAX_CHARS);
}

function normalizeForCompare(text) {
  return String(text || "").trim().replace(/\s+/g, " ");
}

function isSameAsTitle(rawCandidate, displayTitle, toolKind) {
  const normTitle = normalizeForCompare(displayTitle);
  if (!normTitle) return false;
  const unwrapped = toolKind === "execute" ? stripShellWrapper(rawCandidate) : String(rawCandidate || "");
  const normCandidate = normalizeForCompare(unwrapped);
  if (!normCandidate) return true;
  if (normCandidate === normTitle) return true;
  return clampSingleLine(normCandidate, SUMMARY_MAX_CHARS) === clampSingleLine(normTitle, SUMMARY_MAX_CHARS);
}

/**
 * Build a structured collapsed header detail from tool input via `INPUT_SUMMARY_RULES`:
 * - `{ type: "command", text }` (shell wrapper stripped)
 * - `{ type: "path", dir, name, full }` (directory dimmed, filename emphasised)
 * - `{ type: "text", text }` (pattern / query / summary fallback)
 */
export function extractToolHeaderDetail(entry) {
  if (entry?.kind === "subagent_progress") {
    const text = formatHeaderSummary(entry);
    return text ? { type: "text", text } : null;
  }
  const input = entry?.input;
  const toolKind = resolveToolKind(entry);
  const displayTitle = formatToolTitle(entry);

  if (typeof input === "string" && input.trim()) {
    const text = toolKind === "execute" ? stripShellWrapper(input) : input.trim();
    const clamped = clampSingleLine(text);
    if (clamped && !isSameAsTitle(text, displayTitle, toolKind)) {
      return { type: toolKind === "execute" ? "command" : "text", text: clamped };
    }
  }

  if (input && typeof input === "object") {
    for (const rule of INPUT_SUMMARY_RULES) {
      for (const key of rule.keys) {
        const val = input[key];
        if (typeof val !== "string" || !val.trim()) continue;
        if (rule.type === "command") {
          const unwrapped = stripShellWrapper(val);
          const cleaned = clampSingleLine(unwrapped);
          if (cleaned && !isSameAsTitle(unwrapped, displayTitle, "execute")) {
            return { type: "command", text: cleaned };
          }
        } else if (rule.type === "path") {
          const parts = splitDisplayPath(val);
          if (parts.name && !isSameAsTitle(parts.full, displayTitle, toolKind)) {
            return { type: "path", ...parts };
          }
        } else {
          const clamped = clampSingleLine(val);
          if (clamped && !isSameAsTitle(val, displayTitle, toolKind)) {
            return { type: "text", text: clamped };
          }
        }
      }
    }
  }

  if (hasOutputDiffs(entry) && typeof entry.output.diffs[0]?.path === "string" && entry.output.diffs[0].path.trim()) {
    const parts = splitDisplayPath(entry.output.diffs[0].path);
    if (parts.name && !isSameAsTitle(parts.full, displayTitle, toolKind)) {
      return { type: "path", ...parts };
    }
  }

  const fallback = formatHeaderSummary(entry);
  if (fallback && !isSameAsTitle(entry.summary, displayTitle, toolKind)) {
    return { type: "text", text: fallback };
  }
  return null;
}

/** Split a potentially long text block into a 20-line preview + full text descriptor. */
export function splitPreviewLines(text, maxLines = OUTPUT_PREVIEW_LINES) {
  const normalized = String(text ?? "").replace(/\r\n?/g, "\n");
  const lines = normalized.split("\n");
  if (lines.length <= maxLines) {
    return { truncated: false, preview: normalized, full: normalized, totalLines: lines.length, hiddenLines: 0 };
  }
  return {
    truncated: true,
    preview: lines.slice(0, maxLines).join("\n"),
    full: normalized,
    totalLines: lines.length,
    hiddenLines: lines.length - maxLines,
  };
}

/** Create initial state for incremental assistant text assembly across block boundaries. */
export function createTextBlockState() {
  return { text: "", pendingBlockBreak: false, lastBlockId: null };
}

/** Join a new text block onto existing text (blank line unless already newline-delimited). */
export function appendNewTextBlock(currentText, delta) {
  if (typeof delta !== "string" || !delta) return currentText;
  if (!currentText) return delta;
  if (currentText.endsWith("\n") || delta.startsWith("\n")) return `${currentText}${delta}`;
  return `${currentText}\n\n${delta}`;
}

/** Mark that the next incoming text delta begins a new block (live `text_block_start`). */
export function markTextBlockStart(state) {
  if (!state?.text) return state;
  return { ...state, pendingBlockBreak: true };
}

/**
 * Append a text delta, inserting a paragraph break only on an explicit block boundary:
 * - live: a pending `text_block_start` frame
 * - history: `block` changing from one non-null string to a different non-null string
 * Absent `block` never guesses a break.
 */
export function appendTextDelta(state, delta, block = null) {
  if (typeof delta !== "string" || !delta) return state;
  const blockId = typeof block === "string" && block.length > 0 ? block : null;
  const blockChanged = blockId !== null && state.lastBlockId !== null && blockId !== state.lastBlockId;
  const shouldBreak = Boolean(state.text) && (state.pendingBlockBreak || blockChanged);
  return {
    text: shouldBreak ? appendNewTextBlock(state.text, delta) : `${state.text}${delta}`,
    pendingBlockBreak: false,
    lastBlockId: blockId !== null ? blockId : state.lastBlockId,
  };
}

export function appendConversationText(state, delta, block, { afterToolCall, hasExplicitTextBlocks }) {
  if (!block && !hasExplicitTextBlocks && afterToolCall && !state.lastBlockId) {
    state = markTextBlockStart(state);
  }
  return appendTextDelta(state, delta, block);
}

/**
 * Reconstruct assistant text from historical `interaction_events`, sharing the exact same
 * block-boundary rules as the live turn reducer. Returns null if no text_delta exists.
 */
export function reconstructTextFromEvents(events) {
  if (!Array.isArray(events) || !events.length) return null;
  let state = createTextBlockState();
  let hasText = false;
  let hasExplicitTextBlocks = false;
  let afterToolCall = false;
  for (const raw of events) {
    const ev = normalizeToolEvent(raw);
    if (ev.eventKind === "text_block_start") {
      hasExplicitTextBlocks = true;
      state = markTextBlockStart(state);
    } else if (ev.eventKind === "tool_call" || ev.eventKind === "tool_call_update") {
      afterToolCall = true;
    } else if (ev.eventKind === "text_delta" && typeof ev.text === "string" && ev.text) {
      hasText = true;
      state = appendConversationText(state, ev.text, ev.block, { afterToolCall, hasExplicitTextBlocks });
      afterToolCall = false;
    }
  }
  return hasText ? state.text : null;
}

/** Map a tool entry's name/kind to a human-readable summary label via `TOOL_NAME_LABELS`. */
export function formatToolLabel(entry) {
  const rawName = typeof entry?.toolName === "string" ? entry.toolName.trim() : "";
  if (rawName) {
    const mapped = TOOL_NAME_LABELS[rawName.toLowerCase()];
    if (mapped) return mapped;
    return rawName;
  }
  const rawKind = typeof entry?.toolKind === "string" ? entry.toolKind.trim() : "";
  if (rawKind) {
    const mapped = TOOL_NAME_LABELS[rawKind.toLowerCase()];
    if (mapped) return mapped;
    return rawKind;
  }
  if (entry?.title) return clampSingleLine(stripShellWrapper(entry.title), 24) || "Tool";
  return "step";
}

/** Build a one-line activity summary for a turn (e.g. "4 steps · Read, Bash, Edit, Bash"). */
export function formatActivitySummary(entries) {
  const list = Array.isArray(entries) ? entries : [];
  if (!list.length) return "Activity";

  const active = list.filter(isEntryActive).length;
  const failed = list.filter(isEntryFailed).length;
  const stopped = list.filter(isEntryStopped).length;
  const stepLabel = `${list.length} ${list.length === 1 ? "step" : "steps"}`;

  if (active > 0) {
    return `Activity · ${active} running (${list.length} total)`;
  }

  const names = list.map(formatToolLabel);
  const shown = names.length > ACTIVITY_SUMMARY_MAX_TOOLS
    ? `${names.slice(0, ACTIVITY_SUMMARY_MAX_TOOLS).join(", ")}, +${names.length - ACTIVITY_SUMMARY_MAX_TOOLS} more`
    : names.join(", ");

  const parts = [stepLabel, shown];
  if (failed > 0) parts.push(`${failed} failed`);
  if (stopped > 0) parts.push(`${stopped} stopped`);
  return parts.join(" · ");
}
