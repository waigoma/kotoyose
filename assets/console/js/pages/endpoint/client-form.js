// Endpoint: create / edit form for one client.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { checkbox, field, selectInput, textInput } from "../../components/form.js";
import { confirmButton } from "../../components/confirm.js";
import { errorLine } from "../../components/states.js";
import { modelsField, placesField, workspaceDirsField } from "./client-fields.js";
import { CLIENT_NAME_RE, SURFACE_OPTIONS, clientHash } from "./model.js";

const EMPTY_CLIENT = { name: "", aliases: [], places: ["isolated"], max_surface: null, workspace_roots: [], active_keys: [] };

/** Delete button for an existing client; disabled (with the reason) while active API keys are bound to it. */
function deleteClientControl(client, { status, tracker, setBusy }) {
  const activeKeys = client.active_keys || [];
  if (activeKeys.length > 0) {
    const button = el("button", {
      class: "btn btn-quiet-danger", type: "button", disabled: true,
      title: `Bound to active API keys: ${activeKeys.join(", ")}`,
    }, "Delete client");
    const hint = el("span", { class: "hint" },
      `Delete disabled: bound to active API key${activeKeys.length === 1 ? "" : "s"} (${activeKeys.join(", ")}).`);
    return { button, hint };
  }
  const button = confirmButton({
    label: "Delete client",
    confirmLabel: "Confirm delete",
    status,
    setBusy,
    onConfirm: async () => {
      await api.deleteClient(client.name);
      tracker.markClean();
      location.hash = "#/endpoint";
    },
  });
  return { button, hint: null };
}

function buildPayload(existing, controls) {
  const payload = {
    aliases: controls.models.read(),
    places: controls.places.read(),
    max_surface: controls.surface.value || null,
    allow_full: controls.allowFull.checked,
    workspace_roots: controls.workspaces.read(),
  };
  if (existing?.scopes !== undefined) payload.scopes = existing.scopes;
  return payload;
}

/**
 * @param {object} config console config (aliases, pools)
 * @param {object|null} existing the client being edited, or null to create one
 * @param {Set<string>|null} enrolled `child:<name>` places of enrolled children, null when unknown
 * @param {() => Promise<void>} refresh
 * @param {{attach: Function, markDirty: Function, markClean: Function}} tracker
 */
export function clientForm(config, existing, enrolled, refresh, tracker) {
  const isNew = existing === null;
  const start = existing || EMPTY_CLIENT;
  const status = errorLine("");

  const name = textInput(start.name, {
    required: true, pattern: CLIENT_NAME_RE.source, placeholder: "my-client", disabled: !isNew, "aria-label": "Client name",
  }, { mono: false });
  const controls = {
    models: modelsField(config, start.aliases, () => tracker.markDirty()),
    places: placesField(start, enrolled),
    surface: selectInput(start.max_surface || "read", SURFACE_OPTIONS.map(([value]) => value), { "aria-label": "Max permission" }),
    allowFull: checkbox(start.allow_full, { "aria-label": "Allow full" }),
    workspaces: workspaceDirsField(start.workspace_roots, () => tracker.markDirty()),
  };
  for (const option of controls.surface.children) {
    option.textContent = SURFACE_OPTIONS.find(([value]) => value === option.value)?.[1] || option.value;
  }

  const save = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create client" : "Save changes");
  const remove = isNew ? null : deleteClientControl(start, { status, tracker, setBusy: (busy) => { save.disabled = busy; } });

  const submit = async (event) => {
    event.preventDefault();
    status.textContent = "";
    const clientName = isNew ? name.value.trim() : start.name;
    if (!CLIENT_NAME_RE.test(clientName)) {
      status.textContent = "Client name must use lowercase letters, digits, and hyphens (start with letter/digit).";
      return;
    }
    save.disabled = true;
    try {
      await api.putClient(clientName, buildPayload(existing, controls));
      tracker.markClean();
      const target = clientHash(clientName);
      if (location.hash === target) await refresh();
      else location.hash = target;
    } catch (failure) {
      status.textContent = failure.message;
    } finally {
      save.disabled = false;
    }
  };

  const form = el("form", { class: "form", onsubmit: submit },
    el("div", { class: "form-grid" },
      field("Name", name, {
        wide: true,
        hint: el("span", { class: "hint" }, isNew
          ? "Lowercase letters, digits, and hyphens (max 64 chars)."
          : "Client names cannot be changed after creation."),
      }),
      controls.models.node,
      controls.places.node,
      field("Max permission", controls.surface),
      el("div", { class: "field" },
        el("span", { class: "field-label" }, "Full permission"),
        el("label", { class: "check-row" }, controls.allowFull, el("span", {}, "Allow full"))),
      controls.workspaces.node),
    status,
    remove?.hint,
    el("div", { class: "form-actions" },
      el("div", { class: "form-actions-end" }, remove?.button, save)));
  tracker.attach(form);
  return form;
}
