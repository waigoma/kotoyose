// Endpoint: the side peek that creates or edits a client.

import { el } from "../../core/dom.js";
import { placeGateMessage } from "../../core/format.js";
import { formSection } from "../../components/form.js";
import { dataTable, rowMeta } from "../../components/list.js";
import { createDirtyTracker, openPeek } from "../../components/peek.js";
import { emptyState, errorState } from "../../components/states.js";
import { clientForm } from "./client-form.js";
import { keyStatus } from "./keys.js";
import { NEW_CLIENT, clientSummaryParts } from "./model.js";

function boundKeysSection(client) {
  const keys = client.keys || [];
  return formSection({
    title: "Bound API keys",
    fields: keys.length === 0
      ? emptyState("No API keys belong to this client.")
      : dataTable([{ label: "Name" }, { label: "Key" }, { label: "Status" }], keys.map((key) => [
        el("span", { class: "item-name" }, key.name),
        el("span", { class: "mono small" }, `${key.prefix || "kys_"}…${key.last4 || ""}`),
        el("span", { class: "small" }, keyStatus(key)),
      ])),
  });
}

function blockedModelsSection(client) {
  const blocked = Object.entries(client.place_blocked_models || {});
  if (blocked.length === 0) return null;
  return el("div", { class: "field-stack" },
    el("span", { class: "field-label" }, "Aliases hidden by saved places"),
    el("ul", {}, blocked.map(([alias, places]) =>
      el("li", {}, el("strong", {}, alias), " — ", placeGateMessage(places)))));
}

/** Open the peek for `selectedName` (a client, or NEW_CLIENT); does nothing without a selection. */
export function openClientPeek({ config, selectedName, clients, enrolled, refresh }) {
  if (!selectedName) return;
  const onClose = () => { location.hash = "#/settings/endpoint"; };
  const isNew = selectedName === NEW_CLIENT;
  const existing = isNew ? null : clients.find((client) => client.name === selectedName);
  if (!isNew && !existing) {
    openPeek({
      title: selectedName,
      subtitle: "Not found",
      body: el("div", { class: "stack" },
        errorState(`Client "${selectedName}" was not found.`),
        el("a", { href: "#/settings/endpoint" }, "Back to Endpoint")),
      onClose,
    });
    return;
  }

  const tracker = createDirtyTracker();
  const body = [clientForm(config, existing, enrolled, refresh, tracker)];
  if (existing) body.push(blockedModelsSection(existing), boundKeysSection(existing));
  openPeek({
    title: isNew ? "New client" : existing.name,
    subtitle: isNew
      ? "Define allowed models, places, permission ceiling, and workspace directories."
      : rowMeta(clientSummaryParts(existing).slice(1)), // the models are listed in the form below
    body: body.filter(Boolean),
    onClose,
    isDirty: tracker.isDirty,
  });
}
