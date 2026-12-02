// Pure tool-event normalization, merging, status classification, and header formatting (no DOM).

export const SUMMARY_MAX_CHARS = 120;

const NON_ROW_EVENT_KINDS = new Set([
  "text_delta",
  "usage",
  "done",
  "turn_started",
  "error",
  "permission_request",
]);
const THINKING_EVENT_KINDS = new Set(["thinking_delta", "thinking"]);
const ACTIVE_STATUSES = new Set(["in_progress", "pending", "running"]);
const FAILED_STATUSES = new Set(["failed", "error"]);
const GENERIC_EVENT_TITLES = new Set(["tool_call", "tool_call_update", "tool_result"]);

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

const STATUS_LABELS = Object.freeze({
  in_progress: "running",
  succeeded: "completed",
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
      title: payload.title || payload.alias || raw.alias || null,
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
    title: raw.title || raw.alias || null,
    status: raw.status || null,
    ok,
    summary: raw.summary ?? null,
    input: raw.input,
    output: raw.output,
    text: raw.text ?? null,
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

/** Determine whether a merged entry is currently active/running. */
export function isEntryActive(entry) {
  return ACTIVE_STATUSES.has(entry?.status);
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
  const singleLine = trimmed.replace(/\s+/g, " ");
  if (singleLine.length <= SUMMARY_MAX_CHARS) return singleLine;
  return `${singleLine.slice(0, SUMMARY_MAX_CHARS - 1)}…`;
}
