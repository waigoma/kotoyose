// Endpoint: client API keys (create form and table).

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { timeLabel } from "../../core/format.js";
import { dot } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { confirmButton } from "../../components/confirm.js";
import { field, textInput } from "../../components/form.js";
import { dataTable, rowMeta } from "../../components/list.js";
import { emptyState, errorLine } from "../../components/states.js";
import { showCreatedKeyDialog } from "./key-dialog.js";

/** Active / revoked marker shared by the key table and the client's bound-key list. */
export function keyStatus(key) {
  const revoked = Boolean(key.revoked_at);
  return el("span", { class: "row-status" },
    dot(revoked ? "negative" : "positive"),
    revoked ? rowMeta("Revoked", el("span", { class: "mono" }, timeLabel(key.revoked_at))) : "Active");
}

function keyAction(key, status, reload) {
  const revoked = Boolean(key.revoked_at);
  return confirmButton({
    label: revoked ? "Delete" : "Revoke",
    className: `btn btn-sm${revoked ? " btn-quiet-danger" : ""}`,
    status,
    onConfirm: async () => {
      await (revoked ? api.deleteApiKey(key.name) : api.revokeApiKey(key.name));
      await reload();
    },
  });
}

function createKeyForm(clientNames, reload) {
  const error = errorLine("");
  const name = textInput("", {
    required: true, pattern: "^[A-Za-z0-9_.-]+$", placeholder: "key-name", "aria-label": "Key name",
  }, { mono: false });
  const client = el("select", { class: "input", required: true, "aria-label": "Client" },
    clientNames.length === 0
      ? el("option", { value: "" }, "No clients configured")
      : clientNames.map((value) => el("option", { value }, value)));
  const submit = el("button", { class: "btn btn-primary", type: "submit", disabled: clientNames.length === 0 }, "Create key");

  return el("form", { class: "form", onsubmit: async (event) => {
    event.preventDefault();
    error.textContent = "";
    const keyName = name.value.trim();
    if (!keyName) {
      error.textContent = "Key name is required.";
      return;
    }
    if (!client.value) {
      error.textContent = "Client is required.";
      return;
    }
    submit.disabled = true;
    try {
      const result = await api.createApiKey(keyName, client.value);
      name.value = "";
      showCreatedKeyDialog(result, reload);
    } catch (failure) {
      error.textContent = failure.message;
    } finally {
      submit.disabled = false;
    }
  } },
  el("div", { class: "inline-form" }, field("Name", name), field("Client", client), submit),
  error);
}

function keysTable(keys, status, reload) {
  const columns = [
    { label: "Name" }, { label: "Client" }, { label: "Key" }, { label: "Created" }, { label: "Last used" },
    { label: "Status" }, { label: "Action", className: "action-cell" },
  ];
  return dataTable(columns, keys.map((row) => [
    el("span", { class: "item-name" }, row.name),
    el("span", { class: "item-name" }, row.client || "Unbound (re-issue)"),
    el("span", { class: "mono small" }, `${row.prefix}…${row.last4}`),
    el("span", { class: "mono small" }, timeLabel(row.created_at)),
    el("span", { class: "mono small" }, row.last_used_at ? timeLabel(row.last_used_at) : "Never"),
    el("span", { class: "small" }, keyStatus(row)),
    keyAction(row, status, reload),
  ]));
}

export function keysCard(data, clients, reload) {
  const keys = data.keys || [];
  const clientNames = clients.length > 0 ? clients.map((client) => client.name).sort() : (data.clients || []);
  const status = errorLine("");
  return card({
    title: "API keys",
    ariaLabel: "API keys",
    count: keys.length,
    flush: true,
    body: el("div", {},
      el("div", { class: "card-body detail-body" },
        createKeyForm(clientNames, reload),
        keys.length === 0 ? null : [status, keysTable(keys, status, reload)]),
      keys.length === 0 ? emptyState("No client API keys yet.") : null),
  });
}
