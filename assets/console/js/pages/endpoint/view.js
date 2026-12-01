// Endpoint: the base-URL card and the client list.

import { el } from "../../core/dom.js";
import { dot } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { listRow } from "../../components/list.js";
import { emptyState } from "../../components/states.js";
import { NEW_CLIENT, clientHash, clientSummaryParts, unenrolledPlaces } from "./model.js";

export function baseUrlCard() {
  const baseUrl = `${location.origin}/v1`;
  const copy = el("button", { class: "btn btn-sm", type: "button", onclick: async () => {
    try {
      await navigator.clipboard.writeText(baseUrl);
      copy.textContent = "Copied";
      setTimeout(() => {
        if (copy.isConnected) copy.textContent = "Copy URL";
      }, 1500);
    } catch {
      copy.textContent = "Copy failed";
    }
  } }, "Copy URL");

  return card({
    title: "Inbound endpoint",
    ariaLabel: "Inbound base URL",
    count: "/v1",
    body: el("div", { class: "stack" },
      el("div", { class: "copy-row" }, el("span", { class: "copy-box mono" }, baseUrl), copy),
      el("p", { class: "hint" },
        "Point OpenAI-compatible clients at this base URL with Authorization: Bearer <api-key>.")),
  });
}

function clientRow(client, selectedName, enrolled) {
  const missing = unenrolledPlaces(client, enrolled);
  return listRow({
    title: client.name,
    sub: clientSummaryParts(client).join(" · "),
    chips: client.active_keys || [],
    href: clientHash(client.name),
    selected: client.name === selectedName,
    meta: [
      missing.length ? [dot("warning"), el("span", { class: "small" }, `No enrolled child for ${missing.join(", ")}`)] : null,
      el("span", { class: "small muted" }, "Edit"),
    ],
  });
}

export function clientsCard(clients, selectedName, enrolled) {
  const add = el("a", { class: "btn btn-sm btn-primary", href: clientHash(NEW_CLIENT) }, "New client");
  return card({
    title: "Clients",
    ariaLabel: "Clients",
    count: clients.length,
    actions: add,
    flush: true,
    body: clients.length === 0
      ? emptyState("No clients configured yet. Create one to scope API keys and workspace access.")
      : el("div", { class: "rows" }, clients.map((client) => clientRow(client, selectedName, enrolled))),
  });
}
