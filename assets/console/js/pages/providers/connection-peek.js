import { api, encodeSegment } from "../../core/api.js";
import { workspacePolicyFields } from "../../components/child-workspace.js";
import { dot } from "../../components/badge.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { trainingRiskLabel, timeLabel } from "../../core/format.js";
import { createDirtyTracker, createSettingsDisclosure, openPeek, updatePeekBadge } from "../../components/peek.js";
import { cliVersionLabel } from "../../components/provider-badges.js";
import { connectionAuthBadge, CONNECTION_AUTH_LABELS } from "../../components/provider-connections.js";
import { providerName } from "../../components/provider-names.js";
import { NEW_CONNECTION } from "./helpers.js";
import { renderQuotaRows } from "../../components/provider-quota.js";
import { connectionForm } from "./connection-form.js";
import { connectionAuthSection } from "./connection-auth.js";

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

/** Status section のうち、確認結果で変わる部分。 */
function statusDetails(conn, setSecretNames) {
  const state = conn.state || {};
  const badge = connectionAuthBadge(conn, setSecretNames);
  const isChild = String(conn.on || "").startsWith("child:");
  const quotaVia = conn.quota_from || state.quota_via || null;
  const effectivePolicy = conn.effective_data_policy || conn.data_policy || "unknown";
  const dataPolicy = trainingRiskLabel(effectivePolicy) || "Not used for training";
  return [
    el("dl", { class: "kv" },
      el("dt", {}, "Auth"),
      el("dd", { class: "mono" },
        el("span", { class: "row-status" }, dot(badge.tone), badge.label),
        badge.detail && (state.child_state === "disconnected" || state.checking)
          ? el("span", { class: "small muted" }, ` · ${badge.detail}`) : null),
      conn.config_dir ? [el("dt", {}, "Config directory"), el("dd", {}, conn.config_dir)] : null,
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
      el("dd", { class: "mono" }, state.checked_at ? timeLabel(state.checked_at) : state.checking ? "Checking…" : "Never"),
      state.last_error
        ? [el("dt", {}, "Last error"), el("dd", { class: "error small" }, state.last_error)]
        : null),
    renderQuotaRows(state.quota, { via: quotaVia })
      || (state.child_state === "online" && state.child_quota_shared === false
        ? el("p", { class: "small muted" }, "Quota not shared") : null),
  ].filter(Boolean);
}

/** 接続の詳細を開く。戻り値の `update` は、入力中のフォームを保ったまま状態表示だけを差し替える。 */
export function openConnectionPeek(mount, connections, selectedConnId, { providerId, displayName, secretNames, setSecretNames, refresh, backHash }) {
  const isNew = selectedConnId === NEW_CONNECTION;
  const conn = isNew ? null : connections.find((c) => c.id === selectedConnId && c.providerId === providerId);
  if (!isNew && !conn) {
    openPeek({
      titleMono: true,
      title: selectedConnId,
      subtitle: "Not found",
      body: el("div", { class: "stack" },
        errorLine(`Connection "${selectedConnId}" was not found.`),
        el("a", { href: backHash }, "Back to providers")),
      mount,
    });
    return;
  }
  const routes = isNew ? [] : (conn.routes || []);
  const formTracker = createDirtyTracker();
  let settingsDisclosure = null;
  const form = connectionForm(conn, isNew, secretNames, connections, refresh, formTracker, {
    defaultProvider: providerId,
    backHash,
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
  let auth = null;
  let statusBody = null;
  let headerBadge = null;
  if (!isNew) {
    headerBadge = connectionAuthBadge(conn, setSecretNames);
    const checkStatus = el("p", { class: "error small", role: "alert" });
    const headControls = el("div", { class: "chips" }, probeConnectionControl(conn.id, refresh, checkStatus));
    statusBody = el("div", { class: "peek-status" }, statusDetails(conn, setSecretNames));
    sections.push(el("div", { class: "sub-section" },
      el("div", { class: "sub-head" },
        el("h3", { class: "sub-title" }, "Status"),
        headControls),
      checkStatus,
      statusBody));
    if (conn.kind === "subscription") {
      auth = connectionAuthSection(conn, async () => {
        await api.probeConnection(conn.id);
        await refresh();
      });
      sections.push(auth.node);
    }
    sections.push(el("div", { class: "sub-section" },
      el("div", { class: "sub-head" },
        el("h3", { class: "sub-title" }, "Aliases using this connection"),
        el("span", { class: "mono small muted" }, String(routes.length))),
      routes.length
        ? el("div", { class: "chips" }, routes.map((r) => el("a", { class: "chip", href: `#/aliases/${encodeSegment(r)}` }, r)))
        : el("span", { class: "hint" }, "No alias references this connection.")));
  }
  sections.push(settingsDisclosure.details);
  openPeek({
    titleMono: true,
    title: isNew ? "New connection" : conn.id,
    subtitle: isNew ? "Account login, API key secret, or custom endpoint" : `${providerName(providerId, { displayName }).product} · ${CONNECTION_AUTH_LABELS[conn.kind] || conn.kind}`,
    badge: headerBadge,
    body: sections,
    mount,
    isDirty: () => formTracker.isDirty(),
    onDispose: () => auth?.teardown(),
  });
  let shown = JSON.stringify(conn?.state);
  return {
    update(latest) {
      const next = latest.find((item) => item.id === selectedConnId);
      const state = JSON.stringify(next?.state);
      if (!next || state === shown || !statusBody?.isConnected) return;
      shown = state;
      statusBody.replaceChildren(...statusDetails(next, setSecretNames));
      updatePeekBadge(connectionAuthBadge(next, setSecretNames));
      auth?.update(next);
    },
  };
}
