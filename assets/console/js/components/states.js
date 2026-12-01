// Empty, loading, and error states, so every list and panel says the same thing the same way.

import { el } from "../core/dom.js";

function withAction(line, action) {
  return action ? el("div", { class: "state-line" }, line, action) : line;
}

/** Nothing to show yet. `action` (a link or button) sits on the same line, e.g. "Create one". */
export function emptyState(text, action = null) {
  return withAction(el("p", { class: "empty-line" }, text), action);
}

/** Data is on its way. */
export function loadingState(text = "Loading…") {
  return el("p", { class: "empty-line", role: "status", "aria-busy": "true" }, text);
}

/** A request failed. `action` is typically a Retry button. */
export function errorState(message, action = null) {
  return withAction(el("p", { class: "error error-state", role: "alert" }, message), action);
}

/** An inline error line under a form or control, or an empty live region when there is no message yet. */
export function errorLine(message) {
  return el("p", { class: "error", role: "alert" }, message || null);
}

/**
 * A short banner inside a card or panel: a warning to act on (default) or a neutral note.
 * @param {string|Node|Array<string|Node>} text
 * @param {object} [options]
 * @param {"warning"|"negative"|"info"} [options.tone]
 * @param {Node|null} [options.action] a button or link on the right
 */
export function notice(text, { tone = "warning", action = null } = {}) {
  return el("div", { class: `notice is-${tone}`, role: tone === "info" ? null : "note" },
    el("p", { class: "notice-text" }, text),
    action);
}
