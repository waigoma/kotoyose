// Secrets: the managed-secrets and not-managed cards.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { dot } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { confirmButton } from "../../components/confirm.js";
import { attachmentTags, dataTable, rowMeta } from "../../components/list.js";
import { emptyState, errorLine, errorState } from "../../components/states.js";
import { openSecretPeek } from "./form.js";
import { formatMasked, updatedStamp } from "./model.js";

function updatedMeta(entry) {
  if (!entry.set) return null;
  return rowMeta(
    updatedStamp(entry.updated_at) ? el("span", { class: "mono" }, updatedStamp(entry.updated_at)) : null,
    entry.updated_by ? `by ${entry.updated_by}` : null,
    entry.version ? el("span", { class: "mono" }, `v${entry.version}`) : null);
}

function secretRow(entry, { keyId, refresh, status }) {
  const usedBy = entry.used_by || [];
  const replace = el("button", {
    class: "btn btn-sm", type: "button",
    onclick: () => openSecretPeek({
      title: entry.set ? "Replace secret" : "Set secret",
      subtitle: entry.name,
      name: entry.name,
      purpose: entry.purpose || "",
      keyId,
      refresh,
    }),
  }, entry.set ? "Replace" : "Set");
  const remove = confirmButton({
    label: "Delete",
    className: "btn btn-sm btn-quiet-danger",
    status,
    onConfirm: async () => {
      await api.deleteSecret(entry.name);
      await refresh();
    },
  });
  remove.disabled = usedBy.length > 0 || !entry.set;
  remove.title = usedBy.length > 0 ? `In use by: ${usedBy.join(", ")}` : "Delete secret";
  return [
    el("span", { class: "item-name" }, entry.name),
    el("span", { class: "small secondary" }, entry.purpose || ""),
    el("span", { class: "row-status small" }, dot(entry.set ? "positive" : "warning"), entry.set ? "Set" : "Not set"),
    el("span", { class: "mono small" }, formatMasked(entry)),
    el("span", { class: "small muted" }, updatedMeta(entry)),
    attachmentTags(usedBy),
    el("div", { class: "row-actions" }, replace, remove),
  ];
}

const MANAGED_COLUMNS = ["Name", "Purpose", "Status", "Value", "Updated", "Used by", "Actions"]
  .map((label) => ({ label }));

/**
 * @param {object} options
 * @param {Array} options.secrets
 * @param {Error|null} options.storeError set when the secret store is disabled
 * @param {string|null} options.keyId
 * @param {() => Promise<void>} options.refresh
 */
export function managedSecretsCard({ secrets, storeError, keyId, refresh }) {
  const disabled = storeError !== null;
  const status = errorLine("");
  const add = el("button", {
    class: "btn btn-sm btn-primary", type: "button", disabled,
    onclick: () => openSecretPeek({ title: "Add secret", keyId, refresh }),
  }, "Add secret");

  let body;
  if (disabled) {
    body = el("div", {},
      errorState(`Secret store disabled: ${storeError.message}`),
      el("p", { class: "hint card-body" },
        "Configure $CREDENTIALS_DIRECTORY/kotoyose-master or KOTOYOSE_MASTER_KEY_FILE (mode 0600) to enable encrypted secrets."));
  } else if (secrets.length === 0) {
    body = emptyState("No secrets stored yet.");
  } else {
    body = el("div", {}, status,
      dataTable(MANAGED_COLUMNS, secrets.map((entry) => secretRow(entry, { keyId, refresh, status }))));
  }
  return card({
    title: "Managed secrets", ariaLabel: "Managed secrets", count: secrets.length, actions: add, flush: true, body,
  });
}

/** References that still use `env:NAME` or a literal value, each with a button that pre-fills the add form. */
export function unmanagedCard({ items, disabled, keyId, refresh }) {
  const rows = items.map((item) => [
    el("span", { class: "item-name" }, item.label),
    el("span", { class: "mono small secondary" }, item.current),
    el("span", { class: "mono small muted" }, `secret:${item.suggested_name}`),
    el("button", {
      class: "btn btn-sm", type: "button", disabled,
      onclick: () => openSecretPeek({
        title: "Move to Secrets",
        subtitle: item.label,
        name: item.suggested_name,
        purpose: `Moved from ${item.label}`,
        keyId,
        refresh,
      }),
    }, "Move to Secrets"),
  ]);
  const body = items.length === 0
    ? emptyState("No unmanaged env: or literal credentials detected.")
    : el("div", {},
      el("p", { class: "hint card-body" },
        "These references still use env:NAME or literal values. Pre-fill a secret here, paste the value yourself, then point the route or MCP at the new secret reference."),
      dataTable(["Reference", "Current source", "Suggested secret", "Action"].map((label) => ({ label })), rows));
  return card({
    title: "Not managed — move to Secrets",
    ariaLabel: "Not managed — move to Secrets",
    count: items.length,
    flush: true,
    body,
  });
}
