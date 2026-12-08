// Connection status and Providers-page links shared by the Providers page and the Dashboard.

import { encodeSegment } from "../core/api.js";
import { authLabel, authTone, checkingBadge, isCheckingUnknown, withCheckingDetail } from "../core/format.js";
import { providerName } from "./provider-names.js";
import { childConnectionBadge } from "./provider-badges.js";

const CLAUDE_SUBSCRIPTION_PROVIDERS = new Set(["claude", "anthropic"]);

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
  { key: "claude", label: providerName("claude").product, monogram: "C", defaultProvider: "claude" },
  { key: "openai", label: providerName("codex").product, monogram: "O", defaultProvider: "codex" },
  { key: "google", label: providerName("antigravity").product, monogram: "G", defaultProvider: "antigravity" },
  { key: "cursor", label: providerName("cursor").product, monogram: "Cu", defaultProvider: "cursor" },
  { key: "grok", label: providerName("grok").product, monogram: "Gk", defaultProvider: "grok" },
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
  const base = `#/providers/${encodeSegment(driver)}`;
  return qs ? `${base}?${qs}` : base;
}

export function connectionHash(id, filter = {}) {
  const qs = filterQueryString(filter);
  const base = `#/providers/connection/${encodeSegment(id)}`;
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

function isKeyOrEndpointConnection(conn) {
  return Boolean(conn && (conn.kind === "api_key" || conn.kind === "endpoint"));
}

export function connectionAuthBadge(conn, setSecretNames) {
  const state = (conn && conn.state) || {};
  const childBadge = childConnectionBadge(state);
  if (childBadge) return childBadge;
  if (isCheckingUnknown(state)) return checkingBadge();
  return withCheckingDetail(settledAuthBadge(conn, state, setSecretNames), state);
}

function settledAuthBadge(conn, state, setSecretNames) {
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
