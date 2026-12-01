// Endpoint: the one-time dialog that shows a new API key.

import { el } from "../../core/dom.js";
import { field, textInput } from "../../components/form.js";

/** Show `result.key` once; `onClose` runs after the dialog is dismissed. */
export function showCreatedKeyDialog(result, onClose) {
  const secretInput = textInput(result.key || "", { readonly: true, "aria-label": "New API key" });
  const copy = el("button", { class: "btn btn-primary", type: "button" }, "Copy");
  const close = el("button", { class: "btn", type: "button" }, "Close");

  const dialog = el("dialog", { class: "modal", "aria-labelledby": "new-key-title" },
    el("div", { class: "modal-body" },
      el("h2", { class: "card-title", id: "new-key-title" }, "API key created"),
      el("p", { class: "secondary" }, "Copy this key now. You will not see this key again."),
      el("dl", { class: "kv" },
        el("dt", {}, "Name"), el("dd", { class: "item-name" }, result.name || "—"),
        el("dt", {}, "Client"), el("dd", { class: "item-name" }, result.client || "—")),
      field("API key", secretInput),
      el("div", { class: "modal-actions" }, copy, close)));

  copy.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(secretInput.value);
      copy.textContent = "Copied";
    } catch {
      secretInput.select();
      copy.textContent = "Select and copy";
    }
  });
  close.addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    secretInput.value = "";
    dialog.remove();
    onClose();
  });

  document.body.append(dialog);
  dialog.showModal();
  secretInput.focus();
  secretInput.select();
}
