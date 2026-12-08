// Connection status and Providers-page links shared by the Providers page and the Dashboard.

import { encodeSegment } from "../core/api.js";
import { authLabel, authTone, checkingBadge, isCheckingUnknown, withCheckingDetail } from "../core/format.js";
import { canonicalProviderId } from "./provider-names.js";
import { childConnectionBadge } from "./provider-badges.js";

const CLAUDE_SUBSCRIPTION_PROVIDERS = new Set(["claude", "anthropic"]);

export function isClaudeSubscription(provider, kind) {
  return kind === "subscription" && CLAUDE_SUBSCRIPTION_PROVIDERS.has(String(provider || "").trim().toLowerCase());
}

const DRIVER_PROVIDERS = {
  "claude.agent-sdk": "claude",
  "codex.app-server": "codex",
};

export function connectionProviderId(conn, config) {
  const { driver, provider } = conn;
  if (driver === "openai") return "openai_compat";
  return canonicalProviderId(provider || config?.catalog?.drivers?.[driver]?.provider
    || DRIVER_PROVIDERS[driver] || driver || "claude");
}

export function providerHash(id) {
  return `#/providers/${encodeSegment(canonicalProviderId(id))}`;
}

export function connectionHash(id, provider) {
  return `${providerHash(provider)}/connection/${encodeSegment(id)}`;
}

export const CONNECTION_AUTH_LABELS = {
  subscription: "Login",
  api_key: "API key",
  local_llm: "Local LLM",
  endpoint: "Local LLM",
};

function isKeyOrEndpointConnection(conn) {
  return Boolean(conn && (conn.kind === "api_key" || conn.kind === "endpoint" || conn.kind === "local_llm"));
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
