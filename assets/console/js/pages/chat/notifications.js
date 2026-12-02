// Thin adapter over browser Notification and document visibility so turn-store stays DOM-free and testable.

let permissionRequested = false;

export const notifications = {
  isHidden() {
    return Boolean(globalThis.document?.hidden);
  },

  requestPermissionOnce() {
    if (permissionRequested) return;
    permissionRequested = true;
    const NotificationCtor = globalThis.Notification;
    if (typeof NotificationCtor !== "function") return;
    if (NotificationCtor.permission !== "default") return;
    try {
      const result = NotificationCtor.requestPermission?.();
      if (result && typeof result.catch === "function") result.catch(() => {});
    } catch {
      // Ignore environments where permission requests are unsupported or blocked.
    }
  },

  show(title, options = {}) {
    const NotificationCtor = globalThis.Notification;
    if (typeof NotificationCtor !== "function") return null;
    if (NotificationCtor.permission !== "granted") return null;
    try {
      return new NotificationCtor(title, options);
    } catch {
      return null;
    }
  },

  _resetForTest() {
    permissionRequested = false;
  },
};
