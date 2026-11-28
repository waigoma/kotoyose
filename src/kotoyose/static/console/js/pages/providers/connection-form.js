import { api } from "../../api.js";
import { pathField } from "../../path-picker.js";
import { el } from "../../dom.js";
import { KNOWN_PROVIDERS } from "../../provider-ui.js";
import { CONNECTION_KINDS, field, ENDPOINT_ONLY_PROVIDERS, isClaudeSubscription, cliConnection, providersHash, connectionBody, NEW_CONNECTION, connectionHash } from './helpers.js';

function deleteConnectionControl(id, setBusy, status, onDeleted, afterDeleteHash = "#/providers") {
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
      location.hash = afterDeleteHash;
    } catch (failure) {
      status.textContent = failure.message;
      setBusy(false);
      armed = false;
      button.textContent = "Delete connection";
    }
  });
  return button;
}

/**
 * Default connection id: "<provider>-<method>" where method is how it authenticates —
 * cli (official CLI login), token (official long-lived token), apikey or endpoint.
 * A numeric suffix avoids clashing with an existing connection.
 */
export function suggestConnectionId(provider, kind, claudeAuthMode, connections) {
  const base = (provider || "connection").trim().toLowerCase().replace(/[^a-z0-9-]+/g, "-") || "connection";
  const method = kind === "api_key" ? "apikey"
    : kind === "endpoint" ? "endpoint"
      : base === "claude" && claudeAuthMode === "secret" ? "token" : "cli";
  const taken = new Set((connections || []).map((item) => (typeof item === "string" ? item : item?.id)));
  const id = `${base}-${method}`;
  if (!taken.has(id)) return id;
  let n = 2;
  while (taken.has(`${id}-${n}`)) n += 1;
  return `${id}-${n}`;
}

export function connectionForm(conn, isNew, secretNames, connections, refresh, tracker, {
  onError = null,
  catalog = {},
  defaultProvider = "",
  filterState = {},
} = {}) {
  const start = isNew ? { provider: defaultProvider || "claude", kind: "subscription", home: "default" } : conn;
  const childPlacement = String(start.on || "").startsWith("child:") ? start.on : null;
  const status = el("p", { class: "error", role: "alert" });
  let claudeAuthMode = (!isNew && start.secret && !start.config_dir) ? "secret" : "config_dir";

  const idInput = el("input", {
    class: "input input-mono",
    type: "text",
    value: isNew ? "" : start.id,
    placeholder: "claude-cli",
    required: true,
    disabled: !isNew,
    "aria-label": "Connection ID",
  });
  // New connections get a "<provider>-<method>" id until the owner types their own.
  let idUserEdited = false;
  let autoId = "";
  idInput.addEventListener("input", () => {
    idUserEdited = true;
  });

  const providerOptions = [...new Set([...KNOWN_PROVIDERS, ...Object.keys(catalog), ...(start.provider ? [start.provider] : [])])];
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
  let configDirUserEdited = false;
  let autoConfigDir = "";
  const configDirInput = el("input", {
    class: "input input-mono",
    type: "text",
    value: start.config_dir || "",
    placeholder: "/srv/operator/.local/share/kotoyose/claude-host",
    "aria-label": "Config dir",
  });
  configDirInput.addEventListener("input", () => {
    configDirUserEdited = true;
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

  const homeHint = el("span", { class: "hint" });
  const homeField = pathField("Home", homeInput, { directories: true, hint: homeHint });
  const authFileField = pathField("Auth file", authFileInput, {
    wide: true,
    hint: el("span", { class: "hint" }, "Absolute path for Codex subscription auth.json"),
  });
  const configDirField = pathField("Config dir", configDirInput, {
    wide: true,
    directories: true,
    hint: el("span", { class: "hint" }, "Dedicated login home directory for official CLI login + /usage (host placement only; ~ is expanded on the server)"),
  });
  const endpointField = field("Endpoint", endpointInput, { wide: true });
  const secretField = field("Secret name or env:VAR", el("div", { class: "field-stack" }, secretInput, secretList), { wide: true });
  const quotaFromField = field("Quota from", quotaFromSelect, {
    wide: true,
    hint: el("span", { class: "hint" }, "Optional: show quota windows from another connection on the same account"),
  });
  const showQuotaInput = el("input", {
    type: "checkbox",
    checked: start.show_quota !== false,
    "aria-label": "Show quota on Dashboard",
  });
  showQuotaInput.checked = start.show_quota !== false;
  const showQuotaField = el("div", { class: "field wide" },
    el("label", { class: "check" },
      showQuotaInput,
      el("span", {}, "Show quota on Dashboard")),
    el("span", { class: "hint" }, "Also controls quota alerts. The panel always shows quota."));

  const dataPolicySelect = el("select", { class: "input", name: "data_policy", required: true },
    el("option", { value: "", disabled: true }, "Choose…"),
    el("option", { value: "no_training" }, "Not used for training"),
    el("option", { value: "trains" }, "Used for training"),
    el("option", { value: "unknown" }, "Unknown — treated as training"));
  dataPolicySelect.value = start.data_policy || "";
  const telemetryHint = el("span", { class: "hint" },
    "Antigravity also has its own telemetry setting (enable telemetry) in agy; check it matches this choice.");

  const syncVisibility = () => {
    const p = providerSelect.value.trim().toLowerCase();
    const endpointOnly = ENDPOINT_ONLY_PROVIDERS.has(p);
    kindSelect.disabled = endpointOnly;
    if (endpointOnly) {
      kindSelect.value = "endpoint";
      if (!dataPolicySelect.value) dataPolicySelect.value = "unknown";
    }
    const k = kindSelect.value;
    if (isNew) {
      const suggested = suggestConnectionId(p, k, claudeAuthMode, connections);
      idInput.placeholder = suggested;
      if (!idUserEdited && idInput.value === autoId) {
        autoId = suggested;
        idInput.value = autoId;
      }
    }
    telemetryHint.hidden = p !== "antigravity";
    const claudeSub = isClaudeSubscription(p, k);
    const codexSub = k === "subscription" && p === "codex";
    const cli = cliConnection(catalog, p, k);
    const printCliSub = Boolean(cli?.profile);
    const otherSub = k === "subscription" && !claudeSub && !codexSub && !printCliSub;

    authModeField.hidden = Boolean(childPlacement) || !claudeSub;
    configDirField.hidden = Boolean(childPlacement) || !((claudeSub && claudeAuthMode === "config_dir") || printCliSub);
    homeField.hidden = Boolean(childPlacement) || !(codexSub || otherSub);
    homeHint.textContent = codexSub ? "Codex home directory (default: default)" : "Account profile label (default: default)";
    authFileField.hidden = Boolean(childPlacement) || !codexSub;
    endpointField.hidden = k !== "endpoint";
    secretField.hidden = !(k === "api_key" || k === "endpoint" || (!childPlacement && claudeSub && claudeAuthMode === "secret"));

    const loginHome = cli?.login_home;
    if (isNew && !configDirUserEdited && configDirInput.value === autoConfigDir) {
      autoConfigDir = printCliSub ? loginHome : "";
      configDirInput.value = autoConfigDir;
    }
    configDirInput.placeholder = printCliSub
      ? loginHome
      : "/srv/operator/.local/share/kotoyose/claude-host";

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
  const remove = isNew ? null : deleteConnectionControl(
    start.id,
    (busy) => setBusy(busy),
    status,
    () => tracker.markClean(),
    providersHash(filterState),
  );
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
    if (!configDirField.hidden && configDirInput.required && !configDirInput.value.trim()) {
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
    if (!dataPolicySelect.value) {
      failForm("Choose a data policy.");
      return;
    }
    const claudeSub = isClaudeSubscription(providerSelect.value, kindSelect.value);
    const body = connectionBody({
      provider: providerSelect.value,
      kind: kindSelect.value,
      profile: providerSelect.value === start.provider && kindSelect.value === start.kind ? start.profile : null,
      claudeAuthMode: claudeSub ? claudeAuthMode : null,
      home: homeField.hidden ? "" : homeInput.value,
      authFile: authFileField.hidden ? "" : authFileInput.value,
      configDir: configDirField.hidden ? "" : configDirInput.value,
      endpoint: endpointField.hidden ? "" : endpointInput.value,
      secret: secretField.hidden ? "" : secretInput.value,
      quotaFrom: quotaFromSelect.value,
      dataPolicy: dataPolicySelect.value,
      showQuota: showQuotaInput.checked,
    }, catalog);
    if (childPlacement) body.on = childPlacement;
    setBusy(true);
    try {
      if (isNew) {
        if (targetId === NEW_CONNECTION) throw new Error('"new" is reserved.');
        await api.createConnection(targetId, body);
        tracker.markClean();
        location.hash = connectionHash(targetId, filterState);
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
      field("Data policy", dataPolicySelect, { hint: telemetryHint }),
      authModeField,
      homeField,
      authFileField,
      configDirField,
      endpointField,
      secretField,
      quotaFromField,
      showQuotaField),
    status,
    el("div", { class: "form-actions" },
      el("span", { class: "hint" }, "Never paste raw tokens here; reference a stored secret name or env:NAME."),
      el("div", { class: "form-actions-end" }, remove, save)));
  tracker.attach(form);
  return form;
}
