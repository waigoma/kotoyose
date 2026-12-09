// Pure turn state reducer (no DOM, no fetch/api, no timers, no notifications).

import { sameTurnMetrics } from "../../core/turn-metrics-model.js";
import { TURN_STATUS, isCancelledError } from "./turn-status.js";
import { mergeUsage } from "./chat-metrics.js";
import {
  createTextBlockState,
  markTextBlockStart,
  appendConversationText,
  trajectoryRowCategory,
} from "./tool-event.js";

/** Precedence for deriving `resolvedModel`: header > first differing chunk > turns list. */
const RESOLVED_MODEL_PRIORITY = Object.freeze({
  list: 1,
  chunk: 2,
  header: 3,
});

function setResolvedModel(record, model, source) {
  const candidate = typeof model === "string" ? model.trim() : "";
  if (!candidate) return false;
  const nextPriority = RESOLVED_MODEL_PRIORITY[source] || 0;
  const currentPriority = RESOLVED_MODEL_PRIORITY[record._resolvedModelSource] || 0;
  if (record.resolvedModel && nextPriority <= currentPriority) return false;
  const changed = record.resolvedModel !== candidate;
  record.resolvedModel = candidate;
  record._resolvedModelSource = source;
  if (changed) record.insightsVersion += 1;
  return changed;
}

export function createTurnRecord({
  conversationKey,
  turnId = null,
  interactionId = null,
  status = TURN_STATUS.RUNNING,
  lastSeq = -1,
  model = null,
  project = null,
  title = null,
  prompt = null,
  attachments = [],
  startedAt = Date.now(),
  approvals = [],
  turnOrigin = null,
  wakeNotices = null,
}) {
  return {
    conversationKey,
    turnId,
    interactionId,
    status,
    lastSeq,
    text: "",
    textBlock: createTextBlockState(),
    hasExplicitTextBlocks: false,
    afterToolCall: false,
    project,
    thinking: "",
    events: [],
    eventLog: [],
    approvals: approvals.map((item) => ({ ...item, decision: item.decision ?? null })),
    usage: null,
    contextBreakdown: null,
    startedAt,
    firstTokenAt: null,
    metrics: null,
    finishedAt: null,
    error: null,
    cancelling: false,
    model,
    requestedModel: null,
    isPool: false,
    resolvedModel: null,
    _resolvedModelSource: null,
    sessionEvent: null,
    title,
    prompt,
    attachments,
    turnOrigin: turnOrigin ?? null,
    wakeNotices: Array.isArray(wakeNotices) ? wakeNotices : null,
    insightsVersion: 0,
  };
}

/** Apply metadata from a `GET /admin/chat/turns` list item. */
export function applyTurnListItem(record, item) {
  if (!record || !item || typeof item !== "object") return false;
  let changed = false;
  if (item.metrics && !sameTurnMetrics(item.metrics, record.metrics)) {
    record.metrics = item.metrics;
    record.insightsVersion += 1;
    changed = true;
  }
  if (typeof item.requested_pool === "string" && item.requested_pool.trim()) {
    const req = item.requested_pool.trim();
    record.isPool = true;
    record.requestedModel = req;
    if (!record.model || record.model === record.resolvedModel) {
      if (record.model !== req) changed = true;
      record.model = req;
    }
  }
  if (typeof item.resolved_model === "string" && item.resolved_model.trim()) {
    if (setResolvedModel(record, item.resolved_model, "list")) changed = true;
  }
  if (!record.model && typeof item.model === "string" && item.model.trim()) {
    record.model = item.model.trim();
    changed = true;
  }
  if (typeof item.turn_origin === "string" && item.turn_origin.trim()) {
    const nextOrigin = item.turn_origin.trim();
    if (record.turnOrigin !== nextOrigin) {
      record.turnOrigin = nextOrigin;
      changed = true;
    }
  }
  if (Array.isArray(item.wake_notices)) {
    const prevSig = record.wakeNotices ? JSON.stringify(record.wakeNotices) : null;
    const nextSig = JSON.stringify(item.wake_notices);
    if (prevSig !== nextSig) {
      record.wakeNotices = item.wake_notices;
      changed = true;
    }
  }
  return changed;
}

export function mergeApprovals(entry, pendingApprovals = [], snapshotSeq = null) {
  const record = entry.record;
  const list = Array.isArray(pendingApprovals) ? pendingApprovals : [];
  const pendingSet = new Set(list.map((item) => item?.request_id).filter(Boolean));
  const existingIds = new Set(record.approvals.map((item) => item?.request_id).filter(Boolean));
  entry.authoritativePendingIds = pendingSet;
  entry.snapshotSeq = typeof snapshotSeq === "number" && Number.isFinite(snapshotSeq) ? snapshotSeq : null;

  for (const existing of record.approvals) {
    if (!existing.decision && !pendingSet.has(existing.request_id)) {
      existing.decision = "decided";
    }
  }
  for (const item of list) {
    if (!item?.request_id) continue;
    if (!existingIds.has(item.request_id)) {
      record.approvals.push({ ...item, decision: item.decision ?? null });
    }
  }
  return { pendingSet, existingIds };
}

export function trackReplayApprovals(entry, pendingApprovals = [], snapshotSeq = null) {
  const { pendingSet, existingIds } = mergeApprovals(entry, pendingApprovals, snapshotSeq);
  entry.unseenPendingIds = entry.record.lastSeq < 0
    ? new Set(pendingSet)
    : new Set([...pendingSet].filter((id) => !existingIds.has(id)));
}

export function applyResponseHeaders(entry, response) {
  const record = entry.record;
  const turnId = response.headers?.get?.("x-kotoyose-turn-id");
  if (turnId && !record.turnId) record.turnId = turnId;
  const resolvedModel = response.headers?.get?.("x-resolved-model");
  if (resolvedModel) setResolvedModel(record, resolvedModel, "header");
  const sessionEvent = response.headers?.get?.("x-session-event");
  if (sessionEvent) record.sessionEvent = sessionEvent;
  if (entry.cancelRequested && record.turnId) {
    return [{ type: "trigger_cancel" }];
  }
  return [];
}

function isReplayedFrame(entry, frameSeq) {
  if (entry.snapshotSeq !== null && frameSeq !== null && frameSeq !== undefined) {
    return frameSeq <= entry.snapshotSeq;
  }
  return Boolean(entry.unseenPendingIds && entry.unseenPendingIds.size > 0);
}

function applyPermissionRequest(entry, parsed, frameSeq, effects) {
  if (!parsed.request_id) return;
  const record = entry.record;
  entry.unseenPendingIds?.delete(parsed.request_id);

  const existing = record.approvals.find((item) => item.request_id === parsed.request_id);
  let newlyAddedPending = false;
  if (!existing) {
    // Snapshot pending requests are already in the list. An unseen replayed request has been decided.
    const decision = entry.authoritativePendingIds && isReplayedFrame(entry, frameSeq) ? "decided" : null;
    record.approvals.push({ ...parsed, decision });
    newlyAddedPending = decision === null;
  }

  if (record.approvals.some((item) => !item.decision)) {
    record.status = TURN_STATUS.AWAITING_APPROVAL;
    if (newlyAddedPending && !isReplayedFrame(entry, frameSeq)) {
      effects.push({
        type: "notify_approval",
        requestId: parsed.request_id,
        title: parsed.title || parsed.tool_kind || "",
      });
    }
  }
}

function recordEventLog(entry, ev, frameSeq) {
  const category = trajectoryRowCategory(ev?.kind);
  if (!category) return;
  const record = entry.record;
  const receivedAt = Date.now();
  const replayed = isReplayedFrame(entry, frameSeq);
  const seq = frameSeq ?? null;
  if (category === "thinking") {
    if (typeof ev.text !== "string" || !ev.text) return;
    const prev = record.eventLog[record.eventLog.length - 1];
    if (prev && prev.kind === "thinking") {
      prev.text += ev.text;
      if (seq !== null) prev.seq = seq;
      return;
    }
    record.eventLog.push({ kind: "thinking", text: ev.text, seq, receivedAt, replayed });
    return;
  }
  record.eventLog.push({ ...ev, seq, receivedAt, replayed });
}

function applyKotoyoseEvent(entry, parsed, frameSeq, effects) {
  const record = entry.record;
  const kind = parsed.kind || parsed.type || "";
  switch (kind) {
    case "run_target":
      record.runTarget = parsed;
      return;
    case "turn_started":
      if (parsed.turn_id && !record.turnId) record.turnId = parsed.turn_id;
      if (parsed.interaction_id !== undefined && parsed.interaction_id !== null) {
        record.interactionId = parsed.interaction_id;
      }
      if (typeof parsed.requested === "string" && parsed.requested.trim()) {
        const requested = parsed.requested.trim();
        record.isPool = true;
        record.requestedModel = requested;
        record.model = requested;
      }
      if (parsed.context_breakdown && typeof parsed.context_breakdown === "object") {
        record.contextBreakdown = parsed.context_breakdown;
      }
      if (typeof parsed.turn_origin === "string" && parsed.turn_origin.trim()) {
        record.turnOrigin = parsed.turn_origin.trim();
      }
      if (Array.isArray(parsed.wake_notices)) {
        record.wakeNotices = parsed.wake_notices;
      }
      record.insightsVersion += 1;
      if (entry.cancelRequested && record.turnId) {
        effects.push({ type: "trigger_cancel" });
      }
      return;
    case "text_block_start":
      record.hasExplicitTextBlocks = true;
      record.textBlock = markTextBlockStart(record.textBlock);
      return;
    case "thinking_delta":
      if (typeof parsed.text === "string" && parsed.text) {
        record.firstTokenAt ??= Date.now();
        record.thinking += parsed.text;
        recordEventLog(entry, parsed, frameSeq);
        record.insightsVersion += 1;
        if (record.status === TURN_STATUS.AWAITING_APPROVAL && !isReplayedFrame(entry, frameSeq)) {
          record.status = TURN_STATUS.RUNNING;
        }
      }
      return;
    case "usage":
      record.usage = mergeUsage(record.usage, parsed);
      recordEventLog(entry, parsed, frameSeq);
      record.insightsVersion += 1;
      return;
    case "permission_request":
      recordEventLog(entry, parsed, frameSeq);
      record.insightsVersion += 1;
      applyPermissionRequest(entry, parsed, frameSeq, effects);
      return;
    default:
      if (kind === "tool_call") record.firstTokenAt ??= Date.now();
      if (kind === "tool_call" || kind === "tool_call_update") record.afterToolCall = true;
      record.events.push(parsed);
      recordEventLog(entry, parsed, frameSeq);
      record.insightsVersion += 1;
      return;
  }
}

export function applyTurnFrame(entry, frame) {
  const record = entry.record;
  if (frame.id !== null && frame.id !== undefined) {
    if (frame.id <= record.lastSeq) return { control: "duplicate", effects: [] };
    record.lastSeq = frame.id;
  }

  const raw = frame.data;
  if (!raw) return { control: "ok", effects: [] };
  if (raw === "[DONE]") return { control: "done", effects: [] };

  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { control: "ok", effects: [] };
  }


  if (parsed.metrics) {
    record.metrics = parsed.metrics;
    record.insightsVersion += 1;
  }

  if (parsed.error) {
    record.cancelling = false;
    record.finishedAt = Date.now();
    record.insightsVersion += 1;
    if (isCancelledError(parsed.error)) {
      record.status = TURN_STATUS.STOPPED;
      record.error = null;
      entry.unread = false;
      recordEventLog(
        entry,
        { kind: "error", message: parsed.error.message || "turn cancelled", code: parsed.error.code || "cancelled" },
        frame.id,
      );
      return { control: "cancelled", effects: [] };
    }
    record.error = parsed.error.message || "Chat stream failed";
    record.status = TURN_STATUS.FAILED;
    recordEventLog(entry, { kind: "error", message: record.error, code: parsed.error.code || null }, frame.id);
    return {
      control: "error",
      effects: [{ type: "notify_failed", message: record.error }],
    };
  }

  const effects = [];
  if (parsed.object === "kotoyose.event" || frame.event === "kotoyose") {
    applyKotoyoseEvent(entry, parsed, frame.id, effects);
    return { control: "ok", effects };
  }

  const chunkModel = typeof parsed.model === "string" && parsed.model.trim() ? parsed.model.trim() : null;
  if (chunkModel) {
    const requestedName = record.requestedModel || record.model || null;
    if (requestedName && chunkModel !== requestedName) {
      setResolvedModel(record, chunkModel, "chunk");
    } else if (!record.model) {
      record.model = chunkModel;
    }
  }

  const delta = parsed.choices?.[0]?.delta?.content;
  if (typeof delta === "string" && delta) {
    if (record.firstTokenAt === null) {
      record.firstTokenAt = Date.now();
    }
    const block = parsed.choices[0].delta.block ?? parsed.choices[0].delta.block_id;
    record.textBlock = appendConversationText(record.textBlock, delta, block, record);
    record.afterToolCall = false;
    record.text = record.textBlock.text;
    if (record.status === TURN_STATUS.AWAITING_APPROVAL && !isReplayedFrame(entry, frame.id)) {
      record.status = TURN_STATUS.RUNNING;
    }
  }
  if (parsed.usage) {
    record.usage = mergeUsage(record.usage, parsed.usage);
    record.insightsVersion += 1;
  }
  return { control: "ok", effects };
}

export function applyRecordCompleted(entry, targetStatus) {
  const record = entry.record;
  record.finishedAt = Date.now();
  record.cancelling = false;
  record.status = targetStatus;
  record.insightsVersion += 1;
  entry.unread = targetStatus === TURN_STATUS.DONE_UNREAD;
}

export function applyRecordFailed(entry, message, { markUnread }) {
  const record = entry.record;
  record.error = message;
  record.status = TURN_STATUS.FAILED;
  record.cancelling = false;
  record.finishedAt = Date.now();
  record.insightsVersion += 1;
  entry.unread = markUnread;
}
