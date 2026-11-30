import { svgEl } from "../../core/dom.js";

export const NEW_CONNECTION = "new";
const DRIVERS_OPEN_KEY = "kotoyose.console.providers.drivers-open";

export function loadDriversOpen() {
  try {
    return new Set(JSON.parse(window.localStorage.getItem(DRIVERS_OPEN_KEY) || "[]"));
  } catch {
    return new Set();
  }
}

export function saveDriversOpen(open) {
  try {
    window.localStorage.setItem(DRIVERS_OPEN_KEY, JSON.stringify([...open]));
  } catch {
    // Remembering is a convenience; the page works without storage.
  }
}
export const CONNECTION_KIND_LABELS = { subscription: "subscription", api_key: "api key", endpoint: "endpoint" };
export const CONNECTION_KINDS = ["subscription", "api_key", "endpoint"];
export const ENDPOINT_ONLY_PROVIDERS = new Set(["openai_compat"]);
const COLLAPSED_STORAGE_KEY = "kotoyose.console.providers.collapsed";

export function cliConnection(catalog, provider, kind) {
  const key = String(provider || "").trim().toLowerCase();
  return kind === "subscription" && Object.hasOwn(catalog, key) ? catalog[key] : null;
}

export function loadCollapsedProviders() {
  try {
    const saved = JSON.parse(window.localStorage.getItem(COLLAPSED_STORAGE_KEY));
    if (Array.isArray(saved)) return new Map(saved.map((id) => [String(id), true]));
    return new Map(Object.entries(saved || {}).filter(([, collapsed]) => typeof collapsed === "boolean"));
  } catch {
    return new Map();
  }
}

export function saveCollapsedProviders(collapsedProviders) {
  try {
    window.localStorage.setItem(COLLAPSED_STORAGE_KEY, JSON.stringify(Object.fromEntries(collapsedProviders)));
  } catch {
    // Ignore storage failures (e.g. private browsing).
  }
}

export function chevronIcon() {
  const props = {
    width: "16",
    height: "16",
    viewBox: "0 0 16 16",
    fill: "none",
    stroke: "currentColor",
    "stroke-width": "1.5",
    "stroke-linecap": "round",
    "stroke-linejoin": "round",
    "aria-hidden": "true",
    focusable: "false",
  };
  return svgEl("svg", props,
    svgEl("path", { d: "M5 6.5L8 9.5l3-3" }));
}

function routesUsingConnection(config, connId) {
  return Object.entries(config.aliases || {})
    .filter(([, route]) => route && route.connection === connId)
    .map(([name]) => name)
    .sort();
}

export function normalizeConnections(config, connResponse) {
  if (connResponse && Array.isArray(connResponse.connections)) {
    return connResponse.connections.map((conn) => ({ ...conn, routes: routesUsingConnection(config, conn.id) }));
  }
  return Object.entries(config.connections || {})
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([id, conn]) => ({
      id,
      ...conn,
      routes: routesUsingConnection(config, id),
    }));
}

