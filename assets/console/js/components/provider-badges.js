// Provider identity (names, monogram marks, grouped panels) and child-presence badges, shared by several pages.

import { canonicalProviderId, providerName, PROVIDER_NAME_TABLE } from "./provider-names.js";
import { el } from "../core/dom.js";
import { api } from "../core/api.js";
import { authLabel, authTone, checkingBadge, isCheckingUnknown, withCheckingDetail } from "../core/format.js";

const CHILD_PRESENCE = {
  waiting: { tone: "", label: "Waiting for child" },
  disconnected: { tone: "warning", label: "Disconnected" },
  revoked: { tone: "negative", label: "Revoked" },
  not_enabled: { tone: "warning", label: "Not enabled on child" },
  not_enrolled: { tone: "warning", label: "Child not enrolled" },
  online: { tone: "positive", label: "Online" },
};

function lastSeen(heartbeat) {
  const seconds = Math.floor((Date.now() - Date.parse(heartbeat)) / 1000);
  if (!Number.isFinite(seconds)) return null;
  if (seconds < 60) return "last seen just now";
  if (seconds < 3600) return `last seen ${Math.floor(seconds / 60)}m ago`;
  if (seconds < 86400) return `last seen ${Math.floor(seconds / 3600)}h ago`;
  return `last seen ${Math.floor(seconds / 86400)}d ago`;
}

export function childPresenceBadge(state, heartbeat) {
  const badge = CHILD_PRESENCE[state];
  if (!badge) return null;
  return { ...badge, detail: state === "disconnected" ? lastSeen(heartbeat) : null };
}

export function childConnectionBadge(state) {
  if (state?.child_state !== "online") {
    return childPresenceBadge(state?.child_state, state?.last_heartbeat);
  }
  if (isCheckingUnknown(state)) return checkingBadge();
  if (state.auth === "unknown") {
    return state.last_error
      ? { tone: "warning", label: "unknown", detail: state.last_error }
      : { tone: "", label: "Login not checked" };
  }
  return withCheckingDetail({
    tone: authTone(state.auth),
    label: state.auth === "logged_out" ? "Logged out" : authLabel(state),
  }, state);
}

export async function loadChildConnectionBadges(config) {
  if (!Object.values(config.connections || {}).some((conn) => conn.on?.startsWith("child:"))) {
    return new Map();
  }
  try {
    const { connections } = await api.connections();
    return new Map(connections.map((conn) => [conn.id, childConnectionBadge(conn.state)]));
  } catch (_error) {
    return new Map();
  }
}

export function aliasDriver(config, alias) {
  const driver = config.connections?.[alias?.connection]?.driver;
  return { claude: "claude.agent-sdk", codex: "codex.app-server", acp: "cli.acp", openai: "openai" }[driver] || driver || null;
}

export function aliasChildBadge(config, preset, childBadges) {
  return childBadges.get(preset?.connection);
}

export const KNOWN_PROVIDERS = Object.keys(PROVIDER_NAME_TABLE);
// One colour per company: the monogram tile is the only colour on a provider panel.
export const PROVIDER_TONES = new Map([
  ["claude", "claude"], ["codex", "openai"], ["antigravity", "google"],
  ["cursor", "cursor"], ["grok", "xai"],
]);

const API_PROVIDERS = new Map([
  ["anthropic", ["Anthropic", "claude"]],
  ["openai", ["OpenAI", "openai"]],
]);

export function orderedProviderIds(ids, config) {
  return [...new Set([...(config.settings?.provider_order || []), ...ids])];
}

export function providerOf(connectionOrRoute, config) {
  const item = connectionOrRoute || {};
  const connection = config.connections?.[item.connection] || item;
  let provider = (connection.provider || item.provider
    || (item.driver ? config.catalog?.drivers?.[item.driver]?.provider || item.driver.split(".")[0] : ""))?.toLowerCase();
  provider = canonicalProviderId(provider);
  if (provider === "openai" && (connection.auth?.type === "subscription" || connection.kind === "subscription")) provider = "codex";
  return Object.hasOwn(PROVIDER_NAME_TABLE, provider) || API_PROVIDERS.has(provider) ? provider : "other";
}

// Group ids ("other", API-key groups) are not providers, so they carry no vendor.
// Only a real unknown provider id (a custom ACP provider) is labelled with the Custom vendor.
function panelIdentity(id) {
  const api = API_PROVIDERS.get(id);
  if (api) return { product: api[0], vendor: "", mark: api[0], tone: api[1] };
  if (id === "other") return { product: "Other", vendor: "", mark: "Other", tone: "other" };
  const key = canonicalProviderId(id);
  if (Object.hasOwn(PROVIDER_NAME_TABLE, key)) {
    const { product, vendor } = providerName(key);
    // The monogram takes the company letter (A, O, G, X) for company tiles; others keep their product letter.
    const company = PROVIDER_TONES.get(key);
    return { product, vendor, mark: company ? vendor : product, tone: company || "other" };
  }
  const { product } = providerName(id, { displayName: id });
  return { product, vendor: "Custom", mark: product, tone: "other" };
}

export function providerPanelHead(id, countLabel) {
  const { product, vendor, mark, tone } = panelIdentity(id);
  const label = vendor ? `${product} (${vendor})` : product;
  const head = el("div", { class: "family-head" },
    el("span", { class: `provider-mark is-${tone}`, "aria-hidden": "true" }, (mark || product).slice(0, 1).toUpperCase()),
    el("span", { class: "provider-title" },
      el("span", { class: "family-name" }, product),
      vendor ? el("span", { class: "provider-vendor" }, vendor) : null),
    el("span", { class: "family-counts" }, countLabel));
  return { head, label };
}

export function groupProviderItems(items, resolveProvider, config) {
  const groups = new Map();
  for (const item of items) {
    const id = resolveProvider(item);
    if (!groups.has(id)) groups.set(id, []);
    groups.get(id).push(item);
  }
  const order = orderedProviderIds([...KNOWN_PROVIDERS, ...groups.keys()], config);
  return [...order.filter((id) => id !== "other"), "other"]
    .filter((id) => groups.has(id))
    .map((id) => [id, groups.get(id)]);
}

export function providerPanels(items, resolveProvider, config, [singular, plural], renderRow) {
  return groupProviderItems(items, resolveProvider, config).map(([id, group]) => {
    const { head, label } = providerPanelHead(id, `${group.length} ${group.length === 1 ? singular : plural}`);
    return el("section", {
      class: "family-section grouped-provider", "data-provider": id, "aria-label": label,
    }, head, el("div", { class: "family-body rows" }, group.map(renderRow)));
  });
}

/** `CLI <version>` from any raw version string; the raw text stays in the title. */
export function cliVersionLabel(raw) {
  const version = raw?.match(/\d+(?:\.\d+)+(?:-[a-z0-9]+(?:[.-][a-z0-9]+)*)?/i)?.[0];
  return version ? el("span", { class: "small mono muted", title: raw }, `CLI ${version}`) : null;
}
