// DOM-free session store for Console Chat:
// - Assembles session turns (historical + live record enrichment)
// - Maintains ONE bounded-concurrency cache for historical interaction events (no duplicate fetches)
// - Exposes known/unknown step state and fetch errors (never synthesizes zeros)
// - Memoizes per-turn metric summaries for low-overhead insights updates

import { api } from "../../core/api.js";
import { computeSessionMetrics, mergeUsage } from "./chat-metrics.js";
import { TURN_STATUS, isLiveTurnStatus, isTurnOwnedByLiveRecord, normalizeSessionLiveStatus } from "./turn-status.js";
import { turnStore } from "./turn-store.js";

/** Maximum concurrent GET /admin/interactions/{id}/events requests per session. */
export const EVENT_FETCH_CONCURRENCY = 3;

export const TURN_EVENTS_STATE = Object.freeze({
  IDLE: "idle",
  LOADING: "loading",
  LOADED: "loaded",
  FAILED: "failed",
});

function enrichTurnWithLive(turn, live) {
  if (!live) return turn;
  const mergedUsage = live.usage ? mergeUsage(turn.usage || null, live.usage) : turn.usage;
  const hasBreakdown = live.contextBreakdown && !turn.context_breakdown && !turn.contextBreakdown;
  const needsTiming = (live.firstTokenAt != null && turn.first_token_at == null && turn.firstTokenAt == null)
    || (live.finishedAt != null && turn.finished_at == null && turn.finishedAt == null);
  if (!hasBreakdown && !needsTiming && !live.usage && !live.metrics) return turn;
  return {
    ...turn,
    metrics: turn.metrics ?? live.metrics ?? null,
    ...(hasBreakdown ? { context_breakdown: live.contextBreakdown } : {}),
    ...(live.firstTokenAt != null && turn.first_token_at == null && turn.firstTokenAt == null
      ? { first_token_at: live.firstTokenAt }
      : {}),
    ...(live.finishedAt != null && turn.finished_at == null && turn.finishedAt == null
      ? { finished_at: live.finishedAt }
      : {}),
    ...(mergedUsage ? { usage: mergedUsage } : {}),
  };
}

/**
 * Create a DOM-free session turns & events cache store.
 * Dependencies (`fetchEvents`, `getLiveTurn`) are injectable for pure unit tests.
 */
export function createSessionEventsStore({
  fetchEvents = (id) => (typeof api.interactionEvents === "function" ? api.interactionEvents(id) : null),
  getLiveTurn = (key) => (key ? turnStore.get(key) : null),
} = {}) {
  let turns = [];
  let generation = 0;
  const cache = new Map();
  const inflight = new Map();
  const listeners = new Set();
  const summaryMemo = new WeakMap();

  function notify() {
    for (const listener of [...listeners]) {
      listener();
    }
  }

  function setTurns(nextTurns) {
    turns = Array.isArray(nextTurns) ? nextTurns.slice() : [];
    notify();
  }

  function getTurns() {
    return turns;
  }

  function pushTurn(turn) {
    if (!turn) return;
    turns.push(turn);
    notify();
  }

  function reset() {
    generation += 1;
    turns = [];
    cache.clear();
    inflight.clear();
    notify();
  }

  function getTurnEventsState(turnId) {
    if (turnId == null) return { status: TURN_EVENTS_STATE.IDLE, items: null, error: null };
    const cached = cache.get(turnId);
    if (cached) return cached;
    if (inflight.has(turnId)) {
      return { status: TURN_EVENTS_STATE.LOADING, items: null, error: null };
    }
    return { status: TURN_EVENTS_STATE.IDLE, items: null, error: null };
  }

  function loadTurnEvents(turnId) {
    if (turnId == null) return Promise.resolve({ status: TURN_EVENTS_STATE.IDLE, items: null, error: null });
    const cached = cache.get(turnId);
    if (cached && cached.status === TURN_EVENTS_STATE.LOADED) {
      return Promise.resolve(cached);
    }
    if (inflight.has(turnId)) {
      return inflight.get(turnId);
    }
    if (typeof fetchEvents !== "function") {
      return Promise.resolve({ status: TURN_EVENTS_STATE.IDLE, items: null, error: null });
    }

    const gen = generation;
    let rawPromise;
    try {
      rawPromise = Promise.resolve(fetchEvents(turnId));
    } catch (err) {
      rawPromise = Promise.reject(err);
    }
    const promise = rawPromise
      .then((res) => {
        if (gen !== generation) return { status: TURN_EVENTS_STATE.IDLE, items: null, error: null };
        const items = (res && (res.items || res.events)) || [];
        const entry = { status: TURN_EVENTS_STATE.LOADED, items, error: null };
        cache.set(turnId, entry);
        return entry;
      })
      .catch((err) => {
        if (gen !== generation) return { status: TURN_EVENTS_STATE.IDLE, items: null, error: null };
        const message = err?.message || "Could not load turn events";
        const entry = { status: TURN_EVENTS_STATE.FAILED, items: null, error: message };
        cache.set(turnId, entry);
        return entry;
      })
      .finally(() => {
        inflight.delete(turnId);
        if (gen === generation) notify();
      });

    inflight.set(turnId, promise);
    return promise;
  }

  async function ensureAllEvents(turnIds = null) {
    const candidates = Array.isArray(turnIds)
      ? turnIds
      : turns
        .filter((t) => t.id != null && !t._turnRecord && !Array.isArray(t.events))
        .map((t) => t.id);

    const queue = [];
    const seen = new Set();
    for (const id of candidates) {
      if (id == null || seen.has(id)) continue;
      seen.add(id);
      const cached = cache.get(id);
      if (cached && cached.status === TURN_EVENTS_STATE.LOADED) continue;
      queue.push(id);
    }
    if (!queue.length) return;

    let cursor = 0;
    const workerCount = Math.min(EVENT_FETCH_CONCURRENCY, queue.length);
    const workers = Array.from({ length: workerCount }, async () => {
      while (cursor < queue.length) {
        const nextId = queue[cursor++];
        await loadTurnEvents(nextId);
      }
    });
    await Promise.all(workers);
  }

  function getLoadError() {
    for (const turn of turns) {
      if (turn.id == null) continue;
      const entry = cache.get(turn.id);
      if (entry && entry.status === TURN_EVENTS_STATE.FAILED) {
        return entry.error || "Could not load turn events";
      }
    }
    return null;
  }

  function getSessionTurns(conversationKey) {
    const live = conversationKey ? getLiveTurn(conversationKey) : null;
    let matchedLive = false;
    const list = turns.map((turn) => {
      if (live && isTurnOwnedByLiveRecord(turn, live)) {
        matchedLive = true;
        return {
          _turnRecord: live,
          id: live.interactionId ?? turn.id ?? null,
          model: live.model || turn.model || null,
        };
      }
      if (
        live
        && (turn._turnRecord === live || (live.interactionId != null && turn.id === live.interactionId))
      ) {
        matchedLive = true;
        return turn._turnRecord === live ? turn : enrichTurnWithLive(turn, live);
      }
      return turn;
    });

    if (live && !matchedLive) {
      list.push({
        _turnRecord: live,
        id: live.interactionId ?? null,
        model: live.model || null,
      });
    }
    return list;
  }

  function getMetrics(conversationKey) {
    const sessionTurns = getSessionTurns(conversationKey);
    const metrics = computeSessionMetrics(sessionTurns, cache, { memo: summaryMemo });
    return {
      ...metrics,
      eventsError: getLoadError(),
    };
  }

  function subscribe(listener) {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  }

  return {
    setTurns,
    getTurns,
    pushTurn,
    reset,
    getTurnEventsState,
    loadTurnEvents,
    ensureAllEvents,
    getLoadError,
    getSessionTurns,
    getMetrics,
    subscribe,
  };
}

/**
 * Prepend provisional sidebar entries for active/in-memory conversations that have not
 * yet been persisted into the server's `sessions` list.
 */
export function mergeProvisionalSessions(serverSessions = [], provisionalRecords = [], query = "") {
  const persisted = Array.isArray(serverSessions) ? serverSessions : [];
  const existingKeys = new Set(persisted.map((item) => item?.conversation_key).filter(Boolean));
  const needle = String(query || "").trim().toLowerCase();

  const additions = [];
  for (const rec of provisionalRecords || []) {
    const key = rec?.conversation_key;
    if (!key || existingKeys.has(key)) continue;
    const title = rec.title || key;
    if (needle) {
      const hay = `${title} ${rec.model || ""} ${key}`.toLowerCase();
      if (!hay.includes(needle)) continue;
    }
    additions.push({
      conversation_key: key,
      title,
      model: rec.model || null,
      ...(rec.project && { project: rec.project }),
      last_seen_at: rec.last_seen_at || null,
      live_status: rec.live_status || null,
      is_active: Boolean(rec.is_active ?? isLiveTurnStatus(rec.live_status)),
      provisional: true,
    });
    existingKeys.add(key);
  }
  return additions.length ? [...additions, ...persisted] : persisted;
}

export function sidebarLiveStatuses(sessions, statuses, getRecord) {
  const seen = new Set();
  const result = new Map();
  for (const item of sessions) {
    const key = item.conversation_key;
    if (seen.has(key)) continue;
    seen.add(key);
    const stored = statuses.get(key);
    const raw = stored || (getRecord(key) ? null : item.live_status || (item.is_active ? TURN_STATUS.RUNNING : null));
    result.set(item, normalizeSessionLiveStatus(raw, item));
  }
  return result;
}
