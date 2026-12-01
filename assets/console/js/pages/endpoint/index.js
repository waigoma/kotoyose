// Endpoint: inbound OpenAI-compatible base URL, client API keys, and editable clients.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { card } from "../../components/card.js";
import { pageHeader } from "../../components/page.js";
import { errorState, loadingState } from "../../components/states.js";
import { openClientPeek } from "./client-peek.js";
import { keysCard } from "./keys.js";
import { baseUrlCard, clientsCard } from "./view.js";

export { NEW_CLIENT, clientHash } from "./model.js";

/** `child:<name>` places of enrolled children, or null when the children could not be loaded. */
async function loadEnrolledPlaces() {
  try {
    const { children } = await api.children();
    return new Set(children.filter((child) => !child.revoked).map((child) => `child:${child.name}`));
  } catch {
    return null;
  }
}

export async function renderEndpoint(main, { config = {}, rest = [], refresh }) {
  main.append(pageHeader({
    title: "Endpoint",
    subtitle: "Kotoyose inbound API base URL, client API keys, and client policies.",
  }));
  const body = el("div", { class: "page-stack" }, card({ title: "Inbound endpoint", flush: true, body: loadingState() }));
  main.append(body);

  let keysData;
  let clientsData;
  let enrolled;
  try {
    [keysData, clientsData, enrolled] = await Promise.all([api.apiKeys(), api.clients(), loadEnrolledPlaces()]);
  } catch (error) {
    if (!main.isConnected) return;
    const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => refresh() }, "Retry");
    body.replaceChildren(card({
      title: "Endpoint", flush: true, body: errorState(`Could not load API key data: ${error.message}`, retry),
    }));
    return;
  }
  if (!main.isConnected) return;

  const clients = clientsData?.clients || [];
  const selectedName = rest[0] === "clients" ? (rest[1] || null) : null;
  body.replaceChildren(
    baseUrlCard(),
    keysCard(keysData, clients, refresh),
    clientsCard(clients, selectedName, enrolled));
  openClientPeek({ config, selectedName, clients, enrolled, refresh });
}
