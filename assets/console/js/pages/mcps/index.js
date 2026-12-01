// MCPs: servers whose tools aliases attach to a run. Header and environment values are typed directly or reference
// Secrets (`secret:NAME`); the API masks stored credentials as "***", which the editor sends back untouched.

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip, dot } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { confirmButton, deleteControl } from "../../components/confirm.js";
import { NEW, checkGroup, field, fieldGroup, formSection, selectInput, textInput, validateName } from "../../components/form.js";
import { CREDENTIAL_KEYS, kvEditor, looksSecret } from "../../components/kv-editor.js";
import { usageSection } from "../../components/library-page.js";
import { listEditor } from "../../components/list-editor.js";
import { listRow, pathText } from "../../components/list.js";
import { pageHeader } from "../../components/page.js";
import { openPeek } from "../../components/peek.js";
import { emptyState, errorLine, errorState, notice } from "../../components/states.js";

export const mcpHash = (name) => `#/mcps/${encodeSegment(name)}`;

const TRANSPORTS = ["stdio", "http", "sse"];
const SECTIONS = ["headers", "env"];
const BUSY_WITH_EDITS = "Save or revert your changes first.";
const CHECK_HINT = "Connects with the values in this form (unsaved changes included), runs initialize and tools/list, "
  + "and disconnects (15 s limit). Nothing is saved.";
// A message for the next render of a server's panel: what a move to Secrets did, or what a rename changed.
const flashes = new Map();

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

/** The result of an MCP check (`POST /admin/mcps/check`) as a status box. */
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

/**
 * Direct values of one server that could move to Secrets (`mcp_values[name]`): `{ section, key, suggested }`, where
 * `suggested` marks keys whose names look like credentials (the kvEditor heuristic).
 */
export function movableKeys(config, name) {
  const views = config.mcp_values?.[name] || {};
  return SECTIONS.flatMap((section) => Object.entries(views[section] || {})
    .filter(([, view]) => view.kind === "direct" && view.set)
    .map(([key]) => ({ section, key, suggested: looksSecret(CREDENTIAL_KEYS[section], key) })));
}

/** "Check" runs the definition currently in the form; `savedName()` lets the server restore masked values. */
function checkSection(controls, savedName) {
  const slot = el("div", { class: "result-slot" });
  const run = el("button", { class: "btn btn-sm", type: "button" }, "Check");
  run.addEventListener("click", async () => {
    if (run.disabled) return;
    let server;
    try {
      server = controls.read();
    } catch (error) {
      slot.replaceChildren(errorLine(error.message));
      return;
    }
    run.disabled = true;
    run.textContent = "Checking…";
    slot.replaceChildren();
    try {
      slot.replaceChildren(checkResult(await api.checkMcpDraft(savedName(), server) || {}));
    } catch (error) {
      slot.replaceChildren(errorLine(error.message));
    } finally {
      run.disabled = false;
      run.textContent = "Check";
    }
  });
  return formSection({ title: "Connection check", actions: run, fields: [el("p", { class: "hint" }, CHECK_HINT), slot] });
}

function secretsExplanation(name, secrets, movable) {
  if (secrets.error) {
    return secrets.status === 503
      ? `Secrets are not available on this server (${secrets.error}). Configure the secret store to move values.`
      : `Could not list Secrets: ${secrets.error}`;
  }
  if (!movable.length) return "Every value is already a Secrets reference (or empty).";
  return `Moves the ticked values into Secrets as mcp-${name}-<key> and keeps only secret: references in the `
    + "configuration. Keys that look like credentials start ticked.";
}

/** Tick direct values (credential-like keys start ticked) and move them to Secrets. */
function secretsSection({ name, config, secrets, isDirty, refresh }) {
  const movable = movableKeys(config, name);
  const status = errorLine();
  const encode = ({ section, key }) => JSON.stringify([section, key]);
  const picks = checkGroup({
    options: movable.map((item) => ({ value: encode(item), label: item.key, detail: item.section })),
    value: movable.filter((item) => item.suggested).map(encode),
    names: true,
  });
  const selection = () => picks.read().map((value) => {
    const [section, key] = JSON.parse(value);
    return { section, key };
  });
  const move = confirmButton({
    label: "Move selected to Secrets",
    confirmLabel: "Confirm move",
    className: "btn btn-sm",
    status,
    onConfirm: async () => {
      if (isDirty()) throw new Error(BUSY_WITH_EDITS);
      const keys = selection();
      if (!keys.length) throw new Error("Tick at least one value to move.");
      const moved = (await api.moveMcpSecrets(name, keys))?.moved || [];
      flashes.set(name, moved.length
        ? `Moved to Secrets: ${moved.map((item) => `${item.section ? `${item.section} ` : ""}${item.key} → ${item.secret}`).join(", ")}.`
        : "No values were moved.");
      await refresh();
    },
  });
  const syncMove = () => { move.disabled = Boolean(secrets.error) || selection().length === 0; };
  // Ticking a value is not an edit of the definition, so it must not mark the form dirty.
  for (const type of ["change", "input"]) {
    picks.node.addEventListener(type, (event) => {
      event.stopPropagation?.();
      syncMove();
    });
  }
  syncMove();
  return formSection({
    title: "Secrets",
    actions: movable.length ? move : null,
    fields: [
      el("p", { class: "hint" }, secretsExplanation(name, secrets, movable)),
      movable.length && !secrets.error ? picks.node : null,
      status,
    ],
  });
}

/** Editable controls for one server definition; `read()` returns the body for `PUT /admin/mcps/{name}` or throws. */
export function mcpFields(server, secretNames) {
  const type = selectInput(server.type || "stdio", TRANSPORTS, { "aria-label": "Transport" });
  const url = textInput(server.url || "", { "aria-label": "URL", placeholder: "https://example.com/mcp" });
  const headers = kvEditor({ value: server.headers || {}, secretNames, secretKeyHint: CREDENTIAL_KEYS.headers, keyLabel: "Header", addLabel: "Add header" });
  const command = textInput(server.command || "", { "aria-label": "Command", placeholder: "npx" });
  const args = listEditor({ value: server.args || [], itemLabel: "Argument", placeholder: "--flag", addLabel: "Add argument", emptyText: "No arguments." });
  const env = kvEditor({ value: server.env || {}, secretNames, secretKeyHint: CREDENTIAL_KEYS.env, keyLabel: "Variable", addLabel: "Add variable" });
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

function renameMessage(result, name) {
  const aliases = result?.updated_aliases || [];
  return aliases.length
    ? `Renamed to ${name}. Updated ${aliases.length === 1 ? "alias" : "aliases"}: ${aliases.join(", ")}.`
    : `Renamed to ${name}. No alias referred to it.`;
}

function detail({ context, name, isNew, server, secrets }) {
  const { config, refresh } = context;
  const back = "#/mcps";
  const flash = flashes.get(name) || null;
  flashes.delete(name);
  // The saved name; it changes when a rename succeeded but saving the rest did not.
  let current = isNew ? null : name;
  const controls = mcpFields(server, secrets.names);
  const readBody = () => { try { return JSON.stringify(controls.read()); } catch { return null; } };
  let savedBody = isNew ? null : readBody();
  const nameInput = textInput(isNew ? "" : name, { required: true, "aria-label": "Name", placeholder: "e.g. github" });
  const status = errorLine();
  const save = el("button", { class: "btn btn-primary", type: "submit", disabled: !isNew }, isNew ? "Create" : "Save changes");
  const done = el("p", { class: "hint form-status", role: "status" }, context.notice || null);
  let dirty = false;
  let deleted = false;
  const isDirty = () => dirty && !deleted;
  const deletion = isNew ? null : deleteControl({
    label: "Delete",
    onDelete: () => api.deleteMcp(current),
    status,
    backHash: back,
    onDeleted: () => { deleted = true; },
    setBusy: (busy) => { save.disabled = busy; },
  });
  const form = el("form", { class: "form", onsubmit: async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    const typed = nameInput.value.trim();
    const target = validateName(nameInput.value, isNew || typed !== current);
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
    if (isNew) {
      try {
        await api.putMcp(target.name, body);
        dirty = false;
        location.hash = mcpHash(target.name);
      } catch (error) {
        status.textContent = error.message;
        save.disabled = false;
      }
      return;
    }
    const renaming = target.name !== current;
    let renamed = null;
    try {
      // Rename first (it also rewrites the aliases that use the server), then save the rest under the new name.
      if (renaming) {
        renamed = await api.renameMcp(current, target.name);
        current = renamed?.name || target.name;
      }
      if (JSON.stringify(body) !== savedBody) {
        await api.putMcp(current, body);
        savedBody = JSON.stringify(body);
      }
      dirty = false;
      if (renaming) {
        flashes.set(current, renameMessage(renamed, current));
        location.hash = mcpHash(current);
      } else {
        await refresh({ notice: "Saved." });
      }
    } catch (error) {
      status.textContent = renamed
        ? `${renameMessage(renamed, current)} Saving the other changes failed: ${error.message}`
        : error.message;
      save.disabled = false;
    }
  } },
  flash ? notice(flash, { tone: "info" }) : null,
  el("div", { class: "form-grid" },
    field("Name", nameInput, { hint: isNew ? null : el("span", { class: "hint" }, "Renaming also updates the aliases that use this server.") }),
    field("Transport", controls.type)),
  controls.groups,
  checkSection(controls, () => current),
  isNew ? null : secretsSection({ name, config, secrets, isDirty, refresh }),
  isNew ? null : usageSection(config, "mcps", name, { singular: "server" }),
  status,
  el("div", { class: "form-actions" }, deletion, el("div", { class: "form-actions-end" }, done, save)));
  const changed = () => {
    dirty = true;
    done.textContent = "";
    save.disabled = false;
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
  const { form, isDirty } = detail({ context, name: selected, isNew, server, secrets });
  openPeek({
    title: isNew ? "New MCP server" : selected,
    titleMono: !isNew,
    badge: isNew ? null : transportChip(server),
    body: form,
    onClose,
    isDirty,
  });
}
