// MCPs: servers whose tools aliases attach to a run. Header and environment values are typed directly or reference
// Secrets (`secret:NAME`); the API masks stored credentials as "***", which the editor sends back untouched.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { usageByRef } from "../../core/references.js";
import { statusChip, dot } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { confirmButton, deleteControl } from "../../components/confirm.js";
import { NEW, field, fieldGroup, selectInput, textInput, validateName } from "../../components/form.js";
import { kvEditor } from "../../components/kv-editor.js";
import { listEditor } from "../../components/list-editor.js";
import { attachmentTags, listRow, pathText } from "../../components/list.js";
import { pageHeader } from "../../components/page.js";
import { openPeek } from "../../components/peek.js";
import { emptyState, errorLine, errorState, notice } from "../../components/states.js";

export const mcpHash = (name) => `#/mcps/${encodeURIComponent(name)}`;

const TRANSPORTS = ["stdio", "http", "sse"];
const HEADER_HINT = /^(proxy-)?authorization$|cookie|key|token|secret|password|auth/i;
const ENV_HINT = /key|token|secret|password|auth|credential/i;
const BUSY_WITH_EDITS = "Save or revert your changes first.";
// The result of the last "Move plain values to Secrets" per server, shown once after the page redraws.
const movedNotes = new Map();

/** The per-key value views of one server (`mcp_values[name]`), whichever of headers / env it has. */
export function valueViews(config, name) {
  const views = config.mcp_values?.[name] || {};
  return views.headers || views.env || {};
}

/** Keys with a direct (non-reference) value: all of them, and the ones the server treats as credentials. */
export function directKeys(views) {
  const entries = Object.entries(views);
  return {
    direct: entries.filter(([, view]) => view.kind === "direct" && view.set).map(([key]) => key),
    sensitive: entries.filter(([, view]) => view.kind === "direct" && view.set && view.masked).map(([key]) => key),
    allSecret: entries.length > 0 && entries.every(([, view]) => view.kind === "secret"),
  };
}

function secretsChip(views) {
  const { sensitive, allSecret } = directKeys(views);
  if (sensitive.length) return statusChip({ tone: "warning", label: "Plain values" });
  if (allSecret) return statusChip({ tone: "positive", label: "Secrets" });
  return null;
}

function transportChip(server) {
  return el("span", { class: "chip" }, server.type || "stdio");
}

function target(server) {
  if (!server) return "";
  if (server.type === "stdio" || !server.type) return [server.command, ...(server.args || [])].filter(Boolean).join(" ");
  return server.url || "";
}

/** The result of `POST /admin/mcps/{name}/check` as a status box. */
export function checkResult(result) {
  if (!result.ok) {
    return el("div", { class: "probe-box check-result", role: "status" },
      el("div", { class: "probe-head" }, dot("negative"), "Check failed",
        el("span", { class: "chip" }, result.transport || "")),
      el("p", { class: "error check-error" }, result.error || "The server did not answer."));
  }
  const tools = result.tools || [];
  const count = Number(result.tool_count) || 0;
  const info = result.server_info
    ? [result.server_info.name, result.server_info.version].filter(Boolean).join(" ")
    : "";
  return el("div", { class: "probe-box check-result", role: "status" },
    el("div", { class: "probe-head" }, dot("positive"), "Connected",
      el("span", { class: "muted small" }, `${count} ${count === 1 ? "tool" : "tools"}`)),
    info || result.protocol_version
      ? el("p", { class: "hint mono" }, [info, result.protocol_version ? `protocol ${result.protocol_version}` : ""].filter(Boolean).join(" · "))
      : null,
    tools.length
      ? el("details", { class: "raw-details" },
        el("summary", { class: "small" }, count > tools.length ? `Show the first ${tools.length} tools` : `Show ${tools.length === 1 ? "the tool" : `all ${tools.length} tools`}`),
        el("div", { class: "chips chips-top" }, tools.map((tool) => el("span", { class: "chip" }, tool))))
      : null);
}

function checkSection(name, isDirty) {
  const slot = el("div", { class: "result-slot" });
  const hint = el("p", { class: "hint" }, "Connects with the saved definition, runs initialize and tools/list, and disconnects (15 s limit).");
  const run = el("button", { class: "btn btn-sm", type: "button" }, "Check");
  run.addEventListener("click", async () => {
    if (run.disabled) return;
    run.disabled = true;
    run.textContent = "Checking…";
    slot.replaceChildren();
    try {
      const result = await api.checkMcp(name);
      slot.replaceChildren(checkResult(result || {}));
    } catch (error) {
      slot.replaceChildren(errorLine(error.message));
    } finally {
      run.disabled = false;
      run.textContent = "Check";
    }
  });
  return {
    node: el("section", { class: "sub-section", "aria-label": "Connection check" },
      el("div", { class: "sub-head" }, el("h3", { class: "sub-title" }, "Connection check"), run),
      hint, slot),
    sync() {
      hint.textContent = isDirty()
        ? "Checks the saved definition — save your changes first to check them."
        : "Connects with the saved definition, runs initialize and tools/list, and disconnects (15 s limit).";
    },
  };
}

function secretsSection({ name, views, secrets, isDirty, refresh }) {
  const { direct } = directKeys(views);
  const status = errorLine();
  const move = confirmButton({
    label: "Move plain values to Secrets",
    confirmLabel: "Confirm move",
    className: "btn btn-sm",
    status,
    onConfirm: async () => {
      if (isDirty()) throw new Error(BUSY_WITH_EDITS);
      const result = await api.moveMcpSecrets(name);
      const moved = result?.moved || [];
      movedNotes.set(name, moved.length
        ? `Moved to Secrets: ${moved.map((item) => `${item.key} → ${item.secret}`).join(", ")}.`
        : "No plain values to move.");
      await refresh();
    },
  });
  let explanation;
  if (secrets.error) {
    move.disabled = true;
    explanation = secrets.status === 503
      ? `Secrets are not available on this server (${secrets.error}). Configure the secret store to move values.`
      : `Could not list Secrets: ${secrets.error}`;
  } else if (!direct.length) {
    move.disabled = true;
    explanation = "Every value is already a Secrets reference (or empty).";
  } else {
    explanation = `Stores ${direct.join(", ")} in Secrets as mcp-${name}-<key> and keeps only secret: references in the configuration.`;
  }
  const moved = movedNotes.get(name);
  movedNotes.delete(name);
  return el("section", { class: "sub-section", "aria-label": "Secrets" },
    el("div", { class: "sub-head" }, el("h3", { class: "sub-title" }, "Secrets"), move),
    moved ? notice(moved, { tone: "info" }) : null,
    el("p", { class: "hint" }, explanation),
    status);
}

function usageSection(config, name) {
  const aliases = usageByRef(config, "mcps").get(name)?.models || [];
  return el("section", { class: "sub-section", "aria-label": "Used by" },
    el("div", { class: "sub-head" },
      el("h3", { class: "sub-title" }, "Used by"),
      el("span", { class: "mono small muted" }, String(aliases.length))),
    aliases.length
      ? attachmentTags(aliases, (alias) => `#/aliases/${encodeURIComponent(alias)}`)
      : el("p", { class: "hint" }, "No alias uses this server yet."));
}

/** Editable controls for one server definition; `read()` returns the body for `PUT /admin/mcps/{name}` or throws. */
export function mcpFields(server, secretNames) {
  const type = selectInput(server.type || "stdio", TRANSPORTS, { "aria-label": "Transport" });
  const url = textInput(server.url || "", { "aria-label": "URL", placeholder: "https://example.com/mcp" });
  const headers = kvEditor({ value: server.headers || {}, secretNames, secretKeyHint: HEADER_HINT, keyLabel: "Header", addLabel: "Add header" });
  const command = textInput(server.command || "", { "aria-label": "Command", placeholder: "npx" });
  const args = listEditor({ value: server.args || [], itemLabel: "Argument", placeholder: "--flag", addLabel: "Add argument", emptyText: "No arguments." });
  const env = kvEditor({ value: server.env || {}, secretNames, secretKeyHint: ENV_HINT, keyLabel: "Variable", addLabel: "Add variable" });
  const remote = el("div", { class: "form" },
    field("URL", url),
    fieldGroup("Headers", headers.node, { hint: el("span", { class: "hint" }, "Stored header values are hidden. Leave a hidden value empty to keep it.") }));
  const local = el("div", { class: "form" },
    field("Command", command),
    fieldGroup("Arguments", args.node),
    fieldGroup("Environment", env.node, { hint: el("span", { class: "hint" }, "Values whose names look like credentials are hidden. Leave a hidden value empty to keep it.") }));
  const sync = () => {
    const stdio = type.value === "stdio";
    local.hidden = !stdio;
    remote.hidden = stdio;
  };
  type.addEventListener("change", sync);
  sync();
  return {
    type,
    groups: [remote, local],
    read() {
      if (type.value === "stdio") {
        const commandText = command.value.trim();
        if (!commandText) throw new Error("Command is required.");
        return { type: "stdio", command: commandText, args: args.read(), env: env.read() };
      }
      const urlText = url.value.trim();
      if (!urlText) throw new Error("URL is required.");
      return { type: type.value, url: urlText, headers: headers.read() };
    },
  };
}

async function loadSecrets() {
  try {
    const data = await api.secrets();
    return { names: (data?.secrets || []).map((secret) => secret.name).sort() };
  } catch (error) {
    return { names: null, error: error.message, status: error.status };
  }
}

function detail({ main, context, name, isNew, server, secrets }) {
  const { config, refresh, notice: flash } = context;
  const back = "#/mcps";
  const views = isNew ? {} : valueViews(config, name);
  const controls = mcpFields(server, secrets.names);
  const nameInput = textInput(isNew ? "" : name, { required: true, disabled: !isNew, "aria-label": "Name", placeholder: "e.g. github" });
  const status = errorLine();
  const save = el("button", { class: "btn btn-primary", type: "submit", disabled: !isNew }, isNew ? "Create" : "Save changes");
  const done = el("p", { class: "hint form-status", role: "status" }, flash || null);
  let dirty = false;
  let deleted = false;
  const isDirty = () => dirty && !deleted;
  const check = isNew ? null : checkSection(name, isDirty);
  const deletion = isNew ? null : deleteControl({
    label: "Delete",
    onDelete: () => api.deleteMcp(name),
    status,
    backHash: back,
    onDeleted: () => { deleted = true; },
    setBusy: (busy) => { save.disabled = busy; },
  });
  const form = el("form", { class: "form", onsubmit: async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    const target = validateName(nameInput.value, isNew);
    if (target.error) { status.textContent = target.error; return; }
    let body;
    try {
      body = controls.read();
    } catch (error) {
      status.textContent = error.message;
      return;
    }
    save.disabled = true;
    status.textContent = "";
    try {
      await api.putMcp(target.name, body);
      dirty = false;
      if (isNew) location.hash = mcpHash(target.name);
      else await refresh({ notice: "Saved." });
    } catch (error) {
      status.textContent = error.message;
      save.disabled = false;
    }
  } },
  el("div", { class: "form-grid" },
    field("Name", nameInput, { hint: isNew ? null : el("span", { class: "hint" }, "MCP servers cannot be renamed yet.") }),
    field("Transport", controls.type)),
  controls.groups,
  check?.node,
  isNew ? null : secretsSection({ name, views, secrets, isDirty, refresh }),
  isNew ? null : usageSection(config, name),
  status,
  el("div", { class: "form-actions" }, deletion, el("div", { class: "form-actions-end" }, done, save)));
  const changed = () => {
    dirty = true;
    done.textContent = "";
    save.disabled = false;
    check?.sync();
  };
  form.addEventListener("input", changed);
  form.addEventListener("change", changed);
  return { form, isDirty };
}

export async function renderMcps(main, context) {
  const { config, rest } = context;
  const servers = config.mcps || {};
  const names = Object.keys(servers).sort();
  const selected = rest[0] || null;
  main.append(
    pageHeader({
      title: "MCPs",
      subtitle: "MCP servers whose tools aliases can attach to a run.",
      actions: el("a", { class: "btn btn-primary", href: mcpHash(NEW) }, "New MCP server"),
    }),
    card({
      title: "All MCP servers",
      count: names.length,
      ariaLabel: "MCP servers list",
      flush: true,
      body: names.length === 0
        ? emptyState("No MCP servers yet.", el("a", { class: "btn btn-sm", href: mcpHash(NEW) }, "New MCP server"))
        : el("div", { class: "rows" }, names.map((name) => listRow({
          title: name,
          sub: pathText(target(servers[name])),
          meta: [transportChip(servers[name]), secretsChip(valueViews(config, name))],
          href: mcpHash(name),
          selected: name === selected,
        }))),
    }),
  );
  if (!selected) return;
  const onClose = () => { location.hash = "#/mcps"; };
  const isNew = selected === NEW;
  const server = isNew ? { type: "stdio" } : servers[selected];
  if (!server) {
    openPeek({ title: selected, titleMono: true, body: errorState(`No MCP server named "${selected}".`), onClose });
    return;
  }
  const secrets = await loadSecrets();
  if (!main.isConnected) return;
  const { form, isDirty } = detail({ main, context, name: selected, isNew, server, secrets });
  openPeek({
    title: isNew ? "New MCP server" : selected,
    titleMono: !isNew,
    badge: isNew ? null : transportChip(server),
    body: form,
    onClose,
    isDirty,
  });
}
