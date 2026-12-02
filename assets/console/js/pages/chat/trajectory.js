// Trajectory tab panel: chronological event list grouped by turn + detail inspector.
// Reuses Task 10's tool-event.js and tool-row.js (renderToolDetail -> diff-view.js) with no second renderer.

import { dot, statusTone } from "../../components/badge.js";
import { errorLine } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { clockLabel, count, durationLabel, timeLabel, tokenPair } from "../../core/format.js";
import { toEpochMs } from "./chat-metrics.js";
import {
  formatHeaderSummary,
  formatToolStatus,
  isEntryFailed,
  isThinkingEvent,
  mergeToolEntry,
  normalizeToolEvent,
} from "./tool-event.js";
import { renderToolDetail } from "./tool-row.js";

const TOOL_EVENT_KINDS = new Set([
  "tool_call",
  "tool_call_update",
  "tool_result",
  "subagent_progress",
]);

function extractRawPayload(raw) {
  return raw?.payload && typeof raw.payload === "object" ? raw.payload : raw;
}

function summarizeThinking(text) {
  const trimmed = String(text || "").trim().replace(/\s+/g, " ");
  if (!trimmed) return "Thinking";
  return trimmed.length > 96 ? `${trimmed.slice(0, 95)}…` : trimmed;
}

function summarizeUsage(u) {
  if (!u) return "Usage";
  const parts = [];
  if (u.prompt_tokens != null || u.completion_tokens != null) {
    parts.push(tokenPair(u.prompt_tokens, u.completion_tokens));
  }
  if (u.context_tokens != null && u.context_window != null) {
    parts.push(`ctx ${count(u.context_tokens)} / ${count(u.context_window)}`);
  } else if (u.context_tokens != null) {
    parts.push(`ctx ${count(u.context_tokens)}`);
  }
  return parts.join(" · ") || "Usage";
}

function summarizeEventTitle(kind, payload, toolEntry) {
  if (TOOL_EVENT_KINDS.has(kind)) {
    const title = toolEntry?.title || toolEntry?.toolName || kind;
    const summary = formatHeaderSummary(toolEntry);
    return summary && summary !== title ? `${title} — ${summary}` : title;
  }
  if (kind === "thinking") return summarizeThinking(payload?.text);
  if (kind === "turn_started") return "Turn started";
  if (kind === "permission_request") return payload?.title || payload?.tool_kind || "Approval requested";
  if (kind === "usage") return summarizeUsage(payload);
  if (kind === "error") return payload?.message || payload?.error || "Error";
  return payload?.title || payload?.summary || kind || "event";
}

/**
 * Build chronological Trajectory rows for one turn, coalescing adjacent thinking_delta events
 * and pairing tool updates/results with their originating tool_call metadata by id.
 */
export function buildTurnTrajectoryRows(summary, turnIndex) {
  const rows = [];
  const toolCallsById = new Map();

  for (const raw of summary.events || []) {
    const ev = normalizeToolEvent(raw);
    const payload = extractRawPayload(raw);
    const kind = ev.eventKind;
    if (!kind || kind === "text_delta") continue;

    const timestamp = toEpochMs(raw?.created_at ?? raw?.receivedAt ?? raw?.timestamp) ?? summary.startedAt;

    if (isThinkingEvent(kind)) {
      const text = typeof ev.text === "string" ? ev.text : "";
      if (!text) continue;
      const prev = rows[rows.length - 1];
      if (prev && prev.kind === "thinking") {
        prev.raw = { ...prev.raw, text: `${prev.raw.text || ""}${text}` };
        prev.title = summarizeThinking(prev.raw.text);
        continue;
      }
      rows.push({
        key: `t${turnIndex}-e${rows.length}`,
        kind: "thinking",
        title: summarizeThinking(text),
        status: null,
        isError: false,
        timestamp,
        toolEntry: null,
        raw: { kind: "thinking", text },
        turnNumber: turnIndex + 1,
        turnModel: summary.model,
        turnUsage: summary.usage,
      });
      continue;
    }

    let toolEntry = null;
    if (TOOL_EVENT_KINDS.has(kind)) {
      const callKey = ev.id || null;
      const base = callKey ? toolCallsById.get(callKey) : null;
      const merged = mergeToolEntry(base || {}, { ...ev, id: callKey });
      if (callKey) toolCallsById.set(callKey, merged);
      // Keep the paired tool metadata and this event's own input/output (falling back to merged).
      toolEntry = {
        ...merged,
        input: ev.input !== undefined ? ev.input : (kind === "tool_call" ? merged.input : base?.input),
        output: ev.output !== undefined ? ev.output : (kind === "tool_call" ? undefined : merged.output),
      };
    }

    const rowStatus = toolEntry?.status || ev.status || null;
    const isError = kind === "error" || (toolEntry ? isEntryFailed(toolEntry) : false);

    rows.push({
      key: `t${turnIndex}-e${rows.length}`,
      kind,
      title: summarizeEventTitle(kind, payload, toolEntry),
      status: rowStatus,
      isError,
      timestamp,
      toolEntry,
      raw: payload,
      turnNumber: turnIndex + 1,
      turnModel: summary.model,
      turnUsage: summary.usage,
    });
  }

  return rows;
}

function renderUsageGrid(usage) {
  if (!usage) return el("span", { class: "muted" }, "—");
  const fields = [
    ["Prompt", usage.prompt_tokens != null ? count(usage.prompt_tokens) : null],
    ["Completion", usage.completion_tokens != null ? count(usage.completion_tokens) : null],
    ["Cache read", usage.cache_read_tokens != null ? count(usage.cache_read_tokens) : null],
    ["Cache write", usage.cache_write_tokens != null ? count(usage.cache_write_tokens) : null],
    ["Context", usage.context_tokens != null && usage.context_window != null
      ? `${count(usage.context_tokens)} / ${count(usage.context_window)}`
      : (usage.context_tokens != null ? `${count(usage.context_tokens)} / —` : null)],
  ].filter(([, val]) => val !== null);

  if (!fields.length) return el("span", { class: "muted" }, "—");
  return el("dl", { class: "kv chat-traj-kv" },
    fields.flatMap(([label, val]) => [el("dt", {}, label), el("dd", { class: "mono" }, val)]));
}

const INSPECTOR_BODY_RENDERERS = Object.freeze({
  thinking: (row) => el("div", { class: "chat-tool-section" },
    el("div", { class: "chat-tool-label small muted" }, "Thinking"),
    el("pre", { class: "chat-tool-pre" }, row.raw?.text || "")),
  usage: (row) => el("div", { class: "chat-tool-section" },
    el("div", { class: "chat-tool-label small muted" }, "Usage"),
    renderUsageGrid(row.raw)),
  permission_request: (row) => el("div", { class: "chat-tool-section" },
    el("div", { class: "chat-tool-label small muted" }, "Approval request"),
    el("pre", { class: "chat-tool-pre mono" }, JSON.stringify(row.raw || {}, null, 2))),
  turn_started: (row) => (row.raw?.context_breakdown
    ? el("div", { class: "chat-tool-section" },
      el("div", { class: "chat-tool-label small muted" }, "Context breakdown"),
      el("pre", { class: "chat-tool-pre mono" }, JSON.stringify(row.raw.context_breakdown, null, 2)))
    : null),
  error: (row) => errorLine(row.raw?.message || row.title || "Turn error"),
});

function formatTurnUsageSummary(usage) {
  if (!usage) return "—";
  const parts = [];
  if (usage.prompt_tokens != null || usage.completion_tokens != null) {
    parts.push(tokenPair(usage.prompt_tokens, usage.completion_tokens));
  }
  if (usage.cache_read_tokens != null) {
    parts.push(`cache read ${count(usage.cache_read_tokens)}`);
  }
  if (usage.context_tokens != null && usage.context_window != null) {
    parts.push(`ctx ${count(usage.context_tokens)}/${count(usage.context_window)}`);
  }
  return parts.join(" · ") || "—";
}

function buildInspectorContent(row, onClose) {
  const closeBtn = el("button", {
    type: "button",
    class: "btn btn-sm chat-traj-close",
    "aria-label": "Close inspector",
  }, "×");
  closeBtn.addEventListener("click", onClose);

  const statusText = formatToolStatus(row.status);
  const exitCode = typeof row.toolEntry?.output?.exit_code === "number"
    ? row.toolEntry.output.exit_code
    : null;

  const metaPairs = [
    ["Turn", `Turn ${row.turnNumber}${row.turnModel ? ` · ${row.turnModel}` : ""}`],
    ["Timestamp", row.timestamp ? `${timeLabel(row.timestamp)} (${clockLabel(row.timestamp)})` : "—"],
    statusText ? ["Status", statusText] : null,
    exitCode !== null ? ["Exit code", String(exitCode)] : null,
    row.kind !== "usage" ? ["Turn usage", formatTurnUsageSummary(row.turnUsage)] : null,
  ].filter(Boolean);

  const detailBody = row.toolEntry
    ? renderToolDetail(row.toolEntry)
    : (INSPECTOR_BODY_RENDERERS[row.kind]?.(row) || null);

  return [
    el("div", { class: "chat-traj-inspector-head" },
      el("div", { class: "chat-traj-inspector-title-wrap" },
        el("span", { class: "place-tag mono" }, row.kind),
        el("span", { class: "chat-traj-inspector-title" }, row.title)),
      closeBtn),
    el("dl", { class: "kv chat-traj-kv" },
      metaPairs.flatMap(([k, v]) => [el("dt", {}, k), el("dd", { class: "mono" }, v)])),
    detailBody || el("p", { class: "hint" }, "No additional payload for this event."),
  ];
}

export function mountTrajectory() {
  let selectedKey = null;
  let lastSummaries = [];
  let rowsByKey = new Map();
  let buttonsByKey = new Map();
  const listPane = el("div", { class: "chat-traj-list" });
  const inspector = el("aside", {
    class: "chat-traj-inspector",
    "aria-label": "Event inspector",
    hidden: true,
  });
  const node = el("div", { class: "chat-traj" }, listPane, inspector);

  function syncSelection() {
    for (const [key, { btn, isError }] of buttonsByKey) {
      const selected = key === selectedKey;
      btn.setAttribute("aria-pressed", String(selected));
      btn.className = `chat-traj-row${selected ? " is-selected" : ""}${isError ? " is-error" : ""}`;
    }
    const selectedRow = selectedKey ? rowsByKey.get(selectedKey) : null;
    if (selectedRow) {
      inspector.hidden = false;
      inspector.replaceChildren(...buildInspectorContent(selectedRow, closeInspector));
      node.className = "chat-traj has-inspector";
    } else {
      selectedKey = null;
      inspector.hidden = true;
      inspector.replaceChildren();
      node.className = "chat-traj";
    }
  }

  function closeInspector() {
    selectedKey = null;
    syncSelection();
  }

  function render(turnSummaries) {
    lastSummaries = Array.isArray(turnSummaries) ? turnSummaries : [];
    rowsByKey = new Map();
    buttonsByKey = new Map();

    if (!lastSummaries.length) {
      inspector.hidden = true;
      inspector.replaceChildren();
      node.className = "chat-traj";
      listPane.replaceChildren(el("div", { class: "chat-empty" },
        el("h2", { class: "chat-empty-title" }, "No trajectory yet"),
        el("p", { class: "muted" }, "Events from each turn appear here as the agent works.")));
      return;
    }

    const groups = lastSummaries.map((summary, idx) => {
      const rows = buildTurnTrajectoryRows(summary, idx);
      for (const row of rows) rowsByKey.set(row.key, row);

      const headerMeta = [
        summary.model || "—",
        summary.startedAt ? timeLabel(summary.startedAt) : "—",
        summary.durationMs !== null ? durationLabel(summary.durationMs) : "—",
        summary.usage ? tokenPair(summary.usage.prompt_tokens, summary.usage.completion_tokens) : "—",
      ];

      const header = el("div", { class: "chat-traj-turn-head" },
        el("span", { class: "chat-traj-turn-num" }, `Turn ${idx + 1}`),
        el("span", { class: "chat-traj-turn-meta mono small muted" }, headerMeta.join(" · ")));

      const rowsContainer = rows.length
        ? el("div", { class: "chat-traj-rows" }, rows.map((row) => {
          const isSelected = row.key === selectedKey;
          const tone = row.isError ? "negative" : (statusTone(row.status) || "");
          const btn = el("button", {
            type: "button",
            class: `chat-traj-row${isSelected ? " is-selected" : ""}${row.isError ? " is-error" : ""}`,
            "aria-pressed": String(isSelected),
          },
            el("span", { class: "chat-traj-col-kind mono" },
              tone ? dot(tone) : null,
              row.kind),
            el("span", { class: "chat-traj-col-title" }, row.title));
          btn.addEventListener("click", () => {
            selectedKey = row.key;
            syncSelection();
          });
          buttonsByKey.set(row.key, { btn, isError: row.isError });
          return btn;
        }))
        : el("p", { class: "hint chat-traj-empty-turn" }, "No recorded events for this turn.");

      return el("section", { class: "chat-traj-group" }, header, rowsContainer);
    });

    const columnsHead = el("div", { class: "chat-traj-cols small muted", "aria-hidden": "true" },
      el("span", { class: "chat-traj-col-kind" }, "Kind"),
      el("span", { class: "chat-traj-col-title" }, "Title / Summary"));

    listPane.replaceChildren(columnsHead, ...groups);
    syncSelection();
  }

  return {
    node,
    update: render,
    reset() {
      selectedKey = null;
      render([]);
    },
  };
}
