// Pure turn state reducer (no DOM, no fetch/api, no timers, no notifications).

import { TURN_STATUS } from "./turn-status.js";
import { mergeUsage } from "./chat-metrics.js";
import { TEXT_BREAK_EVENT_KINDS, appendTextWithBreak } from "./tool-event.js";

export function createTurnRecord({
  conversationKey,
  turnId = null,
  interactionId = null,
  status = TURN_STATUS.RUNNING,
  lastSeq = -1,
  model = null,
  title = null,
  prompt = null,
  attachments = [],
  startedAt = Date.now(),
  approvals = [],
}) {
  return {
    conversationKey,
    turnId,
    interactionId,
    status,
    lastSeq,
    text: "",
    thinking: "",
    events: [],
    eventLog: [],
    approvals: approvals.map((item) => ({ ...item, decision: item.decision ?? null })),
    usage: null,
    contextBreakdown: null,
    startedAt,
    firstTokenAt: null,
    finishedAt: null,
    error: null,
    cancelling: false,
    model,
    resolvedModel: null,
    sessionEvent: null,
    title,
    prompt,
    attachments,
    insightsVersion: 0,
    needsParagraphBreak: false,
  };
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
  if (resolvedModel) record.resolvedModel = resolvedModel;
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

function isHistoricalApprovalReplay(entry, requestId, frameSeq) {
  if (!entry.authoritativePendingIds || entry.authoritativePendingIds.has(requestId)) {
    return false;
  }
  return isReplayedFrame(entry, frameSeq);
}

function applyPermissionRequest(entry, parsed, frameSeq, effects) {
  if (!parsed.request_id) return;
  const record = entry.record;
  entry.unseenPendingIds?.delete(parsed.request_id);

  const existing = record.approvals.find((item) => item.request_id === parsed.request_id);
  let newlyAddedPending = false;
  if (!existing) {
    const decision = isHistoricalApprovalReplay(entry, parsed.request_id, frameSeq) ? "decided" : null;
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

function recordEventLog(record, ev, frameSeq) {
  const receivedAt = Date.now();
  const seq = frameSeq ?? null;
  if (ev.kind === "thinking_delta") {
    if (typeof ev.text !== "string" || !ev.text) return;
    const prev = record.eventLog[record.eventLog.length - 1];
    if (prev && prev.kind === "thinking") {
      prev.text += ev.text;
      if (seq !== null) prev.seq = seq;
      return;
    }
    record.eventLog.push({ kind: "thinking", text: ev.text, seq, receivedAt });
    return;
  }
  if (ev.kind === "text_delta") return;
  record.eventLog.push({ ...ev, seq, receivedAt });
}

function applyKotoyoseEvent(entry, parsed, frameSeq, effects) {
  const record = entry.record;
  const kind = parsed.kind || parsed.type || "";
  if (TEXT_BREAK_EVENT_KINDS.has(kind) && record.text.length > 0) {
    record.needsParagraphBreak = true;
  }
  switch (kind) {
    case "turn_started":
      if (parsed.turn_id && !record.turnId) record.turnId = parsed.turn_id;
      if (parsed.interaction_id !== undefined && parsed.interaction_id !== null) {
        record.interactionId = parsed.interaction_id;
      }
      if (parsed.context_breakdown && typeof parsed.context_breakdown === "object") {
        record.contextBreakdown = parsed.context_breakdown;
      }
      recordEventLog(record, { ...parsed, kind: "turn_started" }, frameSeq);
      record.insightsVersion += 1;
      if (entry.cancelRequested && record.turnId) {
        effects.push({ type: "trigger_cancel" });
      }
      return;
    case "thinking_delta":
      if (typeof parsed.text === "string" && parsed.text) {
        record.thinking += parsed.text;
        recordEventLog(record, parsed, frameSeq);
        record.insightsVersion += 1;
        if (record.status === TURN_STATUS.AWAITING_APPROVAL && !isReplayedFrame(entry, frameSeq)) {
          record.status = TURN_STATUS.RUNNING;
        }
      }
      return;
    case "usage":
      record.usage = mergeUsage(record.usage, parsed);
      recordEventLog(record, parsed, frameSeq);
      record.insightsVersion += 1;
      return;
    case "permission_request":
      recordEventLog(record, parsed, frameSeq);
      record.insightsVersion += 1;
      applyPermissionRequest(entry, parsed, frameSeq, effects);
      return;
    default:
      record.events.push(parsed);
      recordEventLog(record, parsed, frameSeq);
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

  if (parsed.error?.code === "lagged" || parsed.kind === "lagged") {
    return { control: "lagged", effects: [] };
  }

  if (parsed.error) {
    record.cancelling = false;
    record.finishedAt = Date.now();
    record.insightsVersion += 1;
    if (parsed.error.code === "cancelled") {
      record.status = TURN_STATUS.STOPPED;
      record.error = null;
      entry.unread = false;
      return { control: "cancelled", effects: [] };
    }
    record.error = parsed.error.message || "Chat stream failed";
    record.status = TURN_STATUS.FAILED;
    recordEventLog(record, { kind: "error", message: record.error, code: parsed.error.code || null }, frame.id);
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

  const delta = parsed.choices?.[0]?.delta?.content;
  if (typeof delta === "string" && delta) {
    if (record.firstTokenAt === null) {
      record.firstTokenAt = Date.now();
    }
    record.text = appendTextWithBreak(record.text, delta, record.needsParagraphBreak);
    record.needsParagraphBreak = false;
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
