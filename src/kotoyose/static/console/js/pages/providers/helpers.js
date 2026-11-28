import { el, svgEl } from "../../dom.js";
import { authLabel, authTone } from "../../format.js";
import { childConnectionBadge } from "../../provider-ui.js";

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
const CLAUDE_SUBSCRIPTION_PROVIDERS = new Set(["claude", "anthropic"]);
const COLLAPSED_STORAGE_KEY = "kotoyose.console.providers.collapsed";

export const PROVIDER_TO_FAMILY = {
  claude: "claude",
  anthropic: "claude",
  codex: "openai",
  openai: "openai",
  antigravity: "google",
  cursor: "cursor",
  grok: "grok",
};

export const PROVIDER_FAMILIES = [
  { key: "claude", label: "Claude", monogram: "C", defaultProvider: "claude" },
  { key: "openai", label: "OpenAI", monogram: "O", defaultProvider: "codex" },
  { key: "google", label: "Google", monogram: "G", defaultProvider: "antigravity" },
  { key: "cursor", label: "Cursor", monogram: "Cu", defaultProvider: "cursor" },
  { key: "grok", label: "Grok Build", monogram: "Gk", defaultProvider: "grok" },
  { key: "other", label: "Other", monogram: "+", defaultProvider: "", optional: true },
];

const VALID_FAMILY_KEYS = new Set(PROVIDER_FAMILIES.map((f) => f.key));

export function familyForProvider(provider) {
  const key = String(provider || "").trim().toLowerCase();
  return Object.hasOwn(PROVIDER_TO_FAMILY, key) ? PROVIDER_TO_FAMILY[key] : "other";
}

export function isClaudeSubscription(provider, kind) {
  return kind === "subscription" && CLAUDE_SUBSCRIPTION_PROVIDERS.has(String(provider || "").trim().toLowerCase());
}

export function cliConnection(catalog, provider, kind) {
  const key = String(provider || "").trim().toLowerCase();
  return kind === "subscription" && Object.hasOwn(catalog, key) ? catalog[key] : null;
}

function filterQueryString(filter = {}) {
  const params = new URLSearchParams();
  if (filter.family && filter.family !== "all" && VALID_FAMILY_KEYS.has(filter.family)) {
    params.set("family", filter.family);
  }
  if (filter.attention) {
    params.set("attention", "1");
  }
  if (filter.provider) {
    params.set("provider", filter.provider);
  }
  return params.toString();
}

export function providersHash(filter = {}) {
  const qs = filterQueryString({ family: filter.family, attention: filter.attention });
  return qs ? `#/providers?${qs}` : "#/providers";
}

export function providerHash(driver, filter = {}) {
  const qs = filterQueryString({ family: filter.family, attention: filter.attention });
  const base = `#/providers/${encodeURIComponent(driver)}`;
  return qs ? `${base}?${qs}` : base;
}

export function connectionHash(id, filter = {}) {
  const qs = filterQueryString(filter);
  const base = `#/providers/connection/${encodeURIComponent(id)}`;
  return qs ? `${base}?${qs}` : base;
}

export function parseFilterFromQuery(query) {
  const params = query instanceof URLSearchParams
    ? query
    : (() => {
        const raw = typeof location !== "undefined" ? String(location.hash || "") : "";
        const idx = raw.indexOf("?");
        return new URLSearchParams(idx >= 0 ? raw.slice(idx + 1) : "");
      })();
  const rawFamily = String(params.get("family") || "").trim().toLowerCase();
  const family = VALID_FAMILY_KEYS.has(rawFamily) ? rawFamily : "all";
  const attentionVal = params.get("attention");
  const attention = attentionVal === "1" || attentionVal === "true";
  const defaultProvider = (params.get("provider") || "").trim();
  return { family, attention, defaultProvider };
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
  return Object.entries(config.routes || {})
    .filter(([, route]) => route && route.connection === connId)
    .map(([name]) => name)
    .sort();
}

export function normalizeConnections(config, connResponse) {
  if (connResponse && Array.isArray(connResponse.connections)) {
    return connResponse.connections;
  }
  return Object.entries(config.connections || {})
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([id, conn]) => ({
      id,
      ...conn,
      routes: routesUsingConnection(config, id),
    }));
}

export function connectionBody(values, catalog = {}) {
  const body = {
    provider: values.provider.trim(),
    kind: values.kind,
  };
  const cli = cliConnection(catalog, body.provider, body.kind);
  if (values.kind === "subscription") {
    if (isClaudeSubscription(body.provider, values.kind)) {
      const mode = values.claudeAuthMode;
      const configDir = (values.configDir || "").trim();
      const secret = (values.secret || "").trim();
      if (mode === "config_dir") {
        if (configDir) body.config_dir = configDir;
      } else if (mode === "secret") {
        if (secret) body.secret = secret;
      } else {
        if (configDir) body.config_dir = configDir;
        if (secret) body.secret = secret;
      }
    } else if (cli?.profile) {
      const configDir = (values.configDir || "").trim();
      if (configDir) body.config_dir = configDir;
      body.profile = values.profile || cli.profile;
      const home = (values.home || "").trim();
      if (home) body.home = home;
    } else {
      const home = (values.home || "").trim();
      if (home) body.home = home;
      if (body.provider.toLowerCase() === "codex") {
        const authFile = (values.authFile || "").trim();
        if (authFile) body.auth_file = authFile;
      }
    }
  } else if (values.kind === "api_key") {
    body.secret = (values.secret || "").trim();
  } else if (values.kind === "endpoint") {
    body.endpoint = (values.endpoint || "").trim();
    body.secret = (values.secret || "").trim();
  }
  body.data_policy = values.dataPolicy;
  const quotaFrom = (values.quotaFrom || "").trim();
  if (quotaFrom) body.quota_from = quotaFrom;
  if (values.showQuota !== undefined) {
    body.show_quota = Boolean(values.showQuota);
  }
  return body;
}

export function field(label, control, { wide = false, hint = null } = {}) {
  return el("label", { class: `field${wide ? " wide" : ""}` },
    el("span", { class: "field-label" }, label),
    control,
    hint);
}

function isKeyOrEndpointConnection(conn) {
  return Boolean(conn && (conn.kind === "api_key" || conn.kind === "endpoint"));
}

export function connectionAuthBadge(conn, setSecretNames) {
  const state = (conn && conn.state) || {};
  const childBadge = childConnectionBadge(state);
  if (childBadge) return childBadge;
  const auth = state.auth || "unknown";
  if (isKeyOrEndpointConnection(conn)) {
    if (auth === "ok") {
      return { tone: "positive", label: "key ok" };
    }
    if (auth === "logged_out" || auth === "expired" || auth === "login_required") {
      return { tone: "negative", label: "key rejected" };
    }
    if (auth === "unknown") {
      if (state.checked_at || state.last_error) {
        return { tone: "warning", label: "unreachable" };
      }
      return { tone: "", label: "not checked" };
    }
    return { tone: authTone(auth), label: authLabel(state) };
  }
  const isClaudeSecret = !String(conn.on || "").startsWith("child:")
    && isClaudeSubscription(conn.provider, conn.kind) && !conn.config_dir;
  if (isClaudeSecret && auth === "unknown") {
    const isEnv = Boolean(conn.secret && conn.secret.startsWith("env:"));
    const configured = isEnv || Boolean(conn.secret && setSecretNames && setSecretNames.has(conn.secret));
    return configured
      ? { tone: "", label: "token set" }
      : { tone: "warning", label: "token missing" };
  }
  return { tone: authTone(auth), label: authLabel(state) };
}

export function isExpiredByTimestamp(state) {
  if (!state || !state.expires_at) return false;
  const diffMs = new Date(state.expires_at).getTime() - Date.now();
  return Number.isFinite(diffMs) && diffMs <= 0;
}

export function connectionAttention(conn, setSecretNames = new Set()) {
  const state = (conn && conn.state) || {};
  const auth = state.auth || "unknown";
  const badge = connectionAuthBadge(conn, setSecretNames);
  const reasons = [];
  let severity = null; // "negative" | "warning" | null

  const flag = (level, reason) => {
    reasons.push(reason);
    if (level === "negative" || severity === null) {
      severity = level;
    }
  };

  if (state.child_state && badge.tone === "warning" && state.child_state !== "online") {
    flag("warning", badge.label);
  } else if (state.child_state === "revoked") {
    flag("negative", badge.label);
  } else if (
    auth === "expired"
    || auth === "logged_out"
    || auth === "login_required"
    || isExpiredByTimestamp(state)
    || badge.label === "expired"
  ) {
    flag("negative", badge.label === "ok" ? "expired" : badge.label);
  } else if (badge.label === "token missing") {
    flag("warning", "token missing");
  } else if (badge.label === "unreachable") {
    flag("warning", "unreachable");
  } else if (auth === "expiring") {
    flag("warning", "expiring");
  }

  if (state.last_error) {
    flag("negative", "error");
  }

  if (conn && conn.show_quota !== false) {
    const quota = Array.isArray(state.quota) ? state.quota : [];
    const hasHotQuota = quota.some((win) => (
      win
      && win.used_percent !== null
      && win.used_percent !== undefined
      && Number.isFinite(Number(win.used_percent))
      && Number(win.used_percent) >= 90
    ));
    if (hasHotQuota) {
      flag("negative", "quota >= 90%");
    }
  }

  return {
    needsAttention: reasons.length > 0,
    severity,
    reasons,
  };
}
