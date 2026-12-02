// Single source of truth for Console chat turn statuses and their UI presentation metadata.

export const TURN_STATUS = Object.freeze({
  RUNNING: "running",
  AWAITING_APPROVAL: "awaiting_approval",
  DONE_UNREAD: "done_unread",
  COMPLETED: "completed",
  FAILED: "failed",
  STOPPED: "stopped",
});

export const TURN_STATUS_META = Object.freeze({
  [TURN_STATUS.RUNNING]: Object.freeze({
    tone: "ring-positive",
    label: "Running",
    badgeLabel: "Running",
    active: true,
    badge: true,
  }),
  [TURN_STATUS.AWAITING_APPROVAL]: Object.freeze({
    tone: "warning",
    label: "Awaiting approval",
    badgeLabel: "Approval",
    active: true,
    badge: true,
  }),
  [TURN_STATUS.DONE_UNREAD]: Object.freeze({
    tone: "positive",
    label: "Completed (unread)",
    badgeLabel: "Unread",
    active: false,
    badge: true,
  }),
  [TURN_STATUS.COMPLETED]: Object.freeze({
    tone: "positive",
    label: "Completed",
    badgeLabel: null,
    active: false,
    badge: false,
  }),
  [TURN_STATUS.FAILED]: Object.freeze({
    tone: "negative",
    label: "Failed",
    badgeLabel: "Failed",
    active: false,
    badge: true,
  }),
  [TURN_STATUS.STOPPED]: Object.freeze({
    tone: "",
    label: "Stopped",
    badgeLabel: null,
    active: false,
    badge: false,
  }),
});

const CANCELLED_STATUSES = new Set([TURN_STATUS.STOPPED, "cancelled", "canceled"]);
const IN_PROGRESS_INTERACTION_STATUSES = new Set([
  "in_progress",
  TURN_STATUS.RUNNING,
  TURN_STATUS.AWAITING_APPROVAL,
]);
const CANCELLED_ERROR_CODES = new Set(["cancelled", "canceled"]);
const CANCELLED_ERROR_MESSAGES = new Set([
  "turn cancelled",
  "turn canceled",
  "turn cancelled or incomplete",
]);

export function isLiveTurnStatus(status) {
  return Boolean(TURN_STATUS_META[status]?.active);
}

/** DB 履歴の interaction が進行中スナップショットかを判定する。 */
export function isInProgressInteraction(turn) {
  if (!turn || typeof turn !== "object") return false;
  const rawStatus = typeof turn.status === "string" ? turn.status.trim().toLowerCase() : "";
  return IN_PROGRESS_INTERACTION_STATUSES.has(rawStatus);
}

/**
 * 履歴ターンが turnStore 側のライブビューで描画されるべき同一ターンかを判定する。
 * - 実行中レコード: interactionId 一致、または interactionId 未確定かつ進行中スナップショット
 * - 終了済みレコード: DB 側が古い in_progress スナップショットのまま残っており interactionId が一致
 */
export function isTurnOwnedByLiveRecord(turn, record) {
  if (!turn || typeof turn !== "object" || !record || typeof record !== "object") return false;
  if (turn._turnRecord === record) return false;
  const sameId = record.interactionId != null && turn.id != null && turn.id === record.interactionId;
  if (isLiveTurnStatus(record.status)) {
    return sameId || (record.interactionId == null && isInProgressInteraction(turn));
  }
  return sameId && isInProgressInteraction(turn);
}

/** 履歴ターン配列から、turnStore のレコードが所有する進行中ターンを分離する。 */
export function partitionHistoryTurns(turns, liveRecord) {
  const list = Array.isArray(turns) ? turns : [];
  if (!liveRecord) return { historicalTurns: list.slice(), ownedTurns: [] };
  const historicalTurns = [];
  const ownedTurns = [];
  for (const turn of list) {
    if (isTurnOwnedByLiveRecord(turn, liveRecord)) {
      ownedTurns.push(turn);
    } else {
      historicalTurns.push(turn);
    }
  }
  return { historicalTurns, ownedTurns };
}

/** エラーイベントのペイロードがユーザーによるキャンセル（停止）を表すかを判定する。 */
export function isCancelledError(payload) {
  if (!payload || typeof payload !== "object") return false;
  const code = typeof payload.code === "string" ? payload.code.toLowerCase() : "";
  if (CANCELLED_ERROR_CODES.has(code)) return true;

  const rawMessage = typeof payload.message === "string"
    ? payload.message
    : (typeof payload.error === "string" ? payload.error : "");
  const msg = rawMessage.trim().toLowerCase();
  return CANCELLED_ERROR_MESSAGES.has(msg);
}

/** Determine whether a turn/summary record represents a user-cancelled (stopped) turn. */
export function isCancelledTurn(turn, events = null) {
  if (!turn || typeof turn !== "object") return false;
  const rawStatus = typeof turn.status === "string" ? turn.status.toLowerCase() : "";
  if (CANCELLED_STATUSES.has(rawStatus)) return true;

  const code = typeof turn.error_code === "string" ? turn.error_code.toLowerCase() : "";
  if (CANCELLED_ERROR_CODES.has(code)) return true;

  const msg = typeof turn.error_message === "string" ? turn.error_message.trim().toLowerCase() : "";
  if (CANCELLED_ERROR_MESSAGES.has(msg)) return true;

  const err = typeof turn.error === "string" ? turn.error.trim().toLowerCase() : "";
  if (CANCELLED_ERROR_MESSAGES.has(err)) return true;

  if (Array.isArray(events)) {
    for (let i = events.length - 1; i >= 0; i -= 1) {
      const raw = events[i];
      const payload = raw?.payload && typeof raw.payload === "object" ? raw.payload : raw;
      const kind = payload?.type || raw?.kind || "";
      if (kind === "error" && isCancelledError(payload)) {
        return true;
      }
    }
  }
  return false;
}

/** Resolve canonical historical turn status, normalizing cancelled turns to `stopped`. */
export function resolveHistoricalTurnStatus(turn, events = null) {
  if (isCancelledTurn(turn, events)) return TURN_STATUS.STOPPED;
  return turn?.status || null;
}

/** Normalize a sidebar/session live status, treating `cancelled` consistently as `stopped`. */
export function normalizeSessionLiveStatus(status, item = null) {
  if (item && isCancelledTurn(item)) return TURN_STATUS.STOPPED;
  if (typeof status === "string" && CANCELLED_STATUSES.has(status.toLowerCase())) {
    return TURN_STATUS.STOPPED;
  }
  return status || null;
}
