// Console turn store: public registry/facade for parallel detached turns, status badges, and notifications.
// Pure DOM-free module: delegates frame reduction to ./turn-reducer.js and SSE transport to ./turn-transport.js.

import { api } from "../../core/api.js";
import { derivePromptTitle } from "./helpers.js";
import { notifications } from "./notifications.js";
import {
  TURN_STATUS,
  TURN_STATUS_META,
  isCancelledTurn,
  isLiveTurnStatus,
  normalizeSessionLiveStatus,
} from "./turn-status.js";
import {
  createTurnRecord,
  mergeApprovals,
  trackReplayApprovals,
  applyResponseHeaders,
  applyTurnFrame,
  applyTurnListItem,
  applyRecordCompleted,
  applyRecordFailed,
} from "./turn-reducer.js";
import { runTurnStream } from "./turn-transport.js";

export { TURN_STATUS, TURN_STATUS_META, isLiveTurnStatus };

const entries = new Map();
const conversationListeners = new Map();
const statusListeners = new Set();
let openConversationKey = null;
let lastStatusSnapshot = new Map();
let unwatchVisibility = null;
let completionSeq = 0;

function createEntry(record, overrides = {}) {
  return {
    record,
    unread: false,
    provisional: false,
    completedSeq: null,
    controller: new AbortController(),
    streaming: false,
    cancelRequested: false,
    cancelSent: false,
    authoritativePendingIds: null,
    unseenPendingIds: null,
    snapshotSeq: null,
    donePromise: null,
    ...overrides,
  };
}

function isOpenAndVisible(conversationKey) {
  return Boolean(conversationKey && openConversationKey === conversationKey && !notifications.isHidden());
}

function notificationSubject(record, fallback) {
  const prompt = (record.prompt || "").trim().slice(0, 80);
  const title = record.title && record.title !== record.conversationKey ? record.title : null;
  return title || prompt || fallback;
}

function maybeNotifyBackground(record, title, body, tag) {
  if (isOpenAndVisible(record.conversationKey)) return;
  notifications.show(title, {
    body,
    tag,
    onClick: () => notifications.navigateToChat(record.conversationKey),
  });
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

function syncCompletionSeq(entry) {
  if (!entry) return;
  if (!isLiveTurnStatus(entry.record.status) && entry.completedSeq === null) {
    entry.completedSeq = ++completionSeq;
  }
}

function emitAll(conversationKey) {
  syncCompletionSeq(entries.get(conversationKey));
  notifyConversation(conversationKey);
  emitStatusIfChanged();
}

async function requestCancel(entry) {
  const key = entry.record.conversationKey;
  const turnId = entry.record.turnId;
  if (!turnId || entry.cancelSent) return { cancelled: false, alreadyStopping: true };
  entry.cancelSent = true;
  entry.cancelRequested = false;
  entry.record.cancelling = true;
  emitAll(key);
  try {
    return await api.cancelTurn(turnId);
  } catch (err) {
    entry.cancelSent = false;
    entry.cancelRequested = false;
    entry.record.cancelling = false;
    emitAll(key);
    throw err;
  }
}

function executeEffects(entry, effects) {
  const record = entry.record;
  for (const effect of effects) {
    if (effect.type === "trigger_cancel") {
      void requestCancel(entry).catch(() => {});
    } else if (effect.type === "notify_approval") {
      maybeNotifyBackground(
        record,
        "Approval required",
        effect.title || notificationSubject(record, "Tool approval needed"),
        `approval:${effect.requestId}`,
      );
    } else if (effect.type === "notify_failed") {
      const visible = isOpenAndVisible(record.conversationKey);
      entry.unread = !visible;
      if (visible && record.turnId) notifications.markTurnRead(record.turnId);
      maybeNotifyBackground(
        record,
        "Turn failed",
        effect.message,
        `failed:${record.turnId || record.conversationKey}`,
      );
    }
  }
}

function startStream(entry, openInitial) {
  const key = entry.record.conversationKey;
  entry.streaming = true;
  const promise = runTurnStream({
    openInitial,
    attach: (turnId, lastSeq, signal) => api.attachTurn(turnId, lastSeq, signal),
    getTurnId: () => entry.record.turnId,
    getLastSeq: () => entry.record.lastSeq,
    signal: entry.controller.signal,
    onHeaders: (response) => {
      const effects = applyResponseHeaders(entry, response);
      executeEffects(entry, effects);
      emitAll(key);
    },
    onFrame: (frame) => {
      const result = applyTurnFrame(entry, frame);
      if (result.control !== "duplicate") {
        executeEffects(entry, result.effects);
        emitAll(key);
      }
      return result;
    },
    onComplete: () => {
      const visible = isOpenAndVisible(key);
      applyRecordCompleted(entry, visible ? TURN_STATUS.COMPLETED : TURN_STATUS.DONE_UNREAD);
      if (visible) {
        if (entry.record.turnId) notifications.markTurnRead(entry.record.turnId);
      } else {
        const preview = (entry.record.text || "").trim().slice(0, 140) || notificationSubject(entry.record, "Response ready");
        maybeNotifyBackground(entry.record, "Reply ready", preview, `done:${entry.record.turnId || key}`);
      }
      emitAll(key);
    },
    onCancelled: () => {
      emitAll(key);
    },
    onFail: (err) => {
      const message = err?.message || String(err);
      const visible = isOpenAndVisible(key);
      applyRecordFailed(entry, message, { markUnread: !visible });
      if (visible && entry.record.turnId) notifications.markTurnRead(entry.record.turnId);
      maybeNotifyBackground(entry.record, "Turn failed", message, `failed:${entry.record.turnId || key}`);
      emitAll(key);
    },
  }).finally(() => {
    entry.streaming = false;
  });
  entry.donePromise = promise;
  return promise;
}

function toKeySet(source) {
  if (!source) return null;
  if (source instanceof Set) return source;
  if (Array.isArray(source)) return new Set(source.filter(Boolean));
  return null;
}

function seedEntryFromTurn(item, knownSessionKeys = null) {
  const key = item.conversation_key;
  if (!key) return;
  const existing = entries.get(key);
  const live = isLiveTurnStatus(item.status);

  if (live) {
    if (!existing || existing.record.turnId !== item.turn_id) {
      const record = createTurnRecord({
        conversationKey: key,
        turnId: item.turn_id,
        interactionId: item.interaction_id ?? null,
        status: item.status,
        lastSeq: -1,
        model: item.model ?? null,
        title: item.title ?? null,
        startedAt: item.started_at ?? Date.now(),
        approvals: [],
      });
      applyTurnListItem(record, item);
      const entry = createEntry(record);
      trackReplayApprovals(entry, item.pending_approvals || [], item.last_seq);
      entries.set(key, entry);
    } else {
      existing.record.status = item.status;
      if (item.interaction_id !== undefined && item.interaction_id !== null) {
        existing.record.interactionId = item.interaction_id;
      }
      applyTurnListItem(existing.record, item);
      if (existing.streaming) {
        mergeApprovals(existing, item.pending_approvals || [], item.last_seq);
        existing.unseenPendingIds = null;
      } else {
        trackReplayApprovals(existing, item.pending_approvals || [], item.last_seq);
      }
    }
    emitAll(key);
    turnStore.attach({ conversationKey: key, turnId: item.turn_id });
    return;
  }

  if (existing && existing.record.turnId === item.turn_id) {
    if (applyTurnListItem(existing.record, item)) emitAll(key);
    return;
  }
  const normalizedStatus = normalizeSessionLiveStatus(item.status, item);
  if (
    normalizedStatus !== TURN_STATUS.COMPLETED
    && normalizedStatus !== TURN_STATUS.FAILED
    && normalizedStatus !== TURN_STATUS.STOPPED
  ) {
    return;
  }

  const visible = isOpenAndVisible(key);
  if (visible && item.turn_id) {
    notifications.markTurnRead(item.turn_id);
  }
  const seen = visible || (item.turn_id ? notifications.isTurnRead(item.turn_id) : false);
  const resolvedStatus = normalizedStatus === TURN_STATUS.COMPLETED && !seen
    ? TURN_STATUS.DONE_UNREAD
    : normalizedStatus;
  const record = createTurnRecord({
    conversationKey: key,
    turnId: item.turn_id,
    interactionId: item.interaction_id ?? null,
    status: resolvedStatus,
    lastSeq: item.last_seq ?? -1,
    model: item.model ?? null,
    title: item.title ?? null,
    startedAt: item.started_at ?? Date.now(),
  });
  applyTurnListItem(record, item);
  record.finishedAt = Date.now();
  const unread = normalizedStatus !== TURN_STATUS.STOPPED && !seen;
  entries.set(key, createEntry(record, { unread }));
  emitAll(key);

  // 一覧項目に error_code が無い旧応答だけ interaction 詳細で補完する。
  // 削除済み会話の 404 を避けるため、セッション一覧に含まれるキーのみ照会する。
  const hasErrorCode = typeof item.error_code === "string" && item.error_code.trim().length > 0;
  if (
    normalizedStatus === TURN_STATUS.FAILED
    && !hasErrorCode
    && item.error_message == null
    && item.interaction_id != null
    && knownSessionKeys != null
    && typeof api.interaction === "function"
  ) {
    const turnId = item.turn_id;
    void Promise.resolve(knownSessionKeys)
      .then((resolvedKeys) => {
        const keySet = toKeySet(resolvedKeys);
        if (!keySet || !keySet.has(key)) return null;
        return api.interaction(item.interaction_id);
      })
      .then((detail) => {
        if (detail && isCancelledTurn(detail)) {
          const current = entries.get(key);
          if (current && current.record.turnId === turnId && current.record.status === TURN_STATUS.FAILED) {
            current.record.status = TURN_STATUS.STOPPED;
            current.record.error = null;
            current.unread = false;
            emitAll(key);
          }
        }
      })
      .catch(() => {});
  }
}

export const turnStore = {
  start({ conversationKey, body, prompt = null, attachments = [], title = null }) {
    if (!conversationKey) throw new Error("conversationKey is required");
    const existing = entries.get(conversationKey);
    if (existing && isLiveTurnStatus(existing.record.status)) {
      throw new Error("A turn is already running for this conversation");
    }
    notifications.requestPermissionOnce();

    const record = createTurnRecord({
      conversationKey,
      model: body?.model || null,
      title,
      prompt,
      attachments,
    });
    const entry = createEntry(record, { provisional: true });
    entries.set(conversationKey, entry);
    emitAll(conversationKey);

    startStream(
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
      : createTurnRecord({ conversationKey, turnId, lastSeq: effectiveSeq });
    record.lastSeq = effectiveSeq;

    const entry = existing && existing.record.turnId === turnId
      ? existing
      : createEntry(record);
    if (entry.controller.signal.aborted) {
      entry.controller = new AbortController();
    }
    entries.set(conversationKey, entry);
    emitAll(conversationKey);

    startStream(entry, null);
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
    if (entry.cancelSent || entry.cancelRequested) {
      return { cancelled: false, alreadyStopping: true };
    }
    entry.cancelRequested = true;
    entry.record.cancelling = true;
    emitAll(conversationKey);
    if (!entry.record.turnId) return { cancelled: true, pending: true };
    return requestCancel(entry);
  },

  statuses() {
    return computeStatuses();
  },

  provisionalSessions() {
    const list = [];
    for (const [key, entry] of entries) {
      const rec = entry.record;
      const live = isLiveTurnStatus(rec.status);
      if (!live && !entry.provisional) continue;
      const fallbackTitle = derivePromptTitle(rec.prompt) || key;
      list.push({
        conversation_key: key,
        title: rec.title || fallbackTitle,
        model: rec.resolvedModel || rec.model || null,
        last_seen_at: typeof rec.startedAt === "number" ? new Date(rec.startedAt).toISOString() : null,
        live_status: live ? rec.status : null,
        is_active: live,
      });
    }
    return list;
  },

  /** Capture a monotonic snapshot before starting an unfiltered sidebar session reload. */
  captureReloadSnapshot() {
    return { seq: completionSeq, startedAt: Date.now() };
  },

  /**
   * Clear provisional flags for non-live turns only when the reloaded session list
   * includes their conversation key or the turn ended before the reload started.
   */
  clearCompletedProvisionals(items = [], reloadSnapshot = null) {
    const presentKeys = new Set(
      (Array.isArray(items) ? items : [])
        .map((item) => (typeof item === "string" ? item : item?.conversation_key))
        .filter(Boolean),
    );
    const sinceSeq = typeof reloadSnapshot?.seq === "number" ? reloadSnapshot.seq : null;
    const reloadStartedAt = typeof reloadSnapshot?.startedAt === "number"
      ? reloadSnapshot.startedAt
      : (typeof reloadSnapshot === "number" ? reloadSnapshot : null);

    for (const [key, entry] of entries) {
      if (!entry.provisional || isLiveTurnStatus(entry.record.status)) continue;
      const inList = presentKeys.has(key);
      const endedBeforeReload = sinceSeq !== null && entry.completedSeq !== null
        ? entry.completedSeq <= sinceSeq
        : (reloadStartedAt !== null
          && typeof entry.record.finishedAt === "number"
          && entry.record.finishedAt < reloadStartedAt);
      if (inList || endedBeforeReload) {
        entry.provisional = false;
      }
    }
  },

  reconcileStopped(conversationKey, interactionId = null) {
    const entry = entries.get(conversationKey);
    if (!entry) return;
    if (interactionId != null && entry.record.interactionId != null && entry.record.interactionId !== interactionId) {
      return;
    }
    if (entry.record.status === TURN_STATUS.FAILED) {
      entry.record.status = TURN_STATUS.STOPPED;
      entry.record.error = null;
      entry.unread = false;
      emitAll(conversationKey);
    }
  },

  /** リロード等で prompt が空のまま復元されたライブレコードに履歴由来のプロンプトを補完する。 */
  hydratePrompt(conversationKey, prompt) {
    const entry = entries.get(conversationKey);
    if (!entry || entry.record.prompt || typeof prompt !== "string" || !prompt) return;
    entry.record.prompt = prompt;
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
    if (!isLiveTurnStatus(entry.record.status) && entry.record.turnId) {
      notifications.markTurnRead(entry.record.turnId);
    }
    if (changed) emitAll(conversationKey);
  },

  onStatusChange(listener) {
    statusListeners.add(listener);
    return () => { statusListeners.delete(listener); };
  },

  setOpenConversation(conversationKey) {
    openConversationKey = conversationKey || null;
    if (unwatchVisibility) {
      unwatchVisibility();
      unwatchVisibility = null;
    }
    if (openConversationKey) {
      unwatchVisibility = notifications.onVisibilityChange(() => {
        if (!notifications.isHidden() && openConversationKey) {
          this.markRead(openConversationKey);
        }
      });
      if (!notifications.isHidden()) {
        this.markRead(openConversationKey);
      }
    }
  },

  async decideApproval(conversationKey, requestId, decision) {
    await api.decideChatApproval(requestId, decision);
    const entry = entries.get(conversationKey);
    if (!entry) return;
    entry.unseenPendingIds?.delete(requestId);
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

  async syncActiveTurns({ knownSessionKeys = null } = {}) {
    if (typeof api.chatTurns !== "function") return [];
    let res;
    try {
      res = await api.chatTurns();
    } catch {
      return [];
    }
    const turns = Array.isArray(res?.turns) ? res.turns : [];
    for (const item of turns) {
      seedEntryFromTurn(item, knownSessionKeys);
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
    completionSeq = 0;
    if (unwatchVisibility) {
      unwatchVisibility();
      unwatchVisibility = null;
    }
    notifications._resetForTest();
  },
};
