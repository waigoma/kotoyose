// MCPs: servers whose tools aliases attach to a run. Header and environment values are typed directly or reference
// Secrets (`secret:NAME`); the API masks stored credentials as "***", which the editor sends back untouched.

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip, dot } from "../../components/badge.js";
import { confirmButton } from "../../components/confirm.js";
import { SAVED, entityForm, entityHash, entityPage } from "../../components/entity-page.js";
import { checkGroup, formSection, segmentedControl, textInput } from "../../components/form.js";
import { CREDENTIAL_KEYS, kvEditor, looksSecret } from "../../components/kv-editor.js";
import { listEditor } from "../../components/list-editor.js";
import { loadTagsByName, tagChips } from "../../components/tags-field.js";
import { propertyRows } from "../../components/settings-parts.js";
import { toolsCard } from "./tools-card.js";
import { errorLine, notice } from "../../components/states.js";
import { usageSection } from "../../components/used-by.js";
import { createMcpDraftsSlot, installedFromSection, loadSourcesData } from "../sources/badges.js";
import { sourceLabel, sourceTooltip } from "../sources/model.js";
import { compactStatusAside, compactStatusDot, beginPage, checkAllSlot, headerStatusSlot, isCheckingServer, lastCheckedSlot, loadStatus, refreshStatus, statusOf } from "./status.js";

/** Hash for an MCP editor. */
export const mcpHash = (name) => entityHash("mcps", name);

const TRANSPORTS = [
  { value: "http", label: "HTTP" },
  { value: "sse", label: "SSE" },
  { value: "stdio", label: "Command" },
];
const SECTIONS = ["headers", "env"];
const BUSY_WITH_EDITS = "Save or revert your changes first.";
const CHECK_HINT = "Uses the values in this form; nothing is saved.";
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

function checkSection(runDraftCheck, result) {
  const run = el("button", { class: "btn btn-sm", type: "button", onclick: runDraftCheck }, "Check");
  const node = formSection({ title: "Connection check", actions: run, fields: [el("p", { class: "hint" }, CHECK_HINT), result] });
  return { node, run };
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
  let transport = server.type || "stdio";
  const url = textInput(server.url || "", { "aria-label": "URL", placeholder: "https://example.com/mcp" });
  const headers = kvEditor({ valueKinds: true, value: server.headers || {}, secretNames, secretKeyHint: CREDENTIAL_KEYS.headers, keyLabel: "Header", addLabel: "Add header", prefixes: true });
  const command = textInput(server.command || "", { "aria-label": "Command", placeholder: "npx" });
  const args = listEditor({ value: server.args || [], itemLabel: "Argument", placeholder: "--flag", addLabel: "Add argument", emptyText: "No arguments." });
  const env = kvEditor({ valueKinds: true, value: server.env || {}, secretNames, secretKeyHint: CREDENTIAL_KEYS.env, keyLabel: "Variable", addLabel: "Add variable" });
  const headersAlert = el("div", { class: "value-alert" });
  const envAlert = el("div", { class: "value-alert" });
  const remote = propertyRows([
    { label: "URL", control: url },
    { label: "Headers", control: [headers.node, headersAlert] },
  ]);
  const local = propertyRows([
    { label: "Command", control: command },
    { label: "Arguments", control: args.node },
    { label: "Environment", control: [env.node, envAlert] },
  ]);
  const sync = () => {
    local.hidden = transport !== "stdio";
    remote.hidden = transport === "stdio";
  };
  const type = segmentedControl({
    label: "Connect by", options: TRANSPORTS, value: transport, size: "sm",
    onChange(next) {
      transport = next;
      sync();
      type.dispatchEvent(new Event("change", { bubbles: true }));
    },
  });
  sync();
  const clearValueAlert = () => {
    headersAlert.replaceChildren();
    envAlert.replaceChildren();
  };
  return {
    groups: [propertyRows([{ label: "Connect by", control: type }]), remote, local],
    read() {
      if (transport === "stdio") {
        const commandText = command.value.trim();
        if (!commandText) throw new Error("Command is required.");
        return { type: "stdio", command: commandText, args: args.read(), env: env.read() };
      }
      const urlText = url.value.trim();
      if (!urlText) throw new Error("URL is required.");
      return { type: transport, url: urlText, headers: headers.read() };
    },
    showValueAlert(error) {
      clearValueAlert();
      if (!isMaskedValueError(error)) return false;
      const slot = transport === "stdio" ? envAlert : headersAlert;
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
  const tagList = tagChips("mcp", isNew ? null : name, isNew ? [] : (tags.byName?.[name] ?? []), { error: tags.error, suggestions: Object.values(tags.byName || {}).flat() });
  const flash = flashes.get(name) || null;
  flashes.delete(name);
  // The saved name; it changes when a rename succeeded but saving the rest did not.
  let current = isNew ? null : name;
  const controls = mcpFields(server, secrets.names);
  const readBody = () => { try { return JSON.stringify(controls.read()); } catch { return null; } };
  let savedBody = isNew ? null : readBody();
  let installedFrom;
  // A retry can finish saving the source without writing an already-saved definition again.
  let bodySavedForSource = false;
  let isDirty = () => false;
  const save = async (target) => {
    controls.clearValueAlert();
    const body = controls.read();
    const serialized = JSON.stringify(body);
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
        const sourceChanged = installedFrom?.isChanged?.();
        if (serialized !== savedBody || (sourceChanged && !bodySavedForSource)) {
          await api.putMcp(current, body);
          savedBody = serialized;
          bodySavedForSource = sourceChanged;
        }
      } catch (error) {
        if (!renamed) throw error;
        const failure = new Error(`${renameMessage(renamed, current)} Saving the other changes failed: ${error.message}`);
        failure.status = error.status;
        failure.cause = error;
        throw failure;
      }
      // Metadata follows the saved name, including on a retry after a rename.
      try {
        await installedFrom?.save?.(current);
        bodySavedForSource = false;
        await tagList.save(current);
      } catch (error) {
        if (renamed) throw new Error(`${renameMessage(renamed, current)} ${error.message}`);
        throw error;
      }
      refreshStatus([current]);
      if (renamed) flashes.set(current, renameMessage(renamed, current));
      // Navigate after finishing a rename, even if metadata needed a retry.
      if (current !== name) return { hash: mcpHash(current) };
      return { refresh: SAVED };
    } catch (error) {
      controls.showValueAlert(error.cause || error);
      throw error;
    }
  };
  const installedFromSlot = isNew ? null : el("div", { class: "mcp-slot" });
  const sourceLine = isNew ? null : el("div", { class: "small muted" });
  const renderInstalledFrom = (data) => {
    if (!installedFromSlot || !data) return;
    const sourceView = data.lookup("mcps", name);
    const source = sourceView ? data.sourceFor(sourceView) : null;
    const label = sourceView?.label || sourceLabel(source);
    const sourceId = sourceView?.source_id || source?.id;
    sourceLine.replaceChildren(...(label ? [
      "Installed from source ",
      sourceId ? el("a", { href: `#/sources/${encodeSegment(sourceId)}` }, label) : label,
    ] : []));
    installedFrom = installedFromSection({ view: sourceView, source, secrets });
    installedFromSlot.replaceChildren(installedFrom.node);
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
  let draftStatus = null;
  let checking = false;
  const getStatus = () => draftStatus ?? statusOf(current);
  const resultSlot = el("div", { class: "result-slot" });
  async function runDraftCheck() {
    if (checking) return;
    controls.clearValueAlert();
    let body;
    try {
      body = controls.read();
    } catch (error) {
      resultSlot.replaceChildren(errorLine(error.message));
      return;
    }
    const savedName = current;
    checking = true;
    check.run.disabled = true;
    check.run.textContent = "Checking…";
    resultSlot.replaceChildren();
    headerStatus.redraw();
    try {
      const result = await api.checkMcpDraft(savedName, body) || {};
      draftStatus = {
        state: result.category || (result.ok ? "connected" : "error"),
        tool_count: result.tool_count,
        tools: result.tool_details,
        error: result.error,
      };
      resultSlot.replaceChildren(checkResult(result));
      if (savedName) void refreshStatus([savedName]);
    } catch (error) {
      controls.showValueAlert(error);
      draftStatus = { state: "error", error: error.message };
      resultSlot.replaceChildren(errorLine(error.message));
    } finally {
      checking = false;
      check.run.disabled = false;
      check.run.textContent = "Check";
      headerStatus.redraw();
    }
  }
  const check = checkSection(runDraftCheck, resultSlot);
  const busy = () => checking || Boolean(name && isCheckingServer(name));
  const tools = toolsCard({
    name, getStatus: () => busy() ? { state: "checking" } : getStatus(),
    onCheck: runDraftCheck,
  });
  const headerStatus = headerStatusSlot({
    getStatus, isChecking: busy, onCheck: runDraftCheck, onRedraw: tools.redraw,
  });
  const secretDetails = isNew ? null : el("details", { class: "sub-section" },
    el("summary", { class: "sub-title" }, "Secrets"),
    secretsSection({ name, config, secrets, isDirty: () => isDirty(), refresh }));
  const editorForm = entityForm({
    name: isNew ? null : name,
    renamable: true,
    namePlaceholder: "e.g. github",
    isChanged: () => readBody() !== savedBody || tagList.isChanged() || installedFrom?.isChanged?.() || (!isNew && current !== name),
    header: { badge: headerStatus.node, tags: tagList.node, status: sourceLine },
    menuItems: isNew ? [] : [{
      label: "Move values to Secrets…",
      onSelect() {
        secretDetails.open = true;
        secretDetails.scrollIntoView?.({ block: "nearest" });
      },
    }],
    lead: [flash ? notice(flash, { tone: "info" }) : null],
    notice: context.notice,
    sections: [
      controls.groups,
      tools.node,
      check.node,
      secretDetails,
      installedFromSlot,
      isNew ? null : usageSection(config, "mcps", name, { singular: "server" }),
    ],
    back: "#/mcps",
    refresh,
    remove: () => api.deleteMcp(current),
    save,
  });
  isDirty = editorForm.isDirty;
  return { body: editorForm.form, isDirty: editorForm.isDirty, hideHead: editorForm.hideHead };
}

/** Render the MCP collection and selected editor. */
export async function renderMcps(main, context) {
  const { config } = context;
  beginPage(Object.keys(config.mcps || {}));
  loadStatus();
  const tags = await loadTagsByName("mcp");
  if (!main.isConnected) return;
  const draftsSlot = createMcpDraftsSlot({ initialSources: [], refresh: context.refresh, main });
  let sourcesLoaded = false;
  let sourcesData = null;
  const sourcesPromise = loadSourcesData().then((data) => {
    sourcesLoaded = true;
    sourcesData = data;
    if (!main.isConnected || !data) return data;
    draftsSlot.setSources(data.sources);
    return data;
  });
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
      dot: compactStatusDot(name),
      aside: compactStatusAside(name),
      tooltipExtra: sourcesPromise.then((data) => sourceTooltip(data?.lookup("mcps", name))),
    }),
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
