// Thin adapter over browser Notification and document visibility so turn-store stays DOM-free and testable.

import { chatHash } from "./helpers.js";

let permissionRequested = false;

export const notifications = {
  isHidden() {
    return Boolean(globalThis.document?.hidden);
  },

  navigateToChat(conversationKey) {
    if (globalThis.location && conversationKey) {
      globalThis.location.hash = chatHash(conversationKey);
    }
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
    const { onClick, ...nativeOptions } = options || {};
    try {
      const notification = new NotificationCtor(title, nativeOptions);
      if (typeof onClick === "function") {
        notification.onclick = () => {
          try { globalThis.window?.focus?.(); } catch {}
          onClick();
          try { notification.close?.(); } catch {}
        };
      }
      return notification;
    } catch {
      return null;
    }
  },

  onVisibilityChange(handler) {
    const doc = globalThis.document;
    if (!doc || typeof doc.addEventListener !== "function") return () => {};
    doc.addEventListener("visibilitychange", handler);
    return () => {
      doc.removeEventListener?.("visibilitychange", handler);
    };
  },

  _resetForTest() {
    permissionRequested = false;
  },
};
