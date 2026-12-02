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

export function isLiveTurnStatus(status) {
  return Boolean(TURN_STATUS_META[status]?.active);
}
