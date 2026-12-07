// ページ表示中に 3 秒ごとへ裏の子エージェント状態と自動起動ターンを同期する。

import { api } from "../../core/api.js";
import { wakeAction } from "./agents-model.js";
import { isLiveTurnStatus, turnStore } from "./turn-store.js";

const DEFAULT_INTERVAL_MS = 3000;

function isPageHidden() {
  return globalThis.document?.hidden === true;
}

export function createAgentsSync({
  getConversationKey,
  getKnownTurnIds,
  markTurnKnown,
  onSummary,
  onConversationAgents,
  onReloadConversation,
  isAlive,
  intervalMs = DEFAULT_INTERVAL_MS,
}) {
  let timer = null;
  let stopped = false;
  let inFlight = null;
  let pollRequested = false;
  let listeningVisibility = false;

  function clearTimer() {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  function schedule() {
    clearTimer();
    if (stopped || !isAlive() || isPageHidden()) return;
    timer = setTimeout(() => {
      timer = null;
      void pollOnce();
    }, intervalMs);
  }

  function buildSummaryEntry(conversations, key, detail) {
    const base = conversations && key ? conversations[key] : null;
    if (!base && !detail) return null;
    return {
      ...(base || {}),
      ...(detail && detail.parent_turn_id !== undefined ? { parent_turn_id: detail.parent_turn_id } : {}),
    };
  }

  function collectLiveTurnIds(key) {
    const live = new Set();
    if (!key) return live;
    const rec = turnStore.get(key);
    if (rec?.turnId && !rec._unstreamed) {
      if (isLiveTurnStatus(rec.status)) {
        live.add(rec.turnId);
      } else {
        markTurnKnown?.(rec.turnId);
      }
    }
    return live;
  }

  async function syncWakeState(key, summaryEntry) {
    if (!key || !summaryEntry) return;
    const knownTurnIds = getKnownTurnIds?.() || new Set();
    const liveTurnIds = collectLiveTurnIds(key);
    const action = wakeAction(summaryEntry, knownTurnIds, liveTurnIds);
    const wakeId = summaryEntry.last_wake?.turn_id || null;

    if (action === "sync") {
      await turnStore.syncActiveTurns();
      if (stopped || !isAlive() || getConversationKey() !== key) return;
      const afterRec = turnStore.get(key);
      if (
        wakeId
        && !getKnownTurnIds?.()?.has(wakeId)
        && (!afterRec || afterRec.turnId !== wakeId || afterRec._unstreamed)
        && !isLiveTurnStatus(afterRec?.status)
      ) {
        const reloaded = await onReloadConversation?.(key, wakeId);
        if (reloaded !== false) markTurnKnown?.(wakeId);
      }
      return;
    }

    if (action === "reload") {
      const reloaded = await onReloadConversation?.(key, wakeId);
      if (reloaded !== false && wakeId) {
        markTurnKnown?.(wakeId);
      }
    }
  }

  async function pollOnce() {
    if (stopped || !isAlive() || isPageHidden()) return;
    if (inFlight) {
      pollRequested = true;
      return inFlight;
    }

    clearTimer();
    const key = getConversationKey();
    inFlight = (async () => {
      try {
        const [summaryRes, detailRes] = await Promise.allSettled([
          typeof api.agentsSummary === "function" ? api.agentsSummary() : Promise.resolve(null),
          key && typeof api.conversationAgents === "function"
            ? api.conversationAgents(key)
            : Promise.resolve(null),
        ]);
        if (stopped || !isAlive()) return;

        const conversations = summaryRes.status === "fulfilled" && summaryRes.value
          ? (summaryRes.value.conversations || {})
          : null;
        if (conversations) {
          onSummary?.(conversations);
        }

        const detail = detailRes.status === "fulfilled" ? detailRes.value : null;
        if (key && getConversationKey() === key) {
          if (detail) {
            onConversationAgents?.(key, detail);
          }
          const entry = buildSummaryEntry(conversations, key, detail);
          await syncWakeState(key, entry);
        }
      } catch {
        // 一時的な通信エラーは次の周期まで無視して維持する。
      } finally {
        inFlight = null;
        if (!stopped && isAlive()) {
          if (pollRequested) {
            pollRequested = false;
            void pollOnce();
          } else {
            schedule();
          }
        }
      }
    })();

    return inFlight;
  }

  function onVisibilityChange() {
    if (stopped || !isAlive()) return;
    if (isPageHidden()) {
      clearTimer();
    } else {
      refreshNow();
    }
  }

  function start() {
    if (stopped) return;
    if (!listeningVisibility && typeof globalThis.document?.addEventListener === "function") {
      globalThis.document.addEventListener("visibilitychange", onVisibilityChange);
      listeningVisibility = true;
    }
    void pollOnce();
  }

  function refreshNow() {
    if (stopped || !isAlive()) return;
    clearTimer();
    void pollOnce();
  }

  function cleanup() {
    stopped = true;
    pollRequested = false;
    clearTimer();
    if (listeningVisibility && typeof globalThis.document?.removeEventListener === "function") {
      globalThis.document.removeEventListener("visibilitychange", onVisibilityChange);
      listeningVisibility = false;
    }
  }

  return { start, refreshNow, cleanup };
}
