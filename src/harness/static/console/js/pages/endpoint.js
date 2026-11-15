// Endpoint: inbound OpenAI-compatible base URL, client API keys, and legacy bearer token usage.

import { api } from "../api.js";
import { dot, el, errorLine } from "../dom.js";
import { count, timeLabel } from "../format.js";

function showCreatedKeyDialog(result, onClose) {
  const secretInput = el("input", {
    class: "input input-mono",
    type: "text",
    readonly: true,
    value: result.key || "",
    "aria-label": "New API key",
  });
  const copyBtn = el("button", { class: "btn btn-primary", type: "button" }, "Copy");
  const closeBtn = el("button", { class: "btn", type: "button" }, "Close");

  const dialog = el("dialog", { class: "modal", "aria-labelledby": "new-key-title" },
    el("div", { class: "modal-body" },
      el("h2", { class: "card-title", id: "new-key-title" }, "API key created"),
      el("p", { class: "secondary" }, "Copy this key now. You will not see this key again."),
      el("dl", { class: "kv" },
        el("dt", {}, "Name"),
        el("dd", { class: "mono" }, result.name || "—"),
        el("dt", {}, "Caller"),
        el("dd", { class: "mono" }, result.caller || "—")),
      secretInput,
      el("div", { class: "modal-actions" }, copyBtn, closeBtn)));

  copyBtn.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(secretInput.value);
      copyBtn.textContent = "Copied";
    } catch (cause) {
      secretInput.select();
      copyBtn.textContent = "Select and copy";
    }
  });
  closeBtn.addEventListener("click", () => {
    dialog.close();
  });
  dialog.addEventListener("close", () => {
    secretInput.value = "";
    dialog.remove();
    onClose();
  });

  document.body.append(dialog);
  dialog.showModal();
  secretInput.focus();
  secretInput.select();
}

function baseUrlCard() {
  const baseUrl = `${location.origin}/v1`;
  const copyBtn = el("button", { class: "btn btn-sm", type: "button" }, "Copy URL");
  copyBtn.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(baseUrl);
      copyBtn.textContent = "Copied";
      setTimeout(() => {
        if (copyBtn.isConnected) copyBtn.textContent = "Copy URL";
      }, 1500);
    } catch (cause) {
      copyBtn.textContent = "Copy failed";
    }
  });

  return el("section", { class: "card", "aria-label": "Inbound base URL" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Inbound endpoint"),
      el("span", { class: "mono small muted" }, "/v1")),
    el("div", { class: "card-body stack" },
      el("div", { class: "copy-row" },
        el("span", { class: "copy-box mono" }, baseUrl),
        copyBtn),
      el("p", { class: "hint" },
        "Point OpenAI-compatible clients at this base URL with Authorization: Bearer <api-key>.")));
}

function keyActionButton(keyRow, statusError, reload) {
  const isRevoked = Boolean(keyRow.revoked_at);
  const idleLabel = isRevoked ? "Delete" : "Revoke";
  const armedLabel = isRevoked ? "Confirm delete" : "Confirm revoke";
  let armed = false;

  const button = el("button", {
    class: `btn btn-sm${isRevoked ? " btn-danger" : ""}`,
    type: "button",
  }, idleLabel);

  button.addEventListener("click", async () => {
    if (!armed) {
      armed = true;
      button.textContent = armedLabel;
      statusError.textContent = "";
      return;
    }
    button.disabled = true;
    statusError.textContent = "";
    try {
      if (isRevoked) {
        await api.deleteApiKey(keyRow.name);
      } else {
        await api.revokeApiKey(keyRow.name);
      }
      await reload();
    } catch (failure) {
      statusError.textContent = failure.message;
      button.disabled = false;
      armed = false;
      button.textContent = idleLabel;
    }
  });
  return button;
}

function keysCard(data, reload) {
  const keys = data.keys || [];
  const callers = data.callers || [];
  const createError = errorLine("");
  const actionError = errorLine("");

  const nameInput = el("input", {
    class: "input input-mono",
    type: "text",
    required: true,
    pattern: "^[A-Za-z0-9_.-]+$",
    placeholder: "client-name",
    "aria-label": "Key name",
  });
  const callerSelect = el("select", { class: "input", required: true, "aria-label": "Caller" },
    ...(callers.length === 0
      ? [el("option", { value: "" }, "No callers configured")]
      : callers.map((name) => el("option", { value: name }, name))));
  const createBtn = el("button", { class: "btn btn-primary", type: "submit", disabled: callers.length === 0 }, "Create key");

  const form = el("form", { class: "form" },
    el("div", { class: "inline-form" },
      el("label", { class: "field" },
        el("span", { class: "field-label" }, "Name"),
        nameInput),
      el("label", { class: "field" },
        el("span", { class: "field-label" }, "Caller scope"),
        callerSelect),
      createBtn),
    createError);

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    createError.textContent = "";
    const keyName = nameInput.value.trim();
    if (!keyName) {
      createError.textContent = "Key name is required.";
      return;
    }
    if (!callerSelect.value) {
      createError.textContent = "Caller is required.";
      return;
    }
    createBtn.disabled = true;
    try {
      const result = await api.createApiKey(keyName, callerSelect.value);
      nameInput.value = "";
      showCreatedKeyDialog(result, reload);
    } catch (failure) {
      createError.textContent = failure.message;
    } finally {
      createBtn.disabled = false;
    }
  });

  const table = keys.length === 0
    ? el("p", { class: "muted" }, "No client API keys yet.")
    : el("div", { class: "table-scroll" },
      el("table", { class: "table" },
        el("thead", {}, el("tr", {},
          el("th", {}, "Name"),
          el("th", {}, "Caller"),
          el("th", {}, "Key"),
          el("th", {}, "Created"),
          el("th", {}, "Last used"),
          el("th", {}, "Status"),
          el("th", { class: "num" }, "Action"))),
        el("tbody", {}, keys.map((row) => {
          const isRevoked = Boolean(row.revoked_at);
          return el("tr", {},
            el("td", { class: "mono small" }, row.name),
            el("td", { class: "mono small" }, row.caller || "Unbound (re-issue)"),
            el("td", { class: "mono small" }, `${row.prefix}…${row.last4}`),
            el("td", { class: "mono small" }, timeLabel(row.created_at)),
            el("td", { class: "mono small" }, row.last_used_at ? timeLabel(row.last_used_at) : "Never"),
            el("td", { class: "small" },
              el("span", { class: "row-status" },
                dot(isRevoked ? "negative" : "positive"),
                isRevoked ? `Revoked · ${timeLabel(row.revoked_at)}` : "Active")),
            el("td", { class: "num" }, keyActionButton(row, actionError, reload)));
        }))));

  return el("section", { class: "card", "aria-label": "API keys" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "API keys"),
      el("span", { class: "mono small muted" }, String(keys.length))),
    el("div", { class: "card-body detail-body" },
      form,
      actionError,
      table));
}

function callersCard(data) {
  const policies = data.caller_policies || [];
  const body = policies.length === 0
    ? el("p", { class: "muted" }, "No callers configured.")
    : el("div", { class: "table-scroll" },
      el("table", { class: "table" },
        el("thead", {}, el("tr", {},
          el("th", {}, "Name"),
          el("th", {}, "Aliases"),
          el("th", {}, "Places"),
          el("th", {}, "Max surface"),
          el("th", { class: "num" }, "Workspace roots"))),
        el("tbody", {}, policies.map((policy) => el("tr", {},
          el("td", { class: "mono small" }, policy.name),
          el("td", { class: "mono small" }, (policy.aliases || []).join(", ") || "none"),
          el("td", { class: "mono small" }, (policy.places || []).join(", ") || "none"),
          el("td", { class: "mono small" }, policy.max_surface || "—"),
          el("td", { class: "mono small num" }, count(policy.workspace_roots_count ?? 0)))))));

  return el("section", { class: "card", "aria-label": "Callers" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Callers"),
      el("span", { class: "mono small muted" }, String(policies.length))),
    el("div", { class: "card-body" }, body));
}

function legacyCard(data) {
  const legacy = data.legacy || {};
  const enabled = Boolean(data.legacy_bearer);
  const aliases = legacy.aliases || {};
  const aliasEntries = Object.entries(aliases);
  const aliasText = aliasEntries.length === 0
    ? "none"
    : aliasEntries.map(([alias, used]) => `${alias} (${used})`).join(", ");
  return el("section", { class: "card", "aria-label": "Legacy token usage" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Legacy bearer token"),
      el("span", { class: "row-status small" },
        dot(enabled ? "warning" : "positive"),
        enabled ? "Enabled" : "Disabled")),
    el("div", { class: "card-body stack" },
      el("p", { class: "mono small" },
        `legacy token: ${legacy.use_count ?? 0} requests since start, aliases: ${aliasText}`),
      el("dl", { class: "kv" },
        el("dt", {}, "Legacy bearer"),
        el("dd", {}, enabled ? "On" : "Off"),
        el("dt", {}, "Uses since restart"),
        el("dd", { class: "mono" }, count(legacy.use_count ?? 0)),
        el("dt", {}, "Aliases used"),
        el("dd", { class: "mono" }, aliasText),
        el("dt", {}, "Last used"),
        el("dd", { class: "mono" }, legacy.last_used_at ? timeLabel(legacy.last_used_at) : "Never")),
      el("p", { class: "hint" },
        "Turning legacy_bearer off is a file setting in the machine execution config (HARNESS_EXECUTION_CONFIG).")));
}

export async function renderEndpoint(main, { refresh }) {
  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Endpoint"),
        el("p", { class: "page-sub" },
          "AHS inbound API base URL, scoped client API keys, caller policies, and legacy token usage."))));

  let data;
  try {
    data = await api.apiKeys();
  } catch (error) {
    if (!main.isConnected) return;
    main.append(el("section", { class: "card card-body" },
      errorLine(`Could not load API key data: ${error.message}`)));
    return;
  }
  if (!main.isConnected) return;

  main.append(
    baseUrlCard(),
    keysCard(data, refresh),
    callersCard(data),
    legacyCard(data),
  );
}
