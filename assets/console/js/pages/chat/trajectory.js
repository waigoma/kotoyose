// Trajectory tab panel: chronological event list grouped by turn + detail inspector.
// Reuses Task 10's tool-event.js and tool-row.js (renderToolDetail -> diff-view.js) with incremental DOM updates.

import { dot, statusTone } from "../../components/badge.js";
import { errorLine } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { clockLabel, count, durationLabel, timeLabel, tokenPair } from "../../core/format.js";
import { toEpochMs } from "./chat-metrics.js";
import {
  extractToolHeaderDetail,
  finalizeToolEntryForTurnStatus,
  formatToolStatus,
  formatToolTitle,
  isEntryActive,
  isEntryFailed,
  isThinkingEvent,
  mergeToolEntry,
  normalizeToolEvent,
} from "./tool-event.js";
import { renderToolDetail } from "./tool-row.js";

/** Minimum elapsed gap (ms) between distinct call/result timestamps to treat as real execution time. */
export const MIN_TOOL_DURATION_MS = 10;

const TOOL_EVENT_KINDS = new Set([
  "tool_call",
  "tool_call_update",
  "tool_result",
  "subagent_progress",
]);

function extractExplicitDurationMs(payload) {
  if (!payload || typeof payload !== "object") return null;
  if (typeof payload.duration_ms === "number" && Number.isFinite(payload.duration_ms) && payload.duration_ms >= 0) {
    return payload.duration_ms;
  }
  const start = toEpochMs(payload.started_at);
  const end = toEpochMs(payload.ended_at ?? payload.finished_at);
  if (start !== null && end !== null && end >= start) {
    return end - start;
  }
  return null;
}

function extractOwnEventTimestamp(raw) {
  if (!raw || typeof raw !== "object") return null;
  return toEpochMs(
    raw.created_at
    ?? raw.ts
    ?? raw.timestamp
    ?? (raw.replayed ? null : raw.receivedAt),
  );
}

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

function summarizeToolRowTitle(toolEntry, fallbackKind) {
  const title = formatToolTitle(toolEntry) || fallbackKind;
  const detail = extractToolHeaderDetail(toolEntry);
  if (!detail) return title;
  const detailText = detail.type === "path" ? detail.name : detail.text;
  if (!detailText || detailText === title) return title;
  return `${title} — ${detailText}`;
}

function summarizeEventTitle(kind, payload, toolEntry) {
  if (TOOL_EVENT_KINDS.has(kind)) {
    return summarizeToolRowTitle(toolEntry, kind);
  }
  if (kind === "thinking") return summarizeThinking(payload?.text);
  if (kind === "turn_started") return "Turn started";
  if (kind === "permission_request") return payload?.title || payload?.tool_kind || "Approval requested";
  if (kind === "usage") return summarizeUsage(payload);
  if (kind === "error") return payload?.message || payload?.error || "Error";
  return payload?.title || payload?.summary || kind || "event";
}

/**
 * Build chronological Trajectory rows for one turn:
 * - Coalesces adjacent thinking_delta events into one thinking row
 * - Merges tool_call / tool_call_update / tool_result sharing the same id into ONE row
 *   carrying merged metadata, status, and elapsed duration.
 */
export function buildTurnTrajectoryRows(summary, turnIndex) {
  const rows = [];
  const toolRowsById = new Map();

  for (const raw of summary.events || []) {
    const ev = normalizeToolEvent(raw);
    const payload = extractRawPayload(raw);
    const kind = ev.eventKind;
    if (!kind || kind === "text_delta" || kind === "text_block_start") continue;

    const ownTimestamp = extractOwnEventTimestamp(raw);
    const timestamp = ownTimestamp ?? toEpochMs(raw?.receivedAt) ?? summary.startedAt;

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
        key: `t${turnIndex}-think-${rows.length}`,
        kind: "thinking",
        displayKind: "thinking",
        title: summarizeThinking(text),
        status: null,
        durationMs: null,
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

    if (TOOL_EVENT_KINDS.has(kind)) {
      const callKey = ev.id || null;
      const existing = callKey ? toolRowsById.get(callKey) : null;
      const merged = mergeToolEntry(existing?.toolEntry || {}, { ...ev, id: callKey });
      const explicitDurationMs = extractExplicitDurationMs(payload);
      const isFinished = kind === "tool_result" || !isEntryActive(merged);

      let durationMs = explicitDurationMs ?? existing?.durationMs ?? null;
      if (durationMs === null && existing && isFinished && existing.ownStartedAt !== null && ownTimestamp !== null) {
        const gap = ownTimestamp - existing.ownStartedAt;
        if (gap >= MIN_TOOL_DURATION_MS) durationMs = gap;
      }

      const displayKind = merged.toolKind || merged.kind || kind;
      const title = summarizeToolRowTitle(merged, kind);
      const rowStatus = merged.status || ev.status || null;
      const isError = isEntryFailed(merged);

      if (existing) {
        existing.toolEntry = merged;
        existing.displayKind = displayKind;
        existing.title = title;
        existing.status = rowStatus;
        existing.isError = isError;
        if (existing.ownStartedAt === null && ownTimestamp !== null) {
          existing.ownStartedAt = ownTimestamp;
        }
        existing.durationMs = durationMs;
        existing.raw = payload;
        continue;
      }

      const row = {
        key: callKey ? `t${turnIndex}-tool-${callKey}` : `t${turnIndex}-e${rows.length}`,
        kind: merged.kind || kind,
        displayKind,
        title,
        status: rowStatus,
        ownStartedAt: ownTimestamp,
        durationMs,
        isError,
        timestamp,
        toolEntry: merged,
        raw: payload,
        turnNumber: turnIndex + 1,
        turnModel: summary.model,
        turnUsage: summary.usage,
      };
      if (callKey) toolRowsById.set(callKey, row);
      rows.push(row);
      continue;
    }

    const rowStatus = ev.status || null;
    const isError = kind === "error";

    rows.push({
      key: `t${turnIndex}-${kind}-${rows.length}`,
      kind,
      displayKind: kind,
      title: summarizeEventTitle(kind, payload, null),
      status: rowStatus,
      durationMs: null,
      isError,
      timestamp,
      toolEntry: null,
      raw: payload,
      turnNumber: turnIndex + 1,
      turnModel: summary.model,
      turnUsage: summary.usage,
    });
  }

  if (summary.status) {
    for (const row of rows) {
      if (!row.toolEntry) continue;
      const finalized = finalizeToolEntryForTurnStatus(row.toolEntry, summary.status);
      if (finalized !== row.toolEntry) {
        row.toolEntry = finalized;
        row.status = finalized.status;
        row.isError = isEntryFailed(finalized);
      }
    }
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
  } else if (usage.context_tokens != null) {
    parts.push(`ctx ${count(usage.context_tokens)}`);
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
    row.durationMs !== null ? ["Duration", durationLabel(row.durationMs)] : null,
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
        el("span", { class: "place-tag mono" }, row.displayKind || row.kind),
        el("span", { class: "chat-traj-inspector-title" }, row.title)),
      closeBtn),
    el("dl", { class: "kv chat-traj-kv" },
      metaPairs.flatMap(([k, v]) => [el("dt", {}, k), el("dd", { class: "mono" }, v)])),
    detailBody || el("p", { class: "hint" }, "No additional payload for this event."),
  ];
}

function rowSignature(row) {
  const statusText = formatToolStatus(row.status) || "";
  const dur = row.durationMs !== null ? durationLabel(row.durationMs) : "";
  const outLen = typeof row.toolEntry?.output?.text === "string" ? row.toolEntry.output.text.length : 0;
  const diffLen = Array.isArray(row.toolEntry?.output?.diffs) ? row.toolEntry.output.diffs.length : 0;
  const textLen = typeof row.raw?.text === "string" ? row.raw.text.length : 0;
  return `${row.displayKind}|${row.title}|${statusText}|${dur}|${row.isError}|${outLen}|${diffLen}|${textLen}`;
}

function buildRowChildren(row) {
  const tone = row.isError ? "negative" : (statusTone(row.status) || "");
  const statusText = formatToolStatus(row.status);
  const metaParts = [
    statusText ? el("span", { class: "mono small muted" }, statusText) : null,
    row.durationMs !== null ? el("span", { class: "mono small muted" }, durationLabel(row.durationMs)) : null,
  ].filter(Boolean);

  return [
    el("span", { class: "chat-traj-col-kind mono" },
      tone ? dot(tone) : null,
      row.displayKind || row.kind),
    el("span", { class: "chat-traj-col-title" }, row.title),
    metaParts.length ? el("span", { class: "chat-traj-col-meta" }, metaParts) : null,
  ].filter(Boolean);
}

function formatTurnHeaderMeta(summary) {
  return [
    summary.model || "—",
    summary.startedAt ? timeLabel(summary.startedAt) : "—",
    summary.durationMs !== null ? durationLabel(summary.durationMs) : "—",
    summary.usage ? tokenPair(summary.usage.prompt_tokens, summary.usage.completion_tokens) : "—",
  ].join(" · ");
}

export function mountTrajectory() {
  let selectedKey = null;
  let lastInspectorSignature = null;
  let showingEmpty = false;
  let rowsByKey = new Map();
  let buttonsByKey = new Map();
  const groupCache = [];

  const columnsHead = el("div", { class: "chat-traj-cols small muted", "aria-hidden": "true" },
    el("span", { class: "chat-traj-col-kind" }, "Kind"),
    el("span", { class: "chat-traj-col-title" }, "Title / Summary"));
  const listPane = el("div", { class: "chat-traj-list" });
  const inspector = el("aside", {
    class: "chat-traj-inspector",
    "aria-label": "Event inspector",
    hidden: true,
  });
  const node = el("div", { class: "chat-traj" }, listPane, inspector);

  function syncSelection(forceInspector = false) {
    for (const [key, { btn, isError }] of buttonsByKey) {
      const selected = key === selectedKey;
      btn.setAttribute("aria-pressed", String(selected));
      btn.className = `chat-traj-row${selected ? " is-selected" : ""}${isError ? " is-error" : ""}`;
    }
    const selectedRow = selectedKey ? rowsByKey.get(selectedKey) : null;
    if (selectedRow) {
      const sig = `${selectedRow.key}:${rowSignature(selectedRow)}`;
      inspector.hidden = false;
      node.className = "chat-traj has-inspector";
      if (forceInspector || sig !== lastInspectorSignature) {
        lastInspectorSignature = sig;
        inspector.replaceChildren(...buildInspectorContent(selectedRow, closeInspector));
      }
    } else {
      selectedKey = null;
      lastInspectorSignature = null;
      inspector.hidden = true;
      inspector.replaceChildren();
      node.className = "chat-traj";
    }
  }

  function closeInspector() {
    selectedKey = null;
    syncSelection(true);
  }

  function ensureGroup(idx) {
    if (groupCache[idx]) return groupCache[idx];
    const headerMetaEl = el("span", { class: "chat-traj-turn-meta mono small muted" });
    const header = el("div", { class: "chat-traj-turn-head" },
      el("span", { class: "chat-traj-turn-num" }, `Turn ${idx + 1}`),
      headerMetaEl);
    const rowsWrap = el("div", { class: "chat-traj-rows" });
    const emptyEl = el("p", { class: "hint chat-traj-empty-turn", hidden: true }, "No recorded events for this turn.");
    const section = el("section", { class: "chat-traj-group" }, header, rowsWrap, emptyEl);
    const group = {
      section,
      headerMetaEl,
      lastHeaderMeta: null,
      rowsWrap,
      emptyEl,
      rowEntries: new Map(),
    };
    groupCache[idx] = group;
    listPane.append(section);
    return group;
  }

  function render(turnSummaries) {
    const summaries = Array.isArray(turnSummaries) ? turnSummaries : [];
    const scrollTop = listPane.scrollTop;

    if (!summaries.length) {
      rowsByKey.clear();
      buttonsByKey.clear();
      groupCache.length = 0;
      selectedKey = null;
      lastInspectorSignature = null;
      inspector.hidden = true;
      inspector.replaceChildren();
      node.className = "chat-traj";
      if (!showingEmpty) {
        showingEmpty = true;
        listPane.replaceChildren(el("div", { class: "chat-empty" },
          el("h2", { class: "chat-empty-title" }, "No trajectory yet"),
          el("p", { class: "muted" }, "Events from each turn appear here as the agent works.")));
      }
      return;
    }

    if (showingEmpty || !listPane.children.length || listPane.children[0] !== columnsHead) {
      showingEmpty = false;
      groupCache.length = 0;
      listPane.replaceChildren(columnsHead);
    }

    // Remove trailing groups if turn list shrunk
    while (groupCache.length > summaries.length) {
      const removed = groupCache.pop();
      removed.section.remove();
    }

    rowsByKey = new Map();
    buttonsByKey = new Map();

    summaries.forEach((summary, idx) => {
      const group = ensureGroup(idx);
      const headerText = formatTurnHeaderMeta(summary);
      if (headerText !== group.lastHeaderMeta) {
        group.lastHeaderMeta = headerText;
        group.headerMetaEl.textContent = headerText;
      }

      const rows = buildTurnTrajectoryRows(summary, idx);
      const activeKeys = new Set();

      group.emptyEl.hidden = rows.length > 0;
      group.rowsWrap.hidden = rows.length === 0;

      for (const row of rows) {
        rowsByKey.set(row.key, row);
        activeKeys.add(row.key);
        const sig = rowSignature(row);
        const existing = group.rowEntries.get(row.key);
        if (existing) {
          if (existing.signature !== sig) {
            existing.signature = sig;
            existing.btn.replaceChildren(...buildRowChildren(row));
          }
          existing.isError = row.isError;
          buttonsByKey.set(row.key, { btn: existing.btn, isError: row.isError });
        } else {
          const isSelected = row.key === selectedKey;
          const btn = el("button", {
            type: "button",
            class: `chat-traj-row${isSelected ? " is-selected" : ""}${row.isError ? " is-error" : ""}`,
            "aria-pressed": String(isSelected),
          }, ...buildRowChildren(row));
          const key = row.key;
          btn.addEventListener("click", () => {
            selectedKey = key;
            syncSelection(true);
          });
          group.rowsWrap.append(btn);
          group.rowEntries.set(key, { btn, signature: sig, isError: row.isError });
          buttonsByKey.set(key, { btn, isError: row.isError });
        }
      }

      for (const [oldKey, entry] of [...group.rowEntries.entries()]) {
        if (!activeKeys.has(oldKey)) {
          entry.btn.remove();
          group.rowEntries.delete(oldKey);
        }
      }
    });

    listPane.scrollTop = scrollTop;
    syncSelection(false);
  }

  return {
    node,
    update: render,
    reset() {
      selectedKey = null;
      lastInspectorSignature = null;
      showingEmpty = false;
      groupCache.length = 0;
      render([]);
    },
  };
}
