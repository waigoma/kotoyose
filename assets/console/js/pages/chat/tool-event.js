// Pure tool-event normalization, merging, status classification, text-break normalization,
// and header/activity summary formatting (no DOM).

export const SUMMARY_MAX_CHARS = 120;
export const OUTPUT_PREVIEW_LINES = 20;
const ACTIVITY_SUMMARY_MAX_TOOLS = 6;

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

/** Non-text tool event kinds that start a new assistant paragraph when followed by text_delta. */
export const TEXT_BREAK_EVENT_KINDS = new Set([
  "tool_call",
  "tool_call_update",
  "tool_result",
  "subagent_progress",
]);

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

/** Clean display title for a tool row (strips shell wrapper if driver used raw command as title). */
export function formatToolTitle(entry) {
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

/**
 * Build a structured collapsed header detail from tool input via `INPUT_SUMMARY_RULES`:
 * - `{ type: "command", text }` (shell wrapper stripped)
 * - `{ type: "path", dir, name, full }` (directory dimmed, filename emphasised)
 * - `{ type: "text", text }` (pattern / query / summary fallback)
 */
export function extractToolHeaderDetail(entry) {
  const input = entry?.input;
  const displayTitle = formatToolTitle(entry);

  if (typeof input === "string" && input.trim()) {
    const text = resolveToolKind(entry) === "execute" ? stripShellWrapper(input) : input.trim();
    const clamped = clampSingleLine(text);
    if (clamped && clamped !== displayTitle) {
      return { type: resolveToolKind(entry) === "execute" ? "command" : "text", text: clamped };
    }
  }

  if (input && typeof input === "object") {
    for (const rule of INPUT_SUMMARY_RULES) {
      for (const key of rule.keys) {
        const val = input[key];
        if (typeof val !== "string" || !val.trim()) continue;
        if (rule.type === "command") {
          const cleaned = clampSingleLine(stripShellWrapper(val));
          if (cleaned && cleaned !== displayTitle) return { type: "command", text: cleaned };
        } else if (rule.type === "path") {
          const parts = splitDisplayPath(val);
          if (parts.name && parts.full !== displayTitle) return { type: "path", ...parts };
        } else {
          const clamped = clampSingleLine(val);
          if (clamped && clamped !== displayTitle) return { type: "text", text: clamped };
        }
      }
    }
  }

  if (hasOutputDiffs(entry) && typeof entry.output.diffs[0]?.path === "string" && entry.output.diffs[0].path.trim()) {
    const parts = splitDisplayPath(entry.output.diffs[0].path);
    if (parts.name && parts.full !== displayTitle) return { type: "path", ...parts };
  }

  const fallback = formatHeaderSummary(entry);
  if (fallback && fallback !== displayTitle) {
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

/**
 * Append an assistant text delta, inserting a paragraph break (`\n\n`) when a non-text event
 * occurred since the previous text chunk unless the text already ends with a newline.
 */
export function appendTextWithBreak(currentText, delta, needsParagraphBreak) {
  if (typeof delta !== "string" || !delta) return currentText;
  if (!needsParagraphBreak || !currentText) return `${currentText}${delta}`;
  if (currentText.endsWith("\n") || delta.startsWith("\n")) return `${currentText}${delta}`;
  return `${currentText}\n\n${delta}`;
}

/**
 * Reconstruct assistant text from historical `interaction_events`, applying the same paragraph
 * breaks after tool/non-text events as the live turn reducer. Returns null if no text_delta exists.
 */
export function reconstructTextFromEvents(events) {
  if (!Array.isArray(events) || !events.length) return null;
  let text = "";
  let hasText = false;
  let needsBreak = false;
  for (const raw of events) {
    const ev = normalizeToolEvent(raw);
    if (ev.eventKind === "text_delta" && typeof ev.text === "string" && ev.text) {
      hasText = true;
      text = appendTextWithBreak(text, ev.text, needsBreak);
      needsBreak = false;
    } else if (TEXT_BREAK_EVENT_KINDS.has(ev.eventKind) && text.length > 0) {
      needsBreak = true;
    }
  }
  return hasText ? text : null;
}

function conciseToolLabel(entry) {
  if (entry?.toolName) return entry.toolName;
  if (entry?.toolKind) return entry.toolKind;
  if (entry?.title) return clampSingleLine(stripShellWrapper(entry.title), 24) || "tool";
  return "step";
}

/** Build a one-line activity summary for a turn (e.g. "4 steps · Read, Bash, Edit, Bash"). */
export function formatActivitySummary(entries) {
  const list = Array.isArray(entries) ? entries : [];
  if (!list.length) return "Activity";

  const active = list.filter(isEntryActive).length;
  const failed = list.filter(isEntryFailed).length;
  const stepLabel = `${list.length} ${list.length === 1 ? "step" : "steps"}`;

  if (active > 0) {
    return `Activity · ${active} running (${list.length} total)`;
  }

  const names = list.map(conciseToolLabel);
  const shown = names.length > ACTIVITY_SUMMARY_MAX_TOOLS
    ? `${names.slice(0, ACTIVITY_SUMMARY_MAX_TOOLS).join(", ")}, +${names.length - ACTIVITY_SUMMARY_MAX_TOOLS} more`
    : names.join(", ");

  const parts = [stepLabel, shown];
  if (failed > 0) parts.push(`${failed} failed`);
  return parts.join(" · ");
}
