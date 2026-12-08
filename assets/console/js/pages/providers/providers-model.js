import { PROVIDER_NAME_TABLE, canonicalProviderId, providerName } from "../../components/provider-names.js";
import { connectionAttention, connectionAuthBadge, CONNECTION_AUTH_LABELS, isExpiredByTimestamp } from "../../components/provider-connections.js";

const CLI_COMMANDS = { claude: "claude", codex: "codex", antigravity: "agy", cursor: "agent", grok: "grok" };
const DRIVER_IDS = { claude: "claude.agent-sdk", codex: "codex.app-server", acp: "cli.acp" };
const DRIVER_PROVIDERS = { "claude.agent-sdk": "claude", "codex.app-server": "codex", openai: "openai_compat" };
const HTTP_PROVIDERS = new Set(["openai", "openai_compat"]);
const GENERIC_DRIVERS = new Set(["cli.acp", "cli.print"]);

export const PROVIDER_GROUPS = [
  { key: "attention", label: "Needs attention", tone: "negative" },
  { key: "ready", label: "Ready", tone: "positive" },
  { key: "empty", label: "Not set up", tone: "" },
];

export function connectionProvider(conn) {
  return canonicalProviderId(conn.provider || conn.driver || "claude");
}

export function declarationFor(catalog, id) {
  const matches = (item) => canonicalProviderId(item.id) === id;
  return catalog?.declarations?.find(matches) || catalog?.bundled?.find(matches);
}

export function providerEntries(connections, config, catalog, machine, tools, setSecretNames) {
  const entries = new Map();
  function entryFor(id) {
    if (!entries.has(id)) {
      const displayName = declarationFor(catalog, id)?.display_name;
      entries.set(id, { id, displayName, ...providerName(id, { displayName }), connections: [], drivers: new Map(), tools: [] });
    }
    return entries.get(id);
  }
  for (const id of Object.keys(PROVIDER_NAME_TABLE)) entryFor(id);
  for (const item of [...(catalog?.declarations || []), ...(catalog?.bundled || [])]) entryFor(canonicalProviderId(item.id));
  const byDriver = new Map();
  for (const conn of connections) {
    const id = connectionProvider(conn);
    const kind = conn.kind || conn.auth?.kind;
    const projected = { ...conn, provider: conn.provider || id, kind };
    const badge = isExpiredByTimestamp(conn.state) ? { tone: "negative", label: "expired" } : connectionAuthBadge(projected, setSecretNames);
    const attention = connectionAttention(projected, setSecretNames);
    const view = {
      ...projected, providerId: id, badge, attention, authLabel: CONNECTION_AUTH_LABELS[kind] || kind,
      keySource: kind === "api_key" ? (conn.secret || conn.auth?.secret || conn.env || conn.auth?.env || "").replace(/^env:/, "") : "",
    };
    entryFor(id).connections.push(view);
    const driver = DRIVER_IDS[conn.driver] || conn.driver;
    if (driver) {
      if (!byDriver.has(driver)) byDriver.set(driver, []);
      byDriver.get(driver).push(view);
    }
  }
  for (const tool of tools) entryFor(canonicalProviderId(tool.provider)).tools.push(tool);

  const catalogDrivers = config.catalog?.drivers || {};
  const driverIds = new Set([...Object.keys(catalogDrivers), ...Object.keys(machine?.drivers || {}), ...byDriver.keys()]);
  for (const driver of driverIds) {
    const spec = catalogDrivers[driver];
    const install = machine?.drivers?.[driver] || (driver === "cli.acp" ? machine?.drivers?.["cli.print"] : null);
    const attached = byDriver.get(driver) || [];
    const local = attached.filter((conn) => !conn.on?.startsWith("child:"));
    if (!local.length && !spec && !install) continue;
    const ids = new Set(local.map((conn) => conn.providerId));
    if (!GENERIC_DRIVERS.has(driver)) {
      const defaultId = canonicalProviderId(DRIVER_PROVIDERS[driver] || spec?.provider || driver.split(".")[0]);
      if (entries.has(defaultId) || spec) ids.add(defaultId);
    }
    for (const id of ids) {
      if (HTTP_PROVIDERS.has(id)) continue;
      const connectionIds = new Set(attached.filter((conn) => conn.providerId === id).map((conn) => conn.id));
      const routes = Object.entries(config.aliases || {}).filter(([, route]) => connectionIds.has(route?.connection));
      const version = local.find((conn) => conn.providerId === id && conn.state?.cli_version)?.state.cli_version;
      entryFor(id).drivers.set(driver, { install, version, places: Object.keys(spec?.places || {}).sort(), routes });
    }
  }
  for (const entry of entries.values()) {
    entry.connections.sort((a, b) =>
      Number(b.attention.needsAttention) - Number(a.attention.needsAttention) || a.id.localeCompare(b.id));
  }
  return entries;
}

export function driverProvider(id, config, entries) {
  const provider = DRIVER_PROVIDERS[id] || (!GENERIC_DRIVERS.has(id) && config.catalog?.drivers?.[id]?.provider);
  if (provider) return canonicalProviderId(provider);
  return [...entries.values()].find((entry) =>
    entry.drivers.has(id) || entry.connections.some((conn) => (DRIVER_IDS[conn.driver] || conn.driver) === id))?.id;
}

export function providerGroup(entry) {
  if (!entry.connections.length) return "empty";
  return entry.connections.some((conn) => conn.attention.needsAttention) ? "attention" : "ready";
}

export function providerProgram(entry) {
  if (HTTP_PROVIDERS.has(entry.id) || (!entry.drivers.size && entry.connections.some((conn) => conn.driver === "openai"))) {
    return "Calls the HTTP API directly";
  }
  const command = CLI_COMMANDS[entry.id] || entry.tools[0]?.profile || [...entry.drivers.keys()][0];
  return command ? `Runs turns with ${command}` : null;
}
