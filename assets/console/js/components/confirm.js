// Two-step confirmation for destructive actions: the first click arms the button, the second runs it.
// Used instead of window.confirm so the question stays next to the control that asked it.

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
    confirmLabel: "Confirm delete",
    status,
    setBusy,
    onConfirm: async () => {
      await onDelete();
      if (typeof onDeleted === "function") onDeleted();
    },
    after: backHash,
  });
}
