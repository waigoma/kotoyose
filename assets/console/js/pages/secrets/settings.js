// Secrets: server-wide settings (Anthropic token and base URL), loaded separately from the secret store.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { card } from "../../components/card.js";
import { field, textInput } from "../../components/form.js";
import { errorState, loadingState } from "../../components/states.js";

function settingsForm(settings, refresh) {
  const tokenSet = Boolean(settings.anthropic_auth_token?.set);
  // No `value` attribute: the write-only token must never be reflected into the DOM.
  const token = el("input", {
    class: "input input-mono", type: "password", autocomplete: "new-password", "aria-label": "Anthropic auth token",
  });
  const baseUrl = textInput(settings.anthropic_base_url || "", { "aria-label": "Anthropic base URL" });
  const clear = el("button", { class: "btn btn-quiet-danger", type: "button", disabled: !tokenSet }, "Clear token");
  const save = el("button", { class: "btn btn-primary", type: "submit" }, "Save settings");
  const status = el("p", { class: "small", role: "status" });

  async function update(body) {
    if (save.disabled) return;
    save.disabled = clear.disabled = token.disabled = baseUrl.disabled = true;
    status.className = "small muted";
    status.textContent = "Saving…";
    try {
      await api.saveSettings(body);
      token.value = "";
      await refresh({ notice: "Server settings saved." });
    } catch {
      status.className = "small error";
      status.textContent = "Could not save server settings.";
    } finally {
      save.disabled = token.disabled = baseUrl.disabled = false;
      clear.disabled = !tokenSet;
    }
  }

  clear.addEventListener("click", () => update({ anthropic_auth_token: "" }));
  const submit = (event) => {
    event.preventDefault();
    const body = { anthropic_base_url: baseUrl.value.trim() };
    if (token.value) body.anthropic_auth_token = token.value;
    return update(body);
  };
  return el("form", { class: "card-body form", onsubmit: submit },
    el("div", { class: "form-grid" },
      field("Anthropic auth token", token, {
        hint: el("span", { class: "hint" }, tokenSet ? "Set · Enter a replacement to change it." : "Not set · Write-only."),
      }),
      field("Anthropic base URL", baseUrl)),
    el("div", { class: "form-actions" },
      status, el("div", { class: "form-actions-end" }, clear, save)));
}

/** The "Server settings" card; it shows a loading line until the settings arrive. */
export function serverSettingsCard({ notice, refresh }) {
  const body = el("div", {}, loadingState());
  const section = card({
    title: "Server settings",
    ariaLabel: "Server settings",
    actions: el("span", { class: "small muted", role: "status" }, notice),
    flush: true,
    body,
  });
  const loaded = api.settings().then(
    (settings) => body.replaceChildren(settingsForm(settings, refresh)),
    () => body.replaceChildren(el("div", { class: "card-body" }, errorState("Could not load server settings."))));
  return { node: section, loaded };
}
