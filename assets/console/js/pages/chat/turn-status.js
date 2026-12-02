// Single source of truth for Console chat turn statuses and their UI presentation metadata.

export const TURN_STATUS = Object.freeze({
  RUNNING: "running",
  AWAITING_APPROVAL: "awaiting_approval",
  DONE_UNREAD: "done_unread",
  COMPLETED: "completed",
  FAILED: "failed",
});

export const TURN_STATUS_META = Object.freeze({
  [TURN_STATUS.RUNNING]: Object.freeze({
    tone: "ring-positive",
    label: "Running",
    active: true,
    badge: true,
  }),
  [TURN_STATUS.AWAITING_APPROVAL]: Object.freeze({
    tone: "warning",
    label: "Awaiting approval",
    active: true,
    badge: true,
  }),
  [TURN_STATUS.DONE_UNREAD]: Object.freeze({
    tone: "positive",
    label: "Completed (unread)",
    active: false,
    badge: true,
  }),
  [TURN_STATUS.COMPLETED]: Object.freeze({
    tone: "positive",
    label: "Completed",
    active: false,
    badge: false,
  }),
  [TURN_STATUS.FAILED]: Object.freeze({
    tone: "negative",
    label: "Failed",
    active: false,
    badge: true,
  }),
});

export function isLiveTurnStatus(status) {
  return Boolean(TURN_STATUS_META[status]?.active);
}
