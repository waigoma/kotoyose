import { api } from "../../api.js";
import { workspacePolicyFields } from "../../child-workspace.js";
import { dot, el } from "../../dom.js";
import { trainingRiskLabel, timeLabel } from "../../format.js";
import { createDirtyTracker, createSettingsDisclosure, openPeek } from "../../peek.js";
import { cliVersionLabel } from "../../provider-ui.js";
import { providersHash, NEW_CONNECTION, connectionAuthBadge, isClaudeSubscription, cliConnection } from './helpers.js';
import { renderQuotaRows } from './quota.js';
import { connectionForm } from './connection-form.js';
import { codexLoginSection, refreshConnectionControl } from './codex-login.js';
import { claudeAuthFlow } from './login-flow.js';
import { cliConfigDirSection, claudeTokenSection } from './connection-auth.js';

function probeConnectionControl(id, refresh, statusEl) {
  const button = el("button", { class: "btn btn-sm", type: "button" }, "Check now");
  button.addEventListener("click", async () => {
    button.disabled = true;
    button.textContent = "Checking…";
    statusEl.textContent = "";
    try {
      await api.probeConnection(id);
      await refresh();
    } catch (failure) {
      button.disabled = false;
      button.textContent = "Check now";
      statusEl.textContent = failure.message;
    }
  });
  return button;
}

export function openConnectionPeek(connections, selectedConnId, secretNames, setSecretNames, refresh, filterState, catalog) {
  if (selectedConnId === null) return;
  const backHash = providersHash(filterState);
  const onClose = () => { location.hash = backHash; };
  const isNew = selectedConnId === NEW_CONNECTION;
  const conn = isNew ? null : connections.find((c) => c.id === selectedConnId);
  if (!isNew && !conn) {
    openPeek({
      titleMono: true,
      title: selectedConnId,
      subtitle: "Not found",
      body: el("div", { class: "stack" },
        el("p", { class: "error", role: "alert" }, `Connection "${selectedConnId}" was not found.`),
        el("a", { href: backHash }, "Back to providers")),
      onClose,
    });
    return;
  }
  const routes = isNew ? [] : (conn.routes || []);
  const formTracker = createDirtyTracker();
  const tokenTracker = createDirtyTracker();
  let settingsDisclosure = null;
  const form = connectionForm(conn, isNew, secretNames, connections, refresh, formTracker, {
    catalog,
    defaultProvider: filterState.defaultProvider || "",
    filterState,
    onError: () => {
      if (settingsDisclosure) settingsDisclosure.open();
    },
  });
  settingsDisclosure = createSettingsDisclosure({
    title: "Settings",
    open: true,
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
    const isChild = String(conn.on || "").startsWith("child:");
    const isCodexSub = conn.provider === "codex" && conn.kind === "subscription";
    const isClaudeSub = isClaudeSubscription(conn.provider, conn.kind);
    const usesConfigDir = Boolean(!isChild && isClaudeSub && conn.config_dir);
    const cli = cliConnection(catalog, conn.provider, conn.kind);
    const usesPrintCliLogin = Boolean(!isChild && cli?.profile && cli.child_login && conn.config_dir);
    const usesSecretStore = Boolean(!isChild && isClaudeSub && !usesConfigDir && conn.secret && !conn.secret.startsWith("env:"));
    const codexLogin = isCodexSub && !isChild ? codexLoginSection(conn, refresh, checkStatus) : null;
    const childLogin = isChild && cli?.child_login;
    let loginMode = null;
    if (childLogin || usesPrintCliLogin) loginMode = "cli_login";
    else if (usesConfigDir) loginMode = "login";
    else if (usesSecretStore) loginMode = "setup_token";
    const claudeFlow = loginMode ? claudeAuthFlow(conn, loginMode, refresh, checkStatus) : null;

    const headControls = el("div", { class: "chips" },
      probeConnectionControl(conn.id, refresh, checkStatus),
      isCodexSub && !isChild ? refreshConnectionControl(conn.id, refresh, checkStatus) : null,
      codexLogin ? codexLogin.loginButton : null,
      claudeFlow ? claudeFlow.button : null);
    const claudeSecretStatus = !isChild && isClaudeSub && !usesConfigDir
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
    const claudeDirStatus = (usesConfigDir || usesPrintCliLogin)
      ? [el("dt", {}, "Config dir"), el("dd", { class: "mono" }, conn.config_dir)]
      : null;
    const quotaVia = conn.quota_from || state.quota_via || null;
    const effectivePolicy = conn.effective_data_policy || conn.data_policy || "unknown";
    const dataPolicy = trainingRiskLabel(effectivePolicy) || "Not used for training";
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
          el("span", { class: "row-status" }, dot(badge.tone), badge.label),
          badge.detail && state.child_state === "disconnected"
            ? el("span", { class: "small muted" }, ` · ${badge.detail}`) : null),
        claudeSecretStatus,
        claudeDirStatus,
        isChild ? workspacePolicyFields(state.workspace_policy) : null,
        el("dt", {}, "Data policy"),
        el("dd", {}, dataPolicy),
        el("dt", {}, "Expires at"),
        el("dd", { class: "mono" }, state.expires_at ? timeLabel(state.expires_at) : "—"),
        el("dt", {}, "Plan"),
        el("dd", { class: "mono" }, state.plan || "—"),
        el("dt", {}, "CLI version"),
        el("dd", {}, cliVersionLabel(state.cli_version) || "—"),
        el("dt", {}, "Quota source"),
        el("dd", { class: "mono" }, quotaVia ? `${state.quota_source || "—"} (via ${quotaVia})` : (state.quota_source || "—")),
        el("dt", {}, "Last checked"),
        el("dd", { class: "mono" }, state.checked_at ? timeLabel(state.checked_at) : "Never"),
        state.last_error
          ? [el("dt", {}, "Last error"), el("dd", { class: "error small" }, state.last_error)]
          : null),
      renderQuotaRows(state.quota, { via: quotaVia })
        || (state.child_state === "online" && state.child_quota_shared === false
          ? el("p", { class: "small muted" }, "Quota not shared") : null)));
    if (usesConfigDir || usesPrintCliLogin) {
      sections.push(cliConfigDirSection(conn, state, cli));
    } else if (!isChild && isClaudeSub) {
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
    titleMono: true,
    title: isNew ? "New connection" : conn.id,
    subtitle: isNew ? "Account login, API key secret, or custom endpoint" : `${conn.provider} · ${conn.kind}`,
    badge: headerBadge,
    body: sections,
    onClose,
    isDirty: () => formTracker.isDirty() || tokenTracker.isDirty(),
  });
}
