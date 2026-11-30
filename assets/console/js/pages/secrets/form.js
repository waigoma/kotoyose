// Secrets: the add / replace / move form, shown in a side peek.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { field, textInput } from "../../components/form.js";
import { closePeek, createDirtyTracker, openPeek } from "../../components/peek.js";

/**
 * @param {object} options
 * @param {string} options.title peek title
 * @param {string} [options.subtitle]
 * @param {string} [options.name] prefilled name
 * @param {string} [options.purpose] prefilled note
 * @param {string|null} [options.keyId] master key id, shown under the form
 * @param {() => Promise<void>} options.refresh re-renders the page after a save
 */
export function openSecretPeek({ title, subtitle = null, name = "", purpose = "", keyId = null, refresh }) {
  const tracker = createDirtyTracker();
  const nameInput = textInput(name, {
    placeholder: "provider-api-key", autocomplete: "off", required: true, "aria-label": "Secret name",
  }, { mono: false });
  const purposeInput = textInput(purpose, {
    placeholder: "Optional note (e.g. OpenAI production route)", "aria-label": "Purpose",
  }, { mono: false });
  const valueInput = el("input", {
    class: "input input-mono", type: "password", placeholder: "Paste secret value", autocomplete: "new-password",
    required: true, "aria-label": "Secret value",
  });
  const status = errorLine("");
  const save = el("button", { class: "btn btn-primary", type: "submit" }, "Save secret");

  const submit = async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    status.textContent = "";
    const secretName = nameInput.value.trim();
    const value = valueInput.value;
    if (!secretName) {
      status.textContent = "Secret name is required.";
      return;
    }
    if (!value) {
      status.textContent = "Secret value is required.";
      return;
    }
    save.disabled = true;
    try {
      await api.putSecret(secretName, value, purposeInput.value.trim());
      valueInput.value = "";
      tracker.markClean();
      closePeek({ force: true, skipOnClose: true });
      await refresh();
    } catch (failure) {
      status.textContent = failure.message;
      save.disabled = false;
    }
  };

  const form = el("form", { class: "form", onsubmit: submit },
    field("Name", nameInput),
    field("Purpose", purposeInput),
    field("Value (write-only)", valueInput, {
      hint: el("span", { class: "hint" }, "Encrypted with AES-256-GCM before storage. It is never shown again after saving."),
    }),
    status,
    el("div", { class: "form-actions" },
      el("span", { class: "hint" }, keyId ? `Master key_id: ${keyId}` : null),
      el("div", { class: "form-actions-end" }, save)));
  tracker.attach(form);

  openPeek({ title, subtitle, body: form, isDirty: tracker.isDirty });
  (name ? valueInput : nameInput).focus();
}
