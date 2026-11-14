// Providers: manage Connections (accounts & endpoints) and inspect installed machine drivers.

import { api } from "../api.js";
import { dot, el, errorLine } from "../dom.js";
import {
  authLabel,
  authTone,
  bytesLabel,
  resetLabel,
  sanctionOf,
  timeLabel,
} from "../format.js";
import { createDirtyTracker, createSettingsDisclosure, openPeek } from "../peek.js";

const NEW_CONNECTION = "new";
const KNOWN_PROVIDERS = ["claude", "codex", "cursor", "gemini", "antigravity"];
const CONNECTION_KINDS = ["subscription", "api_key", "endpoint"];
const CLAUDE_SUBSCRIPTION_PROVIDERS = new Set(["claude", "anthropic"]);

function isClaudeSubscription(provider, kind) {
  return kind === "subscription" && CLAUDE_SUBSCRIPTION_PROVIDERS.has(String(provider || "").trim().toLowerCase());
}

export function providerHash(driver) {
  return `#/providers/${encodeURIComponent(driver)}`;
}

export function connectionHash(id) {
  return `#/providers/connection/${encodeURIComponent(id)}`;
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

export function connectionBody(values) {
  const body = {
    provider: values.provider.trim(),
    kind: values.kind,
  };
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
  const quotaFrom = (values.quotaFrom || "").trim();
  if (quotaFrom) body.quota_from = quotaFrom;
  return body;
}

function field(label, control, { wide = false, hint = null } = {}) {
  return el("label", { class: `field${wide ? " wide" : ""}` },
    el("span", { class: "field-label" }, label),
    control,
    hint);
}

function quotaResetInfo(win) {
  if (win && win.resets_at) {
    const targetMs = new Date(win.resets_at).getTime();
    const abs = Number.isFinite(targetMs)
      ? new Date(targetMs).toLocaleString([], {
          year: "numeric",
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
          hour12: false,
        })
      : String(win.resets_at);
    const rel = resetLabel(win.resets_at);
    const text = /^\d+[dhm]/.test(rel) ? `in ${rel}` : rel;
    return { text, title: abs };
  }
  if (win && win.resets_text) {
    return { text: win.resets_text, title: win.resets_text };
  }
  return { text: "", title: null };
}

export function renderQuotaRows(quota, { via = null } = {}) {
  const list = Array.isArray(quota) ? quota : [];
  if (list.length === 0) return null;
  return el("div", { class: "quota-rows" },
    via ? el("div", { class: "quota-via hint mono" }, `via ${via}`) : null,
    list.map((win) => {
      const pct = Math.max(0, Math.min(100, Math.round(Number(win.used_percent) || 0)));
      const dotTone = pct >= 90 ? "negative" : pct >= 70 ? "warning" : "positive";
      const fillTone = pct >= 90 ? "danger" : pct >= 70 ? "warning" : "ok";
      const label = win.label || win.window || "quota";
      const reset = quotaResetInfo(win);
      return el("div", { class: "quota-win" },
        dot(dotTone),
        el("span", { class: "quota-label", title: label }, label),
        el("div", { class: "quota-track" },
          el("div", { class: `quota-fill ${fillTone}`, style: `width: ${pct}%` })),
        el("span", { class: "quota-pct mono" }, `${pct}% used`),
        el("span", { class: "quota-reset mono", title: reset.title }, reset.text));
    }));
}

function connectionAuthBadge(conn, setSecretNames) {
  const state = (conn && conn.state) || {};
  const auth = state.auth || "unknown";
  const isClaudeSecret = isClaudeSubscription(conn.provider, conn.kind) && !conn.config_dir;
  if (isClaudeSecret && auth === "unknown") {
    const isEnv = Boolean(conn.secret && conn.secret.startsWith("env:"));
    const configured = isEnv || Boolean(conn.secret && setSecretNames && setSecretNames.has(conn.secret));
    return configured
      ? { tone: "", label: "token set" }
      : { tone: "warning", label: "token missing" };
  }
  return { tone: authTone(auth), label: authLabel(state) };
}

function probeConnectionControl(id, refresh, statusEl, onError = null) {
  const button = el("button", { class: "btn btn-sm", type: "button" }, "Check now");
  button.addEventListener("click", async (event) => {
    event.preventDefault();
    event.stopPropagation();
    button.disabled = true;
    button.textContent = "Checking…";
    if (statusEl) statusEl.textContent = "";
    if (onError) onError(false);
    try {
      await api.probeConnection(id);
      await refresh();
    } catch (failure) {
      button.disabled = false;
      button.textContent = "Check now";
      if (statusEl) statusEl.textContent = failure.message;
      if (onError) onError(true);
    }
  });
  return button;
}

function connectionRow(conn, selected, refresh, setSecretNames) {
  const routes = conn.routes || [];
  const state = conn.state || {};
  const badge = connectionAuthBadge(conn, setSecretNames);
  const subParts = [conn.provider, conn.kind];
  if (state.plan) subParts.push(`plan: ${state.plan}`);
  if (state.cli_version) subParts.push(state.cli_version);
  if (conn.endpoint) subParts.push(conn.endpoint);
  if (conn.secret) subParts.push(`secret: ${conn.secret}`);
  else if (conn.config_dir) subParts.push(`dir: ${conn.config_dir}`);
  else if (conn.auth_file) subParts.push(`auth: ${conn.auth_file}`);
  else if (conn.home && conn.home !== "default") subParts.push(`home: ${conn.home}`);
  const quotaVia = conn.quota_from || state.quota_via || null;
  if (quotaVia) subParts.push(`via ${quotaVia}`);

  const routeLabel = `${routes.length} ${routes.length === 1 ? "route" : "routes"}`;
  const rowError = el("p", { class: "error small", role: "alert" });
  const bars = renderQuotaRows(state.quota, { via: quotaVia });
  const quotaWrap = el("div", { class: "conn-row-quota", hidden: !bars }, bars, rowError);
  return el("div", {
    class: "row conn-row",
    "aria-current": selected ? "true" : null,
  },
  el("div", { class: "row-main" },
    el("a", { class: "conn-row-link", href: connectionHash(conn.id) },
      el("div", { class: "conn-row-top" },
        el("span", { class: "row-title mono" }, conn.id),
        el("span", { class: "row-status mono small" },
          dot(badge.tone),
          badge.label)),
      el("span", { class: "row-sub" }, subParts.join(" · "))),
    routes.length
      ? el("div", { class: "chips chips-top" }, routes.map((r) => el("span", { class: "chip" }, r)))
      : null),
  el("div", { class: "conn-row-aside" },
    el("span", { class: "row-status mono small muted" },
      dot(routes.length > 0 ? "positive" : ""),
      routeLabel),
    probeConnectionControl(conn.id, refresh, rowError, (hasErr) => {
      quotaWrap.hidden = !bars && !hasErr;
    })),
  quotaWrap);
}

function connectionsListCard(connections, selectedConnId, refresh, setSecretNames) {
  return el("section", { class: "card", "aria-label": "Connection list" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Connections"),
      el("span", { class: "mono small muted" }, String(connections.length))),
    connections.length === 0
      ? el("p", { class: "card-body muted" }, "No connections yet. Create an account or endpoint connection.")
      : el("div", { class: "rows" }, connections.map((conn) => connectionRow(conn, conn.id === selectedConnId, refresh, setSecretNames))));
}

function deleteConnectionControl(id, setBusy, status, onDeleted) {
  let armed = false;
  const button = el("button", { class: "btn btn-danger", type: "button" }, "Delete connection");
  button.addEventListener("click", async () => {
    if (!armed) {
      armed = true;
      button.textContent = "Confirm delete";
      status.textContent = "";
      return;
    }
    status.textContent = "";
    setBusy(true);
    try {
      await api.deleteConnection(id);
      if (typeof onDeleted === "function") onDeleted();
      location.hash = "#/providers";
    } catch (failure) {
      status.textContent = failure.message;
      setBusy(false);
      armed = false;
      button.textContent = "Delete connection";
    }
  });
  return button;
}

function connectionForm(conn, isNew, secretNames, connections, refresh, tracker, { onError = null } = {}) {
  const start = isNew ? { provider: "claude", kind: "subscription", home: "default" } : conn;
  const status = el("p", { class: "error", role: "alert" });
  let claudeAuthMode = (!isNew && start.secret && !start.config_dir) ? "secret" : "config_dir";

  const idInput = el("input", {
    class: "input input-mono",
    type: "text",
    value: isNew ? "" : start.id,
    placeholder: "claude-oauth",
    required: true,
    disabled: !isNew,
    "aria-label": "Connection ID",
  });

  const providerOptions = [...new Set([...KNOWN_PROVIDERS, ...(start.provider ? [start.provider] : [])])];
  const providerSelect = el("select", { class: "input", "aria-label": "Provider" },
    providerOptions.map((p) => el("option", { value: p }, p)));
  providerSelect.value = start.provider || "claude";

  const kindSelect = el("select", { class: "input", "aria-label": "Kind" },
    CONNECTION_KINDS.map((k) => el("option", { value: k }, k)));
  kindSelect.value = start.kind || "subscription";

  const configDirModeBtn = el("button", {
    type: "button",
    class: "seg-btn",
    "aria-pressed": claudeAuthMode === "config_dir" ? "true" : "false",
  }, "Login on this machine (config dir)");
  const secretModeBtn = el("button", {
    type: "button",
    class: "seg-btn",
    "aria-pressed": claudeAuthMode === "secret" ? "true" : "false",
  }, "Long-lived token (secret)");
  const authModeField = el("div", { class: "field wide" },
    el("span", { class: "field-label" }, "Auth method"),
    el("div", { class: "seg-group seg-group--wrap", role: "group", "aria-label": "Auth method" },
      configDirModeBtn,
      secretModeBtn));

  const homeInput = el("input", {
    class: "input input-mono",
    type: "text",
    value: start.home || "default",
    placeholder: "default",
    "aria-label": "Home directory",
  });
  const authFileInput = el("input", {
    class: "input input-mono",
    type: "text",
    value: start.auth_file || "",
    placeholder: "/path/to/.codex/auth.json (optional)",
    "aria-label": "Auth file",
  });
  const configDirInput = el("input", {
    class: "input input-mono",
    type: "text",
    value: start.config_dir || "",
    placeholder: "/home/you/.local/share/agent-harness/claude-host",
    "aria-label": "Config dir",
  });
  const endpointInput = el("input", {
    class: "input input-mono",
    type: "text",
    value: start.endpoint || "",
    placeholder: "https://example.invalid/v1",
    "aria-label": "Endpoint URL",
  });
  const secretList = el("datalist", { id: "connection-secret-options" },
    secretNames.map((name) => el("option", { value: name })));
  const secretInput = el("input", {
    class: "input input-mono",
    type: "text",
    list: "connection-secret-options",
    value: start.secret || "",
    placeholder: "secret-name or env:VAR_NAME",
    "aria-label": "Secret",
  });

  const quotaChoices = (connections || [])
    .filter((c) => c.id !== start.id && !c.quota_from)
    .map((c) => c.id);
  if (start.quota_from && !quotaChoices.includes(start.quota_from)) {
    quotaChoices.push(start.quota_from);
  }
  const quotaFromSelect = el("select", { class: "input input-mono", "aria-label": "Quota from" },
    el("option", { value: "" }, "(none)"),
    quotaChoices.map((id) => el("option", { value: id }, id)));
  quotaFromSelect.value = start.quota_from || "";

  const homeField = field("Home", homeInput, { hint: el("span", { class: "hint" }, "Account profile label (default: default)") });
  const authFileField = field("Auth file", authFileInput, { wide: true, hint: el("span", { class: "hint" }, "Absolute path for Codex subscription auth.json") });
  const configDirField = field("Config dir", configDirInput, {
    wide: true,
    hint: el("span", { class: "hint" }, "Absolute CLAUDE_CONFIG_DIR for official CLI /login + /usage (host placement only; mutually exclusive with Secret)"),
  });
  const endpointField = field("Endpoint", endpointInput, { wide: true });
  const secretField = field("Secret name or env:VAR", el("div", { class: "field-stack" }, secretInput, secretList), { wide: true });
  const quotaFromField = field("Quota from", quotaFromSelect, {
    wide: true,
    hint: el("span", { class: "hint" }, "Optional: show quota windows from another connection on the same account"),
  });

  const syncVisibility = () => {
    const p = providerSelect.value.trim().toLowerCase();
    const k = kindSelect.value;
    const claudeSub = isClaudeSubscription(p, k);
    const codexSub = k === "subscription" && p === "codex";
    const otherSub = k === "subscription" && !claudeSub && !codexSub;

    authModeField.hidden = !claudeSub;
    configDirField.hidden = !(claudeSub && claudeAuthMode === "config_dir");
    homeField.hidden = !(codexSub || otherSub);
    authFileField.hidden = !codexSub;
    endpointField.hidden = k !== "endpoint";
    secretField.hidden = !(k === "api_key" || k === "endpoint" || (claudeSub && claudeAuthMode === "secret"));

    configDirInput.required = !configDirField.hidden;
    endpointInput.required = !endpointField.hidden;
    secretInput.required = !secretField.hidden;

    configDirModeBtn.setAttribute("aria-pressed", claudeAuthMode === "config_dir" ? "true" : "false");
    secretModeBtn.setAttribute("aria-pressed", claudeAuthMode === "secret" ? "true" : "false");
  };
  syncVisibility();
  kindSelect.addEventListener("change", syncVisibility);
  providerSelect.addEventListener("change", syncVisibility);
  configDirModeBtn.addEventListener("click", () => {
    if (claudeAuthMode === "config_dir") return;
    claudeAuthMode = "config_dir";
    syncVisibility();
    tracker.markDirty();
  });
  secretModeBtn.addEventListener("click", () => {
    if (claudeAuthMode === "secret") return;
    claudeAuthMode = "secret";
    syncVisibility();
    tracker.markDirty();
  });

  const save = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create connection" : "Save changes");
  const remove = isNew ? null : deleteConnectionControl(start.id, (busy) => setBusy(busy), status, () => tracker.markClean());
  const controls = [save, remove].filter(Boolean);
  const setBusy = (busy) => controls.forEach((c) => { c.disabled = busy; });

  const failForm = (message) => {
    status.textContent = message;
    if (typeof onError === "function") onError();
  };

  const submit = async (event) => {
    event.preventDefault();
    status.textContent = "";
    const targetId = idInput.value.trim();
    if (!targetId) {
      failForm("Connection ID is required.");
      return;
    }
    if (!configDirField.hidden && !configDirInput.value.trim()) {
      failForm("Config dir is required.");
      return;
    }
    if (!endpointField.hidden && !endpointInput.value.trim()) {
      failForm("Endpoint is required.");
      return;
    }
    if (!secretField.hidden && !secretInput.value.trim()) {
      failForm("Secret is required.");
      return;
    }
    const claudeSub = isClaudeSubscription(providerSelect.value, kindSelect.value);
    const body = connectionBody({
      provider: providerSelect.value,
      kind: kindSelect.value,
      claudeAuthMode: claudeSub ? claudeAuthMode : null,
      home: homeField.hidden ? "" : homeInput.value,
      authFile: authFileField.hidden ? "" : authFileInput.value,
      configDir: configDirField.hidden ? "" : configDirInput.value,
      endpoint: endpointField.hidden ? "" : endpointInput.value,
      secret: secretField.hidden ? "" : secretInput.value,
      quotaFrom: quotaFromSelect.value,
    });
    setBusy(true);
    try {
      if (isNew) {
        if (targetId === NEW_CONNECTION) throw new Error('"new" is reserved.');
        await api.createConnection(targetId, body);
        tracker.markClean();
        location.hash = connectionHash(targetId);
        return;
      }
      await api.updateConnection(start.id, body);
      tracker.markClean();
      await refresh();
    } catch (failure) {
      failForm(failure.message);
      setBusy(false);
    }
  };

  const form = el("form", { class: "form", onsubmit: submit },
    el("div", { class: "form-grid" },
      field("Connection ID", idInput, { wide: true }),
      field("Provider", providerSelect),
      field("Kind", kindSelect),
      authModeField,
      homeField,
      authFileField,
      configDirField,
      endpointField,
      secretField,
      quotaFromField),
    status,
    el("div", { class: "form-actions" },
      el("span", { class: "hint" }, "Never paste raw tokens here; reference a stored secret name or env:NAME."),
      el("div", { class: "form-actions-end" }, remove, save)));
  tracker.attach(form);
  return form;
}

function refreshConnectionControl(id, refresh, statusEl) {
  const button = el("button", { class: "btn btn-sm", type: "button" }, "Refresh now");
  button.addEventListener("click", async (event) => {
    event.preventDefault();
    event.stopPropagation();
    button.disabled = true;
    button.textContent = "Refreshing…";
    if (statusEl) statusEl.textContent = "";
    try {
      await api.refreshConnection(id);
      await refresh();
    } catch (failure) {
      button.disabled = false;
      button.textContent = "Refresh now";
      if (statusEl) statusEl.textContent = failure.message;
    }
  });
  return button;
}

function codexLoginSection(conn, refresh, statusEl) {
  const host = el("div", { class: "field-stack" });
  const loginButton = el("button", { class: "btn btn-sm btn-primary", type: "button" }, "Log in");
  let pollTimer = null;
  let activeSessionId = null;

  const stopPolling = () => {
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  };

  const renderPanel = (session) => {
    host.textContent = "";
    if (!session) return;
    const statusText = el("span", { class: "mono small" }, `Status: ${session.status}`);
    const copyButton = el("button", { class: "btn btn-sm", type: "button" }, "Copy code");
    copyButton.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(session.user_code || "");
        copyButton.textContent = "Copied";
      } catch {
        copyButton.textContent = "Copy failed";
      }
    });
    const cancelButton = el("button", { class: "btn btn-sm btn-danger", type: "button" }, "Cancel");
    cancelButton.addEventListener("click", async () => {
      cancelButton.disabled = true;
      stopPolling();
      try {
        if (activeSessionId) {
          await api.cancelConnectionLogin(conn.id, activeSessionId);
        }
      } catch (failure) {
        if (statusEl) statusEl.textContent = failure.message;
      } finally {
        activeSessionId = null;
        loginButton.disabled = false;
        host.textContent = "";
      }
    });
    const codeRow = el("div", { class: "chips" },
      el("code", { class: "mono" }, session.user_code || ""),
      copyButton,
      session.status === "waiting" ? cancelButton : null);
    host.append(
      el("div", { class: "sub-section" },
        el("div", { class: "sub-head" },
          el("h4", { class: "sub-title" }, "Codex device-code login"),
          statusText),
        el("p", { class: "small" },
          "Open ",
          el("a", {
            href: session.verification_url,
            target: "_blank",
            rel: "noopener noreferrer",
            class: "mono",
          }, session.verification_url),
          " and enter code:"),
        codeRow,
        session.expires_at ? el("p", { class: "hint" }, `Expires: ${timeLabel(session.expires_at)}`) : null,
        session.error ? el("p", { class: "error small" }, session.error) : null),
    );
  };

  loginButton.addEventListener("click", async () => {
    loginButton.disabled = true;
    if (statusEl) statusEl.textContent = "";
    stopPolling();
    try {
      const started = await api.startConnectionLogin(conn.id);
      activeSessionId = started.session_id;
      renderPanel({ ...started, status: "waiting", error: null });
      pollTimer = setInterval(async () => {
        if (!host.isConnected || !activeSessionId) {
          stopPolling();
          return;
        }
        try {
          const state = await api.pollConnectionLogin(conn.id, activeSessionId);
          renderPanel(state);
          if (state.status !== "waiting") {
            stopPolling();
            activeSessionId = null;
            loginButton.disabled = false;
            if (state.status === "completed") {
              await refresh();
            }
          }
        } catch (failure) {
          stopPolling();
          activeSessionId = null;
          loginButton.disabled = false;
          if (statusEl) statusEl.textContent = failure.message;
        }
      }, 2000);
    } catch (failure) {
      loginButton.disabled = false;
      if (statusEl) statusEl.textContent = failure.message;
    }
  });

  return { loginButton, panelHost: host };
}

function claudeAuthFlow(conn, mode, refresh, statusEl) {
  const isLogin = mode === "login";
  const host = el("div", { class: "field-stack" });
  const startButton = el("button", {
    class: "btn btn-sm btn-primary",
    type: "button",
  }, isLogin ? "Log in" : "Issue token");
  let pollTimer = null;
  let activeSessionId = null;
  let submitting = false;

  const stopPolling = () => {
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  };

  const startApi = () => (isLogin ? api.startClaudeLogin(conn.id) : api.startClaudeSetupToken(conn.id));
  const pollApi = (sid) => (isLogin ? api.pollClaudeLogin(conn.id, sid) : api.pollClaudeSetupToken(conn.id, sid));
  const submitApi = (sid, code) => (
    isLogin ? api.submitClaudeLoginCode(conn.id, sid, code) : api.submitClaudeSetupTokenCode(conn.id, sid, code)
  );
  const cancelApi = (sid) => (isLogin ? api.cancelClaudeLogin(conn.id, sid) : api.cancelClaudeSetupToken(conn.id, sid));

  const renderLoading = (message) => {
    host.textContent = "";
    host.append(el("div", { class: "sub-section" },
      el("div", { class: "sub-head" },
        el("h4", { class: "sub-title" }, isLogin ? "Claude CLI login" : "Issue Claude setup-token"),
        el("span", { class: "mono small" }, "Starting")),
      el("p", { class: "small muted", role: "status" }, message)));
  };

  const renderPanel = (session) => {
    host.textContent = "";
    if (!session) return;
    const title = isLogin ? "Claude CLI login" : "Issue Claude setup-token";
    const stateLabel = session.state === "waiting_for_code"
      ? "Waiting for code"
      : session.state === "submitting"
        ? "Submitting"
        : session.state === "completed"
          ? "Completed"
          : session.state === "expired"
            ? "Expired"
            : session.state === "cancelled"
              ? "Cancelled"
              : "Failed";
    const statusText = el("span", { class: "mono small" }, `Status: ${stateLabel}`);
    const progressEl = el("p", { class: "small muted", role: "status" });
    const errorEl = el("p", { class: "error small", role: "alert" }, session.error || "");

    const bodyNodes = [];
    if (session.state === "waiting_for_code" && session.url) {
      const codeInput = el("input", {
        class: "input input-mono",
        type: "text",
        autocomplete: "off",
        spellcheck: "false",
        value: "",
        placeholder: "Paste authorization code",
        "aria-label": "Authorization code",
      });
      const submitBtn = el("button", { class: "btn btn-sm btn-primary", type: "submit" }, "Submit");
      const cancelBtn = el("button", { class: "btn btn-sm btn-danger", type: "button" }, "Cancel");

      cancelBtn.addEventListener("click", async () => {
        cancelBtn.disabled = true;
        submitBtn.disabled = true;
        stopPolling();
        const sid = activeSessionId;
        activeSessionId = null;
        try {
          if (sid) await cancelApi(sid);
        } catch (failure) {
          if (statusEl) statusEl.textContent = failure.message;
        } finally {
          startButton.disabled = false;
          host.textContent = "";
        }
      });

      const codeForm = el("form", {
        class: "form",
        onsubmit: async (event) => {
          event.preventDefault();
          errorEl.textContent = "";
          const code = codeInput.value.trim();
          if (!code) {
            errorEl.textContent = "Paste the code shown on the sign-in page first.";
            return;
          }
          submitting = true;
          stopPolling();
          codeInput.disabled = true;
          submitBtn.disabled = true;
          statusText.textContent = "Status: Submitting";
          progressEl.textContent = "Submitting code to Claude CLI…";
          const sid = activeSessionId;
          try {
            const res = await submitApi(sid, code);
            codeInput.value = "";
            submitting = false;
            activeSessionId = null;
            startButton.disabled = false;
            renderPanel({ ...session, ...res });
          } catch (failure) {
            codeInput.value = "";
            submitting = false;
            if (failure.status === 422) {
              codeInput.disabled = false;
              submitBtn.disabled = false;
              statusText.textContent = "Status: Waiting for code";
              progressEl.textContent = "";
              errorEl.textContent = failure.message;
            } else {
              activeSessionId = null;
              startButton.disabled = false;
              renderPanel({ ...session, state: "failed", error: failure.message });
            }
          }
        },
      },
      field("Step 2: Paste code", codeInput, { wide: true }),
      el("div", { class: "chips" }, submitBtn, cancelBtn));

      bodyNodes.push(
        el("p", { class: "small" },
          "Step 1: ",
          el("a", {
            class: "btn btn-sm btn-primary",
            href: session.url,
            target: "_blank",
            rel: "noopener noreferrer",
          }, "Open sign-in page")),
        session.expires_at ? el("p", { class: "hint" }, `Expires: ${timeLabel(session.expires_at)}`) : null,
        codeForm,
        progressEl,
      );
    } else if (session.state === "completed") {
      const doneBtn = el("button", {
        class: "btn btn-sm btn-primary",
        type: "button",
        onclick: async () => {
          doneBtn.disabled = true;
          await refresh();
        },
      }, "Done");
      const summaryParts = [];
      if (isLogin) {
        summaryParts.push(session.email ? `Signed in as ${session.email}.` : "Signed in.");
        if (session.plan) summaryParts.push(`Plan: ${session.plan}.`);
        if (session.login_expires_at) summaryParts.push(`Expires: ${timeLabel(session.login_expires_at)}.`);
      } else {
        summaryParts.push(`Saved setup-token to secret '${session.secret}'.`);
        if (session.updated_at) summaryParts.push(`Updated: ${timeLabel(session.updated_at)}.`);
      }
      bodyNodes.push(
        el("p", { class: "small", role: "status" }, summaryParts.join(" ")),
        el("div", { class: "chips" }, doneBtn),
      );
    } else {
      const closeBtn = el("button", {
        class: "btn btn-sm",
        type: "button",
        onclick: () => {
          host.textContent = "";
        },
      }, "Close");
      bodyNodes.push(el("div", { class: "chips" }, closeBtn));
    }

    host.append(
      el("div", { class: "sub-section" },
        el("div", { class: "sub-head" },
          el("h4", { class: "sub-title" }, title),
          statusText),
        ...bodyNodes,
        errorEl),
    );
  };

  startButton.addEventListener("click", async () => {
    startButton.disabled = true;
    if (statusEl) statusEl.textContent = "";
    stopPolling();
    renderLoading("Starting Claude CLI…");
    try {
      const started = await startApi();
      activeSessionId = started.session_id;
      renderPanel({ ...started, state: "waiting_for_code", error: null });
      pollTimer = setInterval(async () => {
        if (!host.isConnected || !activeSessionId) {
          stopPolling();
          return;
        }
        if (submitting) return;
        try {
          const st = await pollApi(activeSessionId);
          if (st.state !== "waiting_for_code") {
            stopPolling();
            activeSessionId = null;
            startButton.disabled = false;
            renderPanel(st);
          }
        } catch (_err) {
          stopPolling();
          activeSessionId = null;
          startButton.disabled = false;
        }
      }, 3000);
    } catch (failure) {
      startButton.disabled = false;
      host.textContent = "";
      if (statusEl) statusEl.textContent = failure.message;
    }
  });

  return { button: startButton, panelHost: host };
}

function claudeTokenSection(conn, setSecretNames, refresh, tracker) {
  const isEnv = Boolean(conn.secret && conn.secret.startsWith("env:"));
  const configured = Boolean(conn.secret && !isEnv && setSecretNames.has(conn.secret));
  const section = el("div", { class: "sub-section" },
    el("div", { class: "sub-head" },
      el("h3", { class: "sub-title" }, "Claude subscription token"),
      el("span", { class: "row-status mono small" },
        dot(isEnv ? "positive" : configured ? "positive" : "warning"),
        isEnv
          ? `Env (${conn.secret})`
          : configured
            ? `Secret configured (${conn.secret})`
            : `Missing (${conn.secret || "none"})`)),
    el("p", { class: "small" },
      isEnv
        ? "Reads token from server environment."
        : "Use Issue token above to generate and store a token via the official Claude Code CLI, or paste one manually below."));

  if (isEnv) {
    section.append(el("p", { class: "hint" },
      `This connection reads ${conn.secret.slice(4)} from the server environment. Switch Secret to a store name above to manage it here.`));
    return section;
  }
  if (!conn.secret) {
    section.append(el("p", { class: "error small" }, "Configure a secret name above before saving a token."));
    return section;
  }

  const tokenInput = el("input", {
    class: "input input-mono",
    type: "password",
    autocomplete: "off",
    value: "",
    placeholder: `Paste claude setup-token value for ${conn.secret}`,
    "aria-label": "Claude setup-token value",
  });
  const feedback = el("p", { class: "small", role: "status" });
  const saveButton = el("button", { class: "btn btn-primary btn-sm", type: "submit" }, "Save token");
  const form = el("form", {
    class: "form",
    onsubmit: async (event) => {
      event.preventDefault();
      feedback.className = "small";
      feedback.textContent = "";
      const tokenValue = tokenInput.value.trim();
      if (!tokenValue) {
        feedback.className = "error small";
        feedback.textContent = "Paste a token from `claude setup-token` first.";
        return;
      }
      saveButton.disabled = true;
      tokenInput.disabled = true;
      try {
        await api.putSecret(conn.secret, tokenValue, "Claude subscription OAuth token");
        tokenInput.value = "";
        tracker.markClean();
        feedback.textContent = `Saved to secret '${conn.secret}'.`;
        await refresh();
      } catch (failure) {
        feedback.className = "error small";
        feedback.textContent = failure.message;
      } finally {
        tokenInput.value = "";
        saveButton.disabled = false;
        tokenInput.disabled = false;
      }
    },
  },
  field(`Write-only token -> secret '${conn.secret}'`, tokenInput, { wide: true }),
  feedback,
  el("div", { class: "form-actions" },
    el("span", { class: "hint" }, "Fallback (terminal): claude setup-token. Saved values are never displayed back."),
    saveButton));
  tracker.attach(form);
  section.append(form);
  return section;
}

function claudeConfigDirSection(conn, state) {
  const cmd = `CLAUDE_CONFIG_DIR=${conn.config_dir} claude`;
  const copyFeedback = el("span", { class: "hint mono", role: "status" });
  const copyBtn = el("button", {
    class: "btn btn-sm",
    type: "button",
    onclick: async () => {
      try {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          await navigator.clipboard.writeText(cmd);
          copyFeedback.textContent = "Copied";
        } else {
          copyFeedback.textContent = "Clipboard unavailable";
        }
      } catch (_err) {
        copyFeedback.textContent = "Copy failed";
      }
    },
  }, "Copy");
  return el("div", { class: "sub-section" },
    el("div", { class: "sub-head" },
      el("h3", { class: "sub-title" }, "Claude CLI login"),
      el("span", { class: "row-status mono small" },
        dot(authTone(state.auth)),
        authLabel(state))),
    el("p", { class: "small" },
      "Click Log in above to sign in through the official Claude Code CLI."),
    el("p", { class: "hint" },
      "Fallback (terminal): ",
      el("code", { class: "mono" }, cmd),
      " then ",
      el("code", { class: "mono" }, "/login"),
      " ",
      copyBtn,
      " ",
      copyFeedback),
    el("p", { class: "hint" }, "The official Claude Code CLI manages credentials inside its own config directory; AHS only acts as a terminal for login and runs /usage."));
}

function openConnectionPeek(connections, selectedConnId, secretNames, setSecretNames, refresh) {
  if (selectedConnId === null) return;
  const onClose = () => { location.hash = "#/providers"; };
  const isNew = selectedConnId === NEW_CONNECTION;
  const conn = isNew ? null : connections.find((c) => c.id === selectedConnId);
  if (!isNew && !conn) {
    openPeek({
      title: selectedConnId,
      subtitle: "Not found",
      body: el("div", { class: "stack" },
        el("p", { class: "error", role: "alert" }, `Connection "${selectedConnId}" was not found.`),
        el("a", { href: "#/providers" }, "Back to providers")),
      onClose,
    });
    return;
  }
  const routes = isNew ? [] : (conn.routes || []);
  const formTracker = createDirtyTracker();
  const tokenTracker = createDirtyTracker();
  let settingsDisclosure = null;
  const form = connectionForm(conn, isNew, secretNames, connections, refresh, formTracker, {
    onError: () => {
      if (settingsDisclosure) settingsDisclosure.open();
    },
  });
  settingsDisclosure = createSettingsDisclosure({
    title: "Settings",
    open: isNew,
    content: form,
    form,
  });

  const sections = [];
  let headerBadge = null;
  if (!isNew) {
    const state = conn.state || {};
    const badge = connectionAuthBadge(conn, setSecretNames);
    headerBadge = badge;
    const checkStatus = el("p", { class: "error small", role: "alert" });
    const isCodexSub = conn.provider === "codex" && conn.kind === "subscription";
    const isClaudeSub = isClaudeSubscription(conn.provider, conn.kind);
    const usesConfigDir = Boolean(isClaudeSub && conn.config_dir);
    const usesSecretStore = Boolean(isClaudeSub && !usesConfigDir && conn.secret && !conn.secret.startsWith("env:"));
    const codexLogin = isCodexSub ? codexLoginSection(conn, refresh, checkStatus) : null;
    const claudeFlow = usesConfigDir
      ? claudeAuthFlow(conn, "login", refresh, checkStatus)
      : (usesSecretStore ? claudeAuthFlow(conn, "setup_token", refresh, checkStatus) : null);
    const headControls = el("div", { class: "chips" },
      probeConnectionControl(conn.id, refresh, checkStatus),
      isCodexSub ? refreshConnectionControl(conn.id, refresh, checkStatus) : null,
      codexLogin ? codexLogin.loginButton : null,
      claudeFlow ? claudeFlow.button : null);
    const claudeSecretStatus = isClaudeSub && !usesConfigDir
      ? [
        el("dt", {}, "Secret configured"),
        el("dd", { class: "mono" },
          conn.secret && conn.secret.startsWith("env:")
            ? `Yes (${conn.secret})`
            : conn.secret && setSecretNames.has(conn.secret)
              ? `Yes (${conn.secret})`
              : `No (${conn.secret || "unconfigured"})`),
      ]
      : null;
    const claudeDirStatus = usesConfigDir
      ? [el("dt", {}, "Config dir"), el("dd", { class: "mono" }, conn.config_dir)]
      : null;
    const quotaVia = conn.quota_from || state.quota_via || null;
    sections.push(el("div", { class: "sub-section" },
      el("div", { class: "sub-head" },
        el("h3", { class: "sub-title" }, "Status"),
        headControls),
      checkStatus,
      codexLogin ? codexLogin.panelHost : null,
      claudeFlow ? claudeFlow.panelHost : null,
      el("dl", { class: "kv" },
        el("dt", {}, "Auth"),
        el("dd", { class: "mono" },
          el("span", { class: "row-status" }, dot(badge.tone), badge.label)),
        claudeSecretStatus,
        claudeDirStatus,
        el("dt", {}, "Expires at"),
        el("dd", { class: "mono" }, state.expires_at ? timeLabel(state.expires_at) : "—"),
        el("dt", {}, "Plan"),
        el("dd", { class: "mono" }, state.plan || "—"),
        el("dt", {}, "CLI version"),
        el("dd", { class: "mono" }, state.cli_version || "—"),
        el("dt", {}, "Quota source"),
        el("dd", { class: "mono" }, quotaVia ? `${state.quota_source || "—"} (via ${quotaVia})` : (state.quota_source || "—")),
        el("dt", {}, "Last checked"),
        el("dd", { class: "mono" }, state.checked_at ? timeLabel(state.checked_at) : "Never"),
        state.last_error
          ? [el("dt", {}, "Last error"), el("dd", { class: "error small" }, state.last_error)]
          : null),
      renderQuotaRows(state.quota, { via: quotaVia })));
    if (usesConfigDir) {
      sections.push(claudeConfigDirSection(conn, state));
    } else if (isClaudeSub) {
      sections.push(claudeTokenSection(conn, setSecretNames, refresh, tokenTracker));
    }
    sections.push(el("div", { class: "sub-section" },
      el("div", { class: "sub-head" },
        el("h3", { class: "sub-title" }, "Routes using this connection"),
        el("span", { class: "mono small muted" }, String(routes.length))),
      routes.length
        ? el("div", { class: "chips" }, routes.map((r) => el("a", { class: "chip", href: `#/routes/${encodeURIComponent(r)}` }, r)))
        : el("span", { class: "hint" }, "No route references this connection.")));
  }
  sections.push(settingsDisclosure.details);
  openPeek({
    title: isNew ? "New connection" : conn.id,
    subtitle: isNew ? "Account login, API key secret, or custom endpoint" : `${conn.provider} · ${conn.kind}`,
    badge: headerBadge,
    body: sections,
    onClose,
    isDirty: () => formTracker.isDirty() || tokenTracker.isDirty(),
  });
}

function collectDrivers(config, machine) {
  const names = new Set([
    ...Object.keys((config.catalog && config.catalog.drivers) || {}),
    ...Object.keys((machine && machine.drivers) || {}),
  ]);
  for (const route of Object.values(config.routes || {})) {
    if (route && route.driver) names.add(route.driver);
  }
  return [...names].sort();
}

function routesForDriver(config, driver) {
  const sanctions = config.route_sanctions || {};
  return Object.entries(config.routes || {})
    .filter(([, route]) => route && route.driver === driver)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, route]) => ({
      name,
      route,
      sanction: sanctions[name] || null,
    }));
}

function driverPlacesLabel(catalogEntry) {
  if (!catalogEntry || !catalogEntry.places) return "—";
  const places = Object.keys(catalogEntry.places).sort();
  return places.length ? places.join(", ") : "—";
}

function driverStatusDot(install, routes, machineOk) {
  if (routes.some((r) => r.sanction && r.sanction.sanction === "needs_ack")) {
    return dot("ring-warning");
  }
  if (install && install.cli_binary) {
    return dot("positive");
  }
  if (machineOk && routes.length > 0) {
    return dot("positive");
  }
  return dot("");
}

function driverSummarySub(catalogEntry, install, machine) {
  const parts = [];
  if (catalogEntry && catalogEntry.provider) parts.push(catalogEntry.provider);
  if (install) {
    if (install.cli_version) parts.push(install.cli_version);
    else if (install.cli_binary) parts.push(install.cli_binary);
    else parts.push("SDK / no CLI binary");
  } else if (machine && machine.enabled) {
    parts.push("Not declared in machine settings");
  } else {
    parts.push(driverPlacesLabel(catalogEntry));
  }
  return parts.join(" · ");
}

function providerRow(driver, catalogEntry, install, routes, machine, machineOk, selected) {
  const cellKeys = Object.keys((install && install.cells) || {});
  const chips = cellKeys.map((cell) => el("span", { class: "chip" }, `cell:${cell}`));
  const routeLabel = `${routes.length} ${routes.length === 1 ? "route" : "routes"}`;
  return el("a", {
    class: "row route-row",
    href: providerHash(driver),
    "aria-current": selected ? "true" : null,
  },
  el("div", { class: "row-main" },
    el("span", { class: "row-title mono" }, driver),
    el("span", { class: "row-sub" }, driverSummarySub(catalogEntry, install, machine)),
    chips.length ? el("div", { class: "chips chips-top" }, chips) : null),
  el("span", { class: "row-status mono small" }, driverStatusDot(install, routes, machineOk), routeLabel));
}

function listCard(drivers, config, machine, machineOk, selected) {
  const catalogDrivers = (config.catalog && config.catalog.drivers) || {};
  const machineDrivers = (machine && machine.drivers) || {};
  return el("section", { class: "card", "aria-label": "Driver list" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Drivers"),
      el("span", { class: "mono small muted" }, String(drivers.length))),
    drivers.length === 0
      ? el("p", { class: "card-body muted" }, "No drivers registered.")
      : el("div", { class: "rows" }, drivers.map((driver) => providerRow(
        driver,
        catalogDrivers[driver],
        machineDrivers[driver],
        routesForDriver(config, driver),
        machine,
        machineOk,
        driver === selected,
      ))));
}

function renderCellsDetail(cells) {
  const entries = Object.entries(cells || {});
  if (entries.length === 0) {
    return el("span", { class: "muted" }, "None");
  }
  return el("div", { class: "driver-list" }, entries.map(([cellName, cell]) => {
    const egress = cell.codex_egress_limits;
    const rows = [
      el("dt", {}, "Rootfs"),
      el("dd", { class: "mono" }, cell.rootfs || "—"),
      el("dt", {}, "Digest prefix"),
      el("dd", { class: "mono" }, cell.rootfs_digest_prefix || "—"),
    ];
    if (egress) {
      rows.push(
        el("dt", {}, "Egress limits"),
        el("dd", { class: "mono small" },
          `total ${bytesLabel(egress.total_bytes)} · conns ${egress.total_connections} · req ${bytesLabel(egress.request_bytes)} · resp ${bytesLabel(egress.response_bytes)}`),
      );
    }
    return el("div", { class: "sub-card" },
      el("div", { class: "sub-card-head" },
        el("span", { class: "mono small" }, cellName)),
      el("dl", { class: "kv" }, rows));
  }));
}

function renderInstallSection(install, machine, machineError) {
  if (machineError) {
    return el("div", { class: "sub-section" },
      el("h3", { class: "sub-title" }, "Machine installation"),
      errorLine(`Machine details unavailable: ${machineError.message}`));
  }
  if (!machine || !machine.enabled) {
    return el("div", { class: "sub-section" },
      el("h3", { class: "sub-title" }, "Machine installation"),
      el("p", { class: "hint" }, "Native execution settings (HARNESS_EXECUTION_CONFIG) are not active on this server."));
  }
  if (!install) {
    return el("div", { class: "sub-section" },
      el("h3", { class: "sub-title" }, "Machine installation"),
      el("p", { class: "hint" }, "This driver is not declared in NativeExecutionConfig.drivers."));
  }
  const versionText = install.cli_version
    ? install.cli_version
    : (install.cli_version_note || "—");
  return el("div", { class: "sub-section" },
    el("h3", { class: "sub-title" }, "Machine installation"),
    el("dl", { class: "kv" },
      el("dt", {}, "CLI binary"),
      el("dd", { class: "mono" }, install.cli_binary || "None"),
      el("dt", {}, "CLI version"),
      el("dd", { class: install.cli_version ? "mono" : "muted" }, versionText),
      el("dt", {}, "Rootfs cells"),
      el("dd", {}, renderCellsDetail(install.cells))));
}

function renderRoutesSection(routes) {
  return el("div", { class: "sub-section" },
    el("div", { class: "sub-head" },
      el("h3", { class: "sub-title" }, "Routes using this driver"),
      el("span", { class: "mono small muted" }, String(routes.length))),
    routes.length === 0
      ? el("p", { class: "hint" }, "No routes reference this driver yet.")
      : el("div", { class: "driver-list" }, routes.map(({ name, route, sanction }) => {
        const status = sanctionOf(sanction && sanction.sanction);
        return el("div", { class: "sub-card" },
          el("div", { class: "sub-card-head" },
            el("a", { class: "mono", href: `#/routes/${encodeURIComponent(name)}` }, name),
            el("span", { class: "row-status small" }, dot(status.tone), status.label)),
          el("dl", { class: "kv" },
            el("dt", {}, "Model"),
            el("dd", { class: "mono" }, route.model || "—"),
            el("dt", {}, "Connection"),
            el("dd", { class: "mono" }, route.connection
              ? el("a", { href: connectionHash(route.connection) }, route.connection)
              : "—")),
          sanction && sanction.ack_stale
            ? el("p", { class: "error" }, "Acknowledgement is out of date after route or connection edits.")
            : null);
      })));
}

function openDriverPeek(drivers, selected, config, machine, machineError) {
  if (selected === null) return;
  const onClose = () => { location.hash = "#/providers"; };
  if (!drivers.includes(selected)) {
    openPeek({
      title: selected,
      subtitle: "Not found",
      body: el("div", { class: "stack" },
        el("p", { class: "error", role: "alert" }, `Driver "${selected}" was not found.`),
        el("a", { href: "#/providers" }, "Back to providers")),
      onClose,
    });
    return;
  }
  const catalogEntry = ((config.catalog && config.catalog.drivers) || {})[selected];
  const install = ((machine && machine.drivers) || {})[selected] || null;
  const routes = routesForDriver(config, selected);
  const subtitleParts = [];
  if (catalogEntry && catalogEntry.provider) subtitleParts.push(`provider: ${catalogEntry.provider}`);
  const places = driverPlacesLabel(catalogEntry);
  if (places !== "—") subtitleParts.push(`places: ${places}`);

  openPeek({
    title: selected,
    subtitle: subtitleParts.join(" · ") || "Driver",
    body: [
      renderInstallSection(install, machine, machineError),
      renderRoutesSection(routes),
    ],
    onClose,
  });
}

export async function renderProviders(main, { config, rest, refresh }) {
  const selectedConnId = rest[0] === "connection" ? (rest[1] || null) : null;
  const selectedDriver = rest[0] && rest[0] !== "connection" ? rest[0] : null;

  const [machineResult, connResult, secretResult] = await Promise.allSettled([
    api.machine(),
    api.connections(),
    api.secrets(),
  ]);
  if (!main.isConnected) return;

  const machine = machineResult.status === "fulfilled" ? machineResult.value : null;
  const machineError = machineResult.status === "rejected" ? machineResult.reason : null;
  const connResponse = connResult.status === "fulfilled" ? connResult.value : null;
  const secretsList = secretResult.status === "fulfilled"
    ? ((secretResult.value && secretResult.value.secrets) || [])
    : [];
  const secretNames = secretsList.map((s) => s.name);
  const setSecretNames = new Set(secretsList.filter((s) => s.set !== false).map((s) => s.name));

  const connections = normalizeConnections(config, connResponse);
  const drivers = collectDrivers(config, machine);

  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Providers"),
        el("p", { class: "page-sub" },
          "Manage account logins, API keys, and endpoints as Connections, and inspect installed machine drivers.")),
      el("a", { class: "btn btn-primary", href: connectionHash(NEW_CONNECTION) }, "New connection")),
    connectionsListCard(connections, selectedConnId, refresh, setSecretNames),
    listCard(drivers, config, machine, !machineError, selectedDriver),
  );
  if (selectedConnId !== null) {
    openConnectionPeek(connections, selectedConnId, secretNames, setSecretNames, refresh);
  } else if (selectedDriver !== null) {
    openDriverPeek(drivers, selectedDriver, config, machine, machineError);
  }
}
