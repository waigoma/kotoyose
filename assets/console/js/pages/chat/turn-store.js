// Console turn store: owns detached turn lifecycle, SSE frame state, reconnects, and status notifications.
// Pure state module (no DOM access, no direct fetch): delegates HTTP to core/api.js and notifications to ./notifications.js.

import { api } from "../../core/api.js";
import { readSseStream } from "./sse.js";
import { notifications } from "./notifications.js";
import { TURN_STATUS, TURN_STATUS_META, isLiveTurnStatus } from "./turn-status.js";

export { TURN_STATUS, TURN_STATUS_META, isLiveTurnStatus };

const RECONNECT_DELAYS_MS = [0, 50, 200, 500, 1000];
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const entries = new Map();
const conversationListeners = new Map();
const statusListeners = new Set();
let openConversationKey = null;
let lastStatusSnapshot = new Map();

function createRecord({
  conversationKey,
  turnId = null,
  interactionId = null,
  status = TURN_STATUS.RUNNING,
  lastSeq = -1,
  model = null,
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
    approvals: approvals.map((item) => ({ ...item, decision: item.decision ?? null })),
    usage: null,
    contextBreakdown: null,
    startedAt,
    firstTokenAt: null,
    finishedAt: null,
    error: null,
    model,
    resolvedModel: null,
    sessionEvent: null,
    prompt,
    attachments,
  };
}

function isOpenAndVisible(conversationKey) {
  return Boolean(conversationKey && openConversationKey === conversationKey && !notifications.isHidden());
}

function notifyConversation(conversationKey) {
  const entry = entries.get(conversationKey);
  const listeners = conversationListeners.get(conversationKey);
  if (!entry || !listeners || !listeners.size) return;
  for (const listener of [...listeners]) {
    listener(entry.record);
  }
}

function computeStatuses() {
  const next = new Map();
  for (const [key, entry] of entries) {
    const { status } = entry.record;
    if (isLiveTurnStatus(status)) {
      next.set(key, status);
    } else if (entry.unread && TURN_STATUS_META[status]?.badge) {
      next.set(key, status);
    }
  }
  return next;
}

function statusesEqual(a, b) {
  if (a.size !== b.size) return false;
  for (const [key, val] of a) {
    if (b.get(key) !== val) return false;
  }
  return true;
}

function emitStatusIfChanged() {
  const next = computeStatuses();
  if (statusesEqual(lastStatusSnapshot, next)) return;
  lastStatusSnapshot = next;
  for (const listener of [...statusListeners]) {
    listener(new Map(next));
  }
}

function emitAll(conversationKey) {
  notifyConversation(conversationKey);
  emitStatusIfChanged();
}

function maybeNotifyBackground(entry, title, body, tag) {
  if (isOpenAndVisible(entry.record.conversationKey)) return;
  notifications.show(title, { body, tag });
}

function mergeApprovals(record, pendingApprovals = []) {
  for (const item of pendingApprovals) {
    if (!item?.request_id) continue;
    if (!record.approvals.some((existing) => existing.request_id === item.request_id)) {
      record.approvals.push({ ...item, decision: item.decision ?? null });
    }
  }
}

function triggerCancel(entry) {
  const turnId = entry.record.turnId;
  if (!turnId || entry.cancelSent) return;
  entry.cancelSent = true;
  entry.cancelRequested = false;
  void api.cancelTurn(turnId).catch(() => {
    entry.cancelSent = false;
  });
}

function handleKotoyoseEvent(entry, parsed) {
  const record = entry.record;
  switch (parsed.kind) {
    case "turn_started":
      if (parsed.turn_id && !record.turnId) record.turnId = parsed.turn_id;
      if (parsed.interaction_id !== undefined && parsed.interaction_id !== null) {
        record.interactionId = parsed.interaction_id;
      }
      if (parsed.context_breakdown) record.contextBreakdown = parsed.context_breakdown;
      if (entry.cancelRequested && record.turnId) triggerCancel(entry);
      return;
    case "thinking_delta":
      if (typeof parsed.text === "string" && parsed.text) {
        record.thinking += parsed.text;
        if (record.status === TURN_STATUS.AWAITING_APPROVAL) {
          record.status = TURN_STATUS.RUNNING;
        }
      }
      return;
    case "usage":
      record.usage = { ...parsed };
      return;
    case "permission_request":
      if (parsed.request_id) {
        const existed = record.approvals.some((item) => item.request_id === parsed.request_id);
        if (!existed) {
          record.approvals.push({ ...parsed, decision: null });
        }
        if (record.approvals.some((item) => !item.decision)) {
          const wasAwaiting = record.status === TURN_STATUS.AWAITING_APPROVAL;
          record.status = TURN_STATUS.AWAITING_APPROVAL;
          if (!wasAwaiting) {
            maybeNotifyBackground(
              entry,
              "Approval required",
              parsed.title || record.conversationKey,
              `approval:${parsed.request_id}`,
            );
          }
        }
      }
      return;
    default:
      record.events.push(parsed);
      return;
  }
}

function applyFrame(entry, frame) {
  const record = entry.record;
  if (frame.id !== null && frame.id !== undefined) {
    if (frame.id <= record.lastSeq) return { control: "duplicate" };
    record.lastSeq = frame.id;
  }

  const raw = frame.data;
  if (!raw) return { control: "ok" };
  if (raw === "[DONE]") return { control: "done" };

  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { control: "ok" };
  }

  if (parsed.error?.code === "lagged" || parsed.kind === "lagged") {
    return { control: "lagged" };
  }
  if (parsed.error) {
    record.error = parsed.error.message || "Chat stream failed";
    record.status = TURN_STATUS.FAILED;
    record.finishedAt = Date.now();
    entry.unread = true;
    maybeNotifyBackground(
      entry,
      "Turn failed",
      record.error,
      `failed:${record.turnId || record.conversationKey}`,
    );
    return { control: "error" };
  }

  if (parsed.object === "kotoyose.event" || frame.event === "kotoyose") {
    handleKotoyoseEvent(entry, parsed);
    return { control: "ok" };
  }

  const delta = parsed.choices?.[0]?.delta?.content;
  if (typeof delta === "string" && delta) {
    if (record.firstTokenAt === null) record.firstTokenAt = Date.now();
    record.text += delta;
    if (record.status === TURN_STATUS.AWAITING_APPROVAL) {
      record.status = TURN_STATUS.RUNNING;
    }
  }
  if (parsed.usage) record.usage = parsed.usage;
  return { control: "ok" };
}

function applyResponseHeaders(entry, response) {
  const record = entry.record;
  const turnId = response.headers?.get?.("x-kotoyose-turn-id");
  if (turnId && !record.turnId) record.turnId = turnId;
  const resolvedModel = response.headers?.get?.("x-resolved-model");
  if (resolvedModel) record.resolvedModel = resolvedModel;
  const sessionEvent = response.headers?.get?.("x-session-event");
  if (sessionEvent) record.sessionEvent = sessionEvent;
  if (entry.cancelRequested && record.turnId) triggerCancel(entry);
}

function finalizeCompleted(entry) {
  const record = entry.record;
  record.finishedAt = Date.now();
  const visible = isOpenAndVisible(record.conversationKey);
  record.status = visible ? TURN_STATUS.COMPLETED : TURN_STATUS.DONE_UNREAD;
  entry.unread = !visible;
  if (!visible) {
    const preview = (record.text || "").trim().slice(0, 140) || record.conversationKey;
    maybeNotifyBackground(
      entry,
      "Reply ready",
      preview,
      `done:${record.turnId || record.conversationKey}`,
    );
  }
  emitAll(record.conversationKey);
}

function finalizeFailed(entry, err) {
  const record = entry.record;
  record.error = err?.message || String(err);
  record.status = TURN_STATUS.FAILED;
  record.finishedAt = Date.now();
  entry.unread = true;
  maybeNotifyBackground(
    entry,
    "Turn failed",
    record.error,
    `failed:${record.turnId || record.conversationKey}`,
  );
  emitAll(record.conversationKey);
}

async function runStreamLoop(entry, openInitialResponse) {
  entry.streaming = true;
  let nextSource = openInitialResponse ? "start" : "attach";
  let retries = 0;

  try {
    while (!entry.controller.signal.aborted) {
      let response;
      try {
        response = nextSource === "attach"
          ? await api.attachTurn(entry.record.turnId, entry.record.lastSeq, entry.controller.signal)
          : await openInitialResponse(entry.controller.signal);
      } catch (err) {
        if (err?.name === "AbortError" || entry.controller.signal.aborted) return;
        const nonRetryable = !entry.record.turnId || err?.status === 404 || err?.status === 409 || err?.status === 400;
        if (nonRetryable || retries >= RECONNECT_DELAYS_MS.length) {
          finalizeFailed(entry, err);
          return;
        }
        await delay(RECONNECT_DELAYS_MS[retries++]);
        nextSource = "attach";
        continue;
      }

      applyResponseHeaders(entry, response);
      emitAll(entry.record.conversationKey);

      let outcome = "eof";
      try {
        await readSseStream(response, (frame) => {
          const result = applyFrame(entry, frame);
          if (result.control === "duplicate") return true;
          if (result.control === "done" || result.control === "lagged" || result.control === "error") {
            outcome = result.control;
            emitAll(entry.record.conversationKey);
            return false;
          }
          emitAll(entry.record.conversationKey);
          return true;
        });
      } catch (err) {
        if (err?.name === "AbortError" || entry.controller.signal.aborted) return;
        if (!entry.record.turnId || retries >= RECONNECT_DELAYS_MS.length) {
          finalizeFailed(entry, err);
          return;
        }
        await delay(RECONNECT_DELAYS_MS[retries++]);
        nextSource = "attach";
        continue;
      }

      if (outcome === "done") {
        finalizeCompleted(entry);
        return;
      }
      if (outcome === "error") {
        emitAll(entry.record.conversationKey);
        return;
      }
      if (outcome === "lagged") {
        if (!entry.record.turnId) {
          finalizeFailed(entry, new Error("Stream lagged"));
          return;
        }
        nextSource = "attach";
        retries = 0;
        continue;
      }
      // Unexpected EOF before [DONE]: if we have a turnId, reconnect; otherwise treat legacy mock EOF as completed.
      if (entry.record.turnId && retries < RECONNECT_DELAYS_MS.length) {
        await delay(RECONNECT_DELAYS_MS[retries++]);
        nextSource = "attach";
        continue;
      }
      finalizeCompleted(entry);
      return;
    }
  } finally {
    entry.streaming = false;
  }
}

export const turnStore = {
  start({ conversationKey, body, prompt = null, attachments = [] }) {
    if (!conversationKey) throw new Error("conversationKey is required");
    const existing = entries.get(conversationKey);
    if (existing && isLiveTurnStatus(existing.record.status)) {
      throw new Error("A turn is already running for this conversation");
    }
    notifications.requestPermissionOnce();

    const record = createRecord({
      conversationKey,
      model: body?.model || null,
      prompt,
      attachments,
    });
    const entry = {
      record,
      unread: false,
      controller: new AbortController(),
      streaming: false,
      cancelRequested: false,
      cancelSent: false,
      donePromise: null,
    };
    entries.set(conversationKey, entry);
    emitAll(conversationKey);

    entry.donePromise = runStreamLoop(
      entry,
      (signal) => api.chatStream(body, { conversationKey, events: true, approvals: true, signal }),
    );
    return record;
  },

  attach({ conversationKey, turnId, afterSeq = null }) {
    if (!conversationKey || !turnId) throw new Error("conversationKey and turnId are required");
    const existing = entries.get(conversationKey);
    if (existing && existing.record.turnId === turnId && existing.streaming) {
      return existing.record;
    }

    const effectiveSeq = afterSeq !== null && afterSeq !== undefined
      ? afterSeq
      : (existing?.record.turnId === turnId ? existing.record.lastSeq : -1);

    const record = existing && existing.record.turnId === turnId
      ? existing.record
      : createRecord({ conversationKey, turnId, lastSeq: effectiveSeq });
    record.lastSeq = effectiveSeq;

    const entry = existing && existing.record.turnId === turnId
      ? existing
      : {
          record,
          unread: false,
          controller: new AbortController(),
          streaming: false,
          cancelRequested: false,
          cancelSent: false,
          donePromise: null,
        };
    if (entry.controller.signal.aborted) {
      entry.controller = new AbortController();
    }
    entries.set(conversationKey, entry);
    emitAll(conversationKey);

    entry.donePromise = runStreamLoop(entry, null);
    return record;
  },

  get(conversationKey) {
    return entries.get(conversationKey)?.record || null;
  },

  subscribe(conversationKey, listener) {
    let set = conversationListeners.get(conversationKey);
    if (!set) {
      set = new Set();
      conversationListeners.set(conversationKey, set);
    }
    set.add(listener);
    return () => {
      set.delete(listener);
      if (set.size === 0) conversationListeners.delete(conversationKey);
    };
  },

  async stop(conversationKey) {
    const entry = entries.get(conversationKey);
    if (!entry || !isLiveTurnStatus(entry.record.status)) return { cancelled: false };
    entry.cancelRequested = true;
    if (!entry.record.turnId) return { cancelled: true, pending: true };
    entry.cancelSent = true;
    entry.cancelRequested = false;
    return api.cancelTurn(entry.record.turnId);
  },

  statuses() {
    return computeStatuses();
  },

  markRead(conversationKey) {
    const entry = entries.get(conversationKey);
    if (!entry) return;
    let changed = false;
    if (entry.unread) {
      entry.unread = false;
      changed = true;
    }
    if (entry.record.status === TURN_STATUS.DONE_UNREAD) {
      entry.record.status = TURN_STATUS.COMPLETED;
      changed = true;
    }
    if (changed) emitAll(conversationKey);
  },

  onStatusChange(listener) {
    statusListeners.add(listener);
    return () => { statusListeners.delete(listener); };
  },

  setOpenConversation(conversationKey) {
    openConversationKey = conversationKey || null;
    if (openConversationKey) this.markRead(openConversationKey);
  },

  async decideApproval(conversationKey, requestId, decision) {
    await api.decideChatApproval(requestId, decision);
    const entry = entries.get(conversationKey);
    if (!entry) return;
    const item = entry.record.approvals.find((a) => a.request_id === requestId);
    if (item) item.decision = decision;
    if (
      entry.record.status === TURN_STATUS.AWAITING_APPROVAL
      && entry.record.approvals.every((a) => Boolean(a.decision))
    ) {
      entry.record.status = TURN_STATUS.RUNNING;
    }
    emitAll(conversationKey);
  },

  async syncActiveTurns() {
    if (typeof api.chatTurns !== "function") return [];
    let res;
    try {
      res = await api.chatTurns();
    } catch {
      return [];
    }
    const turns = Array.isArray(res?.turns) ? res.turns : [];
    for (const item of turns) {
      const key = item.conversation_key;
      if (!key) continue;
      const existing = entries.get(key);
      if (item.status === TURN_STATUS.RUNNING || item.status === TURN_STATUS.AWAITING_APPROVAL) {
        if (!existing || existing.record.turnId !== item.turn_id) {
          const record = createRecord({
            conversationKey: key,
            turnId: item.turn_id,
            interactionId: item.interaction_id ?? null,
            status: item.status,
            lastSeq: -1,
            model: item.model ?? null,
            startedAt: item.started_at ?? Date.now(),
            approvals: item.pending_approvals || [],
          });
          entries.set(key, {
            record,
            unread: false,
            controller: new AbortController(),
            streaming: false,
            cancelRequested: false,
            cancelSent: false,
            donePromise: null,
          });
        } else {
          existing.record.status = item.status;
          if (item.interaction_id !== undefined && item.interaction_id !== null) {
            existing.record.interactionId = item.interaction_id;
          }
          mergeApprovals(existing.record, item.pending_approvals || []);
        }
        emitAll(key);
        this.attach({ conversationKey: key, turnId: item.turn_id });
      } else if (item.status === TURN_STATUS.COMPLETED && (!existing || existing.record.turnId !== item.turn_id)) {
        const visible = isOpenAndVisible(key);
        const record = createRecord({
          conversationKey: key,
          turnId: item.turn_id,
          interactionId: item.interaction_id ?? null,
          status: visible ? TURN_STATUS.COMPLETED : TURN_STATUS.DONE_UNREAD,
          lastSeq: item.last_seq ?? -1,
          model: item.model ?? null,
          startedAt: item.started_at ?? Date.now(),
        });
        record.finishedAt = Date.now();
        entries.set(key, {
          record,
          unread: !visible,
          controller: new AbortController(),
          streaming: false,
          cancelRequested: false,
          cancelSent: false,
          donePromise: null,
        });
        emitAll(key);
      } else if (item.status === TURN_STATUS.FAILED && (!existing || existing.record.turnId !== item.turn_id)) {
        const visible = isOpenAndVisible(key);
        const record = createRecord({
          conversationKey: key,
          turnId: item.turn_id,
          interactionId: item.interaction_id ?? null,
          status: TURN_STATUS.FAILED,
          lastSeq: item.last_seq ?? -1,
          model: item.model ?? null,
          startedAt: item.started_at ?? Date.now(),
        });
        record.finishedAt = Date.now();
        entries.set(key, {
          record,
          unread: !visible,
          controller: new AbortController(),
          streaming: false,
          cancelRequested: false,
          cancelSent: false,
          donePromise: null,
        });
        emitAll(key);
      }
    }
    return turns;
  },

  forget(conversationKey) {
    const entry = entries.get(conversationKey);
    if (!entry) return;
    entry.controller.abort();
    entries.delete(conversationKey);
    emitStatusIfChanged();
  },

  _resetForTest() {
    for (const entry of entries.values()) {
      entry.controller.abort();
    }
    entries.clear();
    conversationListeners.clear();
    statusListeners.clear();
    openConversationKey = null;
    lastStatusSnapshot = new Map();
    notifications._resetForTest();
  },
};
