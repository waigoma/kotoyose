// MCPs: servers whose tools aliases attach to a run. Header and environment values are typed directly or reference
// Secrets (`secret:NAME`); the API masks stored credentials as "***", which the editor sends back untouched.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip, dot } from "../../components/badge.js";
import { confirmButton } from "../../components/confirm.js";
import { SAVED, entityForm, entityHash, entityPage } from "../../components/entity-page.js";
import { checkGroup, field, fieldGroup, formSection, selectInput, textInput } from "../../components/form.js";
import { CREDENTIAL_KEYS, kvEditor, looksSecret } from "../../components/kv-editor.js";
import { listEditor } from "../../components/list-editor.js";
import { loadTagsByName, tagsField } from "../../components/tags-field.js";
import { errorLine, notice } from "../../components/states.js";
import { usageSection } from "../../components/used-by.js";
import { createMcpDraftsSlot, installedFromSection, loadSourcesData, sourceChip } from "../sources/badges.js";
import { beginPage, checkAllSlot, chipSlot, lastCheckedSlot, loadStatus, refreshStatus, rowRefreshSlot } from "./status.js";

export const mcpHash = (name) => entityHash("mcps", name);

const TRANSPORTS = ["stdio", "http", "sse"];
const SECTIONS = ["headers", "env"];
const SECRET_HEADER_HINT = "Store just the token in Secrets and pick Bearer as the prefix, or store the full header value.";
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
    controls.clearValueAlert();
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
      if (savedName()) refreshStatus([savedName()]);
    } catch (error) {
      controls.showValueAlert(error);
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

/**
 * Whether a failed save or check was the server refusing a hidden ("***") value: it has no saved original under that
 * key, or the destination (URL, command) changed so the stored value may not be reused.
 */
export function isMaskedValueError(error) {
  return Boolean(error && error.status === 422 && /masked value/i.test(error.message || ""));
}

const MASKED_ADVICE = "Type the hidden values again (or pick a Secrets reference) and retry.";

/**
 * Editable controls for one server definition; `read()` returns the body for `PUT /admin/mcps/{name}` or throws.
 * `showValueAlert(error)` puts a refused hidden value (isMaskedValueError) next to the headers or environment editor
 * and reports whether it did; `clearValueAlert()` removes it.
 */
export function mcpFields(server, secretNames) {
  const type = selectInput(server.type || "stdio", TRANSPORTS, { "aria-label": "Transport" });
  const url = textInput(server.url || "", { "aria-label": "URL", placeholder: "https://example.com/mcp" });
  const headers = kvEditor({ value: server.headers || {}, secretNames, secretKeyHint: CREDENTIAL_KEYS.headers, keyLabel: "Header", addLabel: "Add header", prefixes: true });
  const command = textInput(server.command || "", { "aria-label": "Command", placeholder: "npx" });
  const args = listEditor({ value: server.args || [], itemLabel: "Argument", placeholder: "--flag", addLabel: "Add argument", emptyText: "No arguments." });
  const env = kvEditor({ value: server.env || {}, secretNames, secretKeyHint: CREDENTIAL_KEYS.env, keyLabel: "Variable", addLabel: "Add variable" });
  const headersAlert = el("div", { class: "value-alert" });
  const envAlert = el("div", { class: "value-alert" });
  const remote = el("div", { class: "form" },
    field("URL", url),
    fieldGroup("Headers", [headers.node, headersAlert], { hint: el("span", { class: "hint" }, "Stored header values are hidden. Leave a hidden value empty to keep it (only while the URL stays the same).") }),
    el("p", { class: "hint" }, SECRET_HEADER_HINT));
  const local = el("div", { class: "form" },
    field("Command", command),
    fieldGroup("Arguments", args.node),
    fieldGroup("Environment", [env.node, envAlert], { hint: el("span", { class: "hint" }, "Values whose names look like credentials are hidden. Leave a hidden value empty to keep it (only while the command stays the same).") }));
  const sync = () => {
    const stdio = type.value === "stdio";
    local.hidden = !stdio;
    remote.hidden = stdio;
  };
  type.addEventListener("change", sync);
  sync();
  const clearValueAlert = () => {
    headersAlert.replaceChildren();
    envAlert.replaceChildren();
  };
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
    showValueAlert(error) {
      clearValueAlert();
      if (!isMaskedValueError(error)) return false;
      const slot = type.value === "stdio" ? envAlert : headersAlert;
      slot.replaceChildren(notice(`${String(error.message).replace(/\.?$/, ".")} ${MASKED_ADVICE}`, { tone: "negative" }));
      return true;
    },
    clearValueAlert,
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

/** The editor panel of one server (or a new one). `tags` is the loaded tag list of the kind (loadTagsByName). */
function editor({ main, context, name, isNew, server, secrets, tags, getSourcesData, sourcesPromise }) {
  const { config, refresh } = context;
  const tagList = tagsField("mcp", isNew ? null : name, isNew ? [] : (tags.byName?.[name] ?? []), { error: tags.error });
  const flash = flashes.get(name) || null;
  flashes.delete(name);
  // The saved name; it changes when a rename succeeded but saving the rest did not.
  let current = isNew ? null : name;
  const controls = mcpFields(server, secrets.names);
  const readBody = () => { try { return JSON.stringify(controls.read()); } catch { return null; } };
  let savedBody = isNew ? null : readBody();
  let isDirty = () => false;
  const save = async (target) => {
    controls.clearValueAlert();
    const body = controls.read();
    try {
      if (isNew) {
        await api.putMcp(target, body);
        refreshStatus([target]);
        await tagList.save(target);
        return { hash: mcpHash(target) };
      }
      // Rename first (it also rewrites the aliases that use the server), then save the rest under the new name.
      let renamed = null;
      try {
        if (target !== current) {
          renamed = await api.renameMcp(current, target);
          current = renamed?.name || target;
        }
        if (JSON.stringify(body) !== savedBody) {
          await api.putMcp(current, body);
          savedBody = JSON.stringify(body);
        }
      } catch (error) {
        if (!renamed) throw error;
        const failure = new Error(`${renameMessage(renamed, current)} Saving the other changes failed: ${error.message}`);
        failure.status = error.status;
        failure.cause = error;
        throw failure;
      }
      // After a rename the tags follow the new name; a failed tag save keeps the server, and this panel, on `current`.
      try {
        await tagList.save(current);
      } catch (error) {
        if (renamed) throw new Error(`${renameMessage(renamed, current)} ${error.message}`);
        throw error;
      }
      refreshStatus([current]);
      if (renamed) flashes.set(current, renameMessage(renamed, current));
      // The server was renamed now or by an earlier save whose tag save failed: the panel moves to the new name.
      if (current !== name) return { hash: mcpHash(current) };
      return { refresh: SAVED };
    } catch (error) {
      controls.showValueAlert(error.cause || error);
      throw error;
    }
  };
  const installedFromSlot = isNew ? null : el("div", { class: "mcp-slot" });
  const renderInstalledFrom = (data) => {
    if (!installedFromSlot || !data) return;
    const sourceView = data.lookup("mcps", name);
    installedFromSlot.replaceChildren(installedFromSection({
      name,
      view: sourceView,
      source: sourceView ? data.sourceFor(sourceView) : null,
      secrets,
      onSaved: () => refresh(),
    }));
  };
  if (installedFromSlot) {
    const initial = getSourcesData();
    if (initial.loaded) {
      renderInstalledFrom(initial.data);
    } else {
      sourcesPromise.then((data) => {
        if (!main.isConnected) return;
        renderInstalledFrom(data);
      });
    }
  }
  const editorForm = entityForm({
    name: isNew ? null : name,
    renamable: true,
    namePlaceholder: "e.g. github",
    nameHint: isNew ? null : "Renaming also updates the aliases that use this server.",
    beside: [field("Transport", controls.type)],
    lead: [flash ? notice(flash, { tone: "info" }) : null],
    notice: context.notice,
    requireChanges: true,
    sections: [
      controls.groups,
      tagList.node,
      checkSection(controls, () => current),
      isNew ? null : secretsSection({ name, config, secrets, isDirty: () => isDirty(), refresh }),
      installedFromSlot,
      isNew ? null : usageSection(config, "mcps", name, { singular: "server" }),
    ],
    back: "#/mcps",
    refresh,
    remove: () => api.deleteMcp(current),
    save,
  });
  isDirty = editorForm.isDirty;
  return { body: editorForm.form, isDirty: editorForm.isDirty };
}

export async function renderMcps(main, context) {
  const { config } = context;
  beginPage(Object.keys(config.mcps || {}));
  loadStatus();
  const tags = await loadTagsByName("mcp");
  if (!main.isConnected) return;
  const sourceSlots = new Map();
  const draftsSlot = createMcpDraftsSlot({ initialSources: [], refresh: context.refresh, main });
  let sourcesLoaded = false;
  let sourcesData = null;
  const sourcesPromise = loadSourcesData().then((data) => {
    sourcesLoaded = true;
    sourcesData = data;
    if (!main.isConnected || !data) return data;
    for (const [name, slots] of sourceSlots) {
      const source = data.lookup("mcps", name);
      for (const slot of slots) {
        const chip = sourceChip(source);
        slot.replaceChildren(...(chip ? [chip] : []));
      }
    }
    draftsSlot.setSources(data.sources);
    return data;
  });
  const sourceChipSlot = (name) => {
    const slot = el("span", { class: "mcp-slot" });
    if (!sourceSlots.has(name)) sourceSlots.set(name, []);
    sourceSlots.get(name).push(slot);
    if (sourcesLoaded && sourcesData) {
      const chip = sourceChip(sourcesData.lookup("mcps", name));
      if (chip) slot.replaceChildren(chip);
    }
    return slot;
  };
  await entityPage(main, context, {
    route: "mcps",
    title: "MCPs",
    subtitle: "MCP servers whose tools aliases can attach to a run.",
    newLabel: "New MCP server",
    singular: "MCP server",
    items: config.mcps || {},
    listTitle: "All MCP servers",
    listLabel: "MCP servers list",
    emptyText: "No MCP servers yet.",
    emptyAction: true,
    tagKind: "mcp",
    tagsByName: tags.byName,
    defaults: { type: "stdio" },
    headerActions: [checkAllSlot()],
    listActions: [lastCheckedSlot()],
    extra: draftsSlot.node,
    row: (name, server) => ({
      sub: [target(server), server.type || "stdio", secretsChip(valueViews(config, name))?.textContent].filter(Boolean).join(" · "),
      aside: el("span", { class: "mcp-compact-status" }, chipSlot(name), sourceChipSlot(name)),
    }),
    badge: (name, server) => el("span", { class: "row-status" }, transportChip(server), chipSlot(name), rowRefreshSlot(name)),
    editor: async ({ name, isNew, value }) => {
      const secrets = await loadSecrets();
      return editor({
        main,
        context,
        name,
        isNew,
        server: value,
        secrets,
        tags,
        getSourcesData: () => ({ loaded: sourcesLoaded, data: sourcesData }),
        sourcesPromise,
      });
    },
  });
}
