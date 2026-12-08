import { PROVIDER_NAME_TABLE, canonicalProviderId, providerName } from "../../components/provider-names.js";
import { connectionAttention, connectionAuthBadge, connectionProviderId, CONNECTION_AUTH_LABELS, isExpiredByTimestamp } from "../../components/provider-connections.js";

const CLI_PROVIDERS = new Set(["claude", "codex", "antigravity", "cursor", "grok"]);
const SHARED_DRIVER_BINARIES = {
  agent: "cursor",
  "cursor-agent": "cursor",
  agy: "antigravity",
  grok: "grok",
  "grok-build": "grok",
};
const DRIVER_IDS = { claude: "claude.agent-sdk", codex: "codex.app-server", acp: "cli.acp" };
const DRIVER_PROVIDERS = { "claude.agent-sdk": "claude", "codex.app-server": "codex", openai: "openai_compat" };
const HTTP_PROVIDERS = new Set(["openai", "openai_compat"]);
const GENERIC_DRIVERS = new Set(["cli.acp", "cli.print"]);

export const PROVIDER_GROUPS = [
  { key: "attention", label: "Needs attention" },
  { key: "ready", label: "Ready" },
  { key: "empty", label: "Not set up" },
];

export function declarationProviderId(row, connectionIds) {
  let identity = row.identity;
  if (!identity && row.document) {
    try { identity = JSON.parse(row.document)?.identity; } catch { /* Invalid documents still have a catalog row. */ }
  }
  const ids = [row.profile_id, identity?.profile_id, row.id, identity?.id,
    ...(row.aliases || []), ...(identity?.aliases || [])].filter(Boolean).map(canonicalProviderId);
  return ids.find((id) => Object.hasOwn(PROVIDER_NAME_TABLE, id))
    || ids.find((id) => connectionIds.has(id)) || ids[0];
}

function sharedDriverOwner(install) {
  if (install?.provider) return canonicalProviderId(install.provider);
  const binary = install?.cli_binary?.split(/[\\/]/).at(-1)?.toLowerCase().replace(/\.exe$/, "");
  return SHARED_DRIVER_BINARIES[binary];
}

export function providerEntries(connections, config, declarationsByProvider, machine, tools, setSecretNames) {
  const entries = new Map();
  function entryFor(id) {
    if (!entries.has(id)) {
      const displayName = declarationsByProvider.get(id)?.display_name;
      entries.set(id, { id, displayName, ...providerName(id, { displayName }), connections: [], drivers: new Map(), tools: [] });
    }
    return entries.get(id);
  }
  for (const id of Object.keys(PROVIDER_NAME_TABLE)) entryFor(id);
  for (const id of declarationsByProvider.keys()) entryFor(id);
  const byDriver = new Map();
  for (const conn of connections) {
    const id = connectionProviderId(conn, config);
    const kind = conn.kind || conn.auth?.kind;
    const projected = { ...conn, provider: conn.provider || id, kind };
    const badge = isExpiredByTimestamp(conn.state) ? { tone: "negative", label: "expired" } : connectionAuthBadge(projected, setSecretNames);
    const attention = connectionAttention(projected, setSecretNames);
    const secret = conn.auth?.secret || conn.secret || "";
    const env = (secret.startsWith("env:") ? secret.slice(4) : null) || conn.auth?.env || conn.env;
    const keySource = secret && !secret.startsWith("env:") ? secret.replace(/^secret:/, "") : env ? `env: ${env}` : "";
    const view = {
      ...projected, providerId: id, badge, attention, authLabel: CONNECTION_AUTH_LABELS[kind] || kind,
      keySource: kind === "api_key" ? keySource : "",
    };
    entryFor(id).connections.push(view);
    const driver = DRIVER_IDS[conn.driver] || conn.driver;
    if (driver) {
      if (!byDriver.has(driver)) byDriver.set(driver, []);
      byDriver.get(driver).push(view);
    }
  }
  for (const tool of tools) {
    const owner = canonicalProviderId(tool.provider || tool.profile);
    if (owner) entryFor(owner).tools.push(tool);
  }

  const catalogDrivers = config.catalog?.drivers || {};
  const driverIds = new Set([...Object.keys(catalogDrivers), ...Object.keys(machine?.drivers || {}), ...byDriver.keys()]);
  for (const driver of driverIds) {
    const spec = catalogDrivers[driver];
    const install = machine?.drivers?.[driver] || (driver === "cli.acp" ? machine?.drivers?.["cli.print"] : null);
    const attached = byDriver.get(driver) || [];
    const local = attached.filter((conn) => !conn.on?.startsWith("child:"));
    if (!local.length && !spec && !install) continue;
    const ids = new Set(local.map((conn) => conn.providerId));
    const shared = GENERIC_DRIVERS.has(driver);
    const owner = shared ? sharedDriverOwner(install) : null;
    if (owner) ids.add(owner);
    if (!shared) {
      const defaultId = canonicalProviderId(DRIVER_PROVIDERS[driver] || spec?.provider || driver.split(".")[0]);
      if (entries.has(defaultId) || spec) ids.add(defaultId);
    }
    for (const id of ids) {
      if (HTTP_PROVIDERS.has(id)) continue;
      const connectionIds = new Set(attached.filter((conn) => conn.providerId === id).map((conn) => conn.id));
      const routes = Object.entries(config.aliases || {}).filter(([, route]) => connectionIds.has(route?.connection));
      const version = local.find((conn) => conn.providerId === id && conn.state?.cli_version)?.state.cli_version;
      entryFor(id).drivers.set(driver, {
        install: !shared || owner === id ? install : null,
        version, places: Object.keys(spec?.places || {}).sort(), routes,
      });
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

export function providerTone(entry) {
  const tones = entry.connections.map((conn) => conn.badge.tone);
  return ["negative", "warning"].find((tone) => tones.includes(tone))
    || (tones.length && tones.every((tone) => tone === "positive") ? "positive" : "");
}

export function providerProgram(entry) {
  if (HTTP_PROVIDERS.has(entry.id)) return "Calls the HTTP API directly.";
  if (CLI_PROVIDERS.has(entry.id) || entry.drivers.size || entry.tools.length
    || entry.connections.some((conn) => conn.driver === "acp")) {
    return `Runs turns through the ${entry.product} CLI.`;
  }
  return null;
}
