export const NEW_CONNECTION = "new";

export function cliConnection(catalog, provider, kind) {
  const key = String(provider || "").trim().toLowerCase();
  return kind === "subscription" && Object.hasOwn(catalog, key) ? catalog[key] : null;
}

function routesUsingConnection(config, connId) {
  return Object.entries(config.aliases || {})
    .filter(([, route]) => route && route.connection === connId)
    .map(([name]) => name)
    .sort();
}

export function normalizeConnections(config, connResponse) {
  if (connResponse && Array.isArray(connResponse.connections)) {
    return connResponse.connections.map((conn) => ({ ...conn, routes: routesUsingConnection(config, conn.id) }));
  }
  return Object.entries(config.connections || {})
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([id, conn]) => ({
      id,
      ...conn,
      routes: routesUsingConnection(config, id),
    }));
}

