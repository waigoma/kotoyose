// Confirmation without window.confirm: confirmButton arms on the first click and runs on the second, so the question
// stays next to the control that asked it; confirmDialog asks a modal question when there is no such control (leaving
// a panel with unsaved edits).

import { el } from "../core/dom.js";

/**
 * @param {object} options
 * @param {string} options.label idle text, e.g. "Delete"
 * @param {string} [options.confirmLabel] armed text
 * @param {() => Promise<unknown>|unknown} options.onConfirm runs on the second click; a rejection is reported
 * @param {{textContent: string}|null} [options.status] element that shows failures (cleared when arming and running)
 * @param {((message: string) => void)|null} [options.onStatus] called with the failure message, or "" to clear it;
 *   use it instead of `status` when the message goes somewhere other than one element
 * @param {string|(() => void)|null} [options.after] after `onConfirm` succeeds: a `#/…` hash to navigate to, or a
 *   function to call
 * @param {(busy: boolean) => void} [options.setBusy] disable related controls while `onConfirm` runs
 * @param {string} [options.className]
 * @returns {HTMLButtonElement}
 */
export function confirmButton({
  label, confirmLabel = `Confirm ${String(label).toLowerCase()}`, onConfirm, status = null, onStatus = null,
  after = null, setBusy = () => {}, className = "btn btn-quiet-danger",
}) {
  let armed = false;
  const button = el("button", { class: className, type: "button" }, label);
  const report = (text) => {
    if (status) status.textContent = text;
    onStatus?.(text);
  };
  const disarm = () => {
    armed = false;
    button.textContent = label;
  };
  button.addEventListener("click", async () => {
    if (!armed) {
      armed = true;
      button.textContent = confirmLabel;
      report("");
      return;
    }
    report("");
    setBusy(true);
    button.disabled = true;
    try {
      await onConfirm();
      if (typeof after === "function") after();
      else if (typeof after === "string") location.hash = after;
    } catch (failure) {
      report(failure.message);
      setBusy(false);
      disarm();
    } finally {
      button.disabled = false;
    }
  });
  return button;
}

/** Delete control for editors: confirm, delete, then go back to the list. */
export function deleteControl({ label, onDelete, setBusy, status, backHash, onDeleted = null }) {
  return confirmButton({
    label,
    status,
    setBusy,
    onConfirm: async () => {
      await onDelete();
      if (typeof onDeleted === "function") onDeleted();
    },
    after: backHash,
  });
}

let openDialog = null;

/**
 * In-app question for actions that throw work away (`.confirm-dialog`, role alertdialog), shown above everything,
 * the side peek included. Resolves true for the confirm button, false for cancel, Esc or a click outside. Only one is
 * shown at a time: asking again while it is open returns the pending answer.
 * @param {object} options
 * @param {string} options.title
 * @param {string|Node|Array<string|Node>|null} [options.message]
 * @param {string} [options.confirmLabel]
 * @param {string} [options.cancelLabel]
 * @param {"danger"|"primary"} [options.tone] "danger" (default) focuses cancel; "primary" focuses confirm and confirms on Enter
 * @returns {Promise<boolean>}
 */
export function confirmDialog({ title, message = null, confirmLabel = "Confirm", cancelLabel = "Cancel", tone = "danger" }) {
  if (openDialog) return openDialog.answer;
  const previous = document.activeElement || null;
  let resolveAnswer;
  const answer = new Promise((resolve) => { resolveAnswer = resolve; });
  const isPrimary = tone === "primary";
  const confirm = el("button", { class: isPrimary ? "btn btn-primary" : "btn btn-danger", type: "button" }, confirmLabel);
  const cancel = el("button", { class: "btn", type: "button" }, cancelLabel);
  const backdrop = el("div", { class: "confirm-dialog-backdrop", "aria-hidden": "true" });
  const panel = el("div", {
    class: isPrimary ? "confirm-dialog confirm-dialog--primary" : "confirm-dialog",
    role: "alertdialog",
    "aria-modal": "true",
    "aria-labelledby": "confirm-dialog-title",
    "aria-describedby": message ? "confirm-dialog-text" : null,
  },
  el("h2", { class: "confirm-dialog-title", id: "confirm-dialog-title" }, title),
  message ? el("p", { class: "confirm-dialog-text", id: "confirm-dialog-text" }, message) : null,
  el("div", { class: "confirm-dialog-actions" }, cancel, confirm));
  const root = el("div", { class: "confirm-dialog-root" }, backdrop, panel);
  const finish = (result) => {
    if (openDialog?.root !== root) return;
    openDialog = null;
    root.remove();
    if (!result && previous?.isConnected && typeof previous.focus === "function") previous.focus({ preventScroll: true });
    resolveAnswer(result);
  };
  confirm.addEventListener("click", () => finish(true));
  cancel.addEventListener("click", () => finish(false));
  backdrop.addEventListener("click", () => finish(false));
  root.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      // Answer here so the peek's own Esc handler (on document) does not see it.
      event.preventDefault();
      event.stopPropagation();
      finish(false);
    } else if (event.key === "Enter" && isPrimary && document.activeElement !== cancel) {
      event.preventDefault();
      event.stopPropagation();
      finish(true);
    } else if (event.key === "Tab") {
      // Keep focus on the two choices.
      event.preventDefault();
      (document.activeElement === cancel ? confirm : cancel).focus({ preventScroll: true });
    }
  });
  openDialog = { root, answer };
  document.body.append(root);
  (isPrimary ? confirm : cancel).focus({ preventScroll: true });
  return answer;
}

/** Whether a confirmDialog is waiting for an answer. */
export function isConfirmDialogOpen() {
  return Boolean(openDialog);
}
