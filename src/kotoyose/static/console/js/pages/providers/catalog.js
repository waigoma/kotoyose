import { api } from "../../api.js";
import { dot, el } from "../../dom.js";
import { sanctionOf } from "../../format.js";
import { openPeek } from "../../peek.js";
import { KNOWN_PROVIDERS, childConnectionBadge, providerPanelHead, cliVersionLabel, statusChip } from "../../provider-ui.js";
import { connectionHash, CONNECTION_KIND_LABELS, providerHash, NEW_CONNECTION, loadDriversOpen, chevronIcon, saveDriversOpen, saveCollapsedProviders, providersHash, ENDPOINT_ONLY_PROVIDERS, connectionAuthBadge, isExpiredByTimestamp, connectionAttention } from './helpers.js';

function connectionRow(conn, selected, filterState) {
  return el("a", {
    class: "connection-row",
    href: connectionHash(conn.id, filterState),
    "aria-current": selected ? "true" : null,
  },
  el("span", { class: "connection-kind small muted" }, CONNECTION_KIND_LABELS[conn.kind] || conn.kind),
  el("span", { class: "connection-name" }, conn.id),
  statusChip(conn.badge),
  el("span", { class: "connection-chevron", "aria-hidden": "true" }, "›"));
}

function driverInstall(machine, driver) {
  return machine?.drivers?.[driver === "cli.acp" ? "cli.print" : driver] || null;
}

function driverChip(driver, catalogEntry, install, routes, machineOk, selected, filterState) {
  // Level-2 list item: status, driver id, the places it can run, and how many routes use it.
  const places = catalogEntry?.places ? Object.keys(catalogEntry.places).sort() : [];
  const routeLabel = `${routes.length} ${routes.length === 1 ? "route" : "routes"}`;
  return el("li", {},
    el("a", {
      class: "driver-chip driver-item",
      href: providerHash(driver, filterState),
      "aria-current": selected ? "true" : null,
      "aria-label": [driver, places.join(", "), routeLabel].filter(Boolean).join(", "),
    },
    driverStatusDot(install, routes, machineOk),
    el("span", { class: "driver-item-name mono" }, driver),
    el("span", { class: "driver-item-places" },
      places.map((place) => el("span", { class: "place-tag" }, place))),
    el("span", { class: "driver-item-routes mono" }, routeLabel)));
}


function managedToolRow(tool, cliVersion) {
  const label = (value) => cliVersionLabel(value.binary_version)
    || cliVersionLabel(cliVersion)
    || (value.installed ? cliVersionLabel(value.version) : null)
    || `${value.profile} ${value.version}`;
  const status = el("span", { class: "small mono muted", role: "status" }, label(tool));
  const error = el("span", { class: "error small", role: "alert" });
  const button = el("button", {
    class: "btn btn-sm", type: "button", hidden: tool.installed,
  }, "Install");
  button.addEventListener("click", async () => {
    button.disabled = true;
    error.textContent = "";
    status.textContent = `Installing v${tool.version}…`;
    try {
      const result = { ...tool, ...await api.installTool(tool.profile) };
      status.replaceChildren(label(result));
      button.hidden = result.installed;
    } catch (failure) {
      status.replaceChildren(label(tool));
      error.textContent = failure.message;
    } finally {
      button.disabled = false;
    }
  });
  return el("div", { class: "chips" }, status, button, error);
}

export function providerSection(entry, config, machine, machineOk, {
  selectedConnId,
  selectedDriver,
  filterState,
  collapsedProviders,
  reorder,
}) {
  const { id, connections, drivers, tools } = entry;
  const bodyId = `family-body-${id}`;
  const isCollapsed = collapsedProviders.get(id) ?? (connections.length === 0);
  const connLabel = `${connections.length} ${connections.length === 1 ? "connection" : "connections"}`;
  const visibleConnections = filterState.attention
    ? connections.filter((conn) => conn.attention.needsAttention)
    : connections;
  const status = ["negative", "warning", "", "positive"].find((tone) =>
    connections.some((conn) => (conn.attention.severity || conn.badge.tone) === tone));
  const signedOut = connections.some((conn) => ["logged_out", "login_required", "expired"].includes(conn.state?.auth));
  const childBadge = connections.length === 1 && childConnectionBadge(connections[0].state);
  const statusLabel = childBadge?.label || (signedOut ? "Logged out"
    : { negative: "Needs attention", warning: "Needs attention", positive: "OK" }[status] || "Unknown");
  const cliVersion = connections.find((conn) => conn.state?.cli_version)?.state.cli_version
    || [...drivers.keys()].filter((driver) => driver !== "cli.print")
      .map((driver) => machine?.drivers?.[driver]?.cli_version).find(Boolean);
  const addHref = connectionHash(NEW_CONNECTION, { ...filterState, provider: id });

  // Level 1: connections, then the add row as the last connection-shaped row.
  const connectionList = el("div", { class: "family-connections" },
    visibleConnections.map((conn) => connectionRow(conn, conn.id === selectedConnId, filterState)),
    el("a", { class: "provider-add", href: addHref },
      el("span", { class: "provider-add-mark", "aria-hidden": "true" }, "+"),
      el("span", { class: "provider-add-label" }, "New connection")));
  const body = el("div", { class: "family-body", id: bodyId, hidden: isCollapsed }, connectionList);
  if (drivers.size) {
    // Level 1 disclosure whose content is a level-2 list.
    const driversOpen = loadDriversOpen();
    const details = el("details", { class: "family-drivers", open: driversOpen.has(id) },
      el("summary", { class: "family-drivers-summary" },
        el("span", { class: "family-drivers-chevron", "aria-hidden": "true" }, chevronIcon()),
        "Drivers",
        el("span", { class: "family-drivers-count mono" }, String(drivers.size))),
      el("ul", { class: "driver-list family-drivers-chips" },
        [...drivers].map(([driver, routes]) => driverChip(
          driver,
          config.catalog?.drivers?.[driver],
          driverInstall(machine, driver),
          routes,
          machineOk,
          driver === selectedDriver,
          filterState,
        ))));
    details.addEventListener("toggle", () => {
      const current = loadDriversOpen();
      if (details.open) current.add(id); else current.delete(id);
      saveDriversOpen(current);
    });
    body.append(details);
  }

  const handle = el("button", {
    class: "provider-handle", type: "button",
    "aria-keyshortcuts": "ArrowUp ArrowDown",
    title: "Drag or use ↑ and ↓ to reorder",
  }, "⠿");
  const { head, label, toggle } = providerPanelHead(id, connLabel, {
    toggleProps: { "aria-expanded": String(!isCollapsed), "aria-controls": bodyId },
    chevron: el("span", { class: "family-chevron", "aria-hidden": "true" }, chevronIcon()),
    statusTone: status,
    statusLabel,
    before: handle,
    after: tools.length ? tools.map((tool) => managedToolRow(tool, cliVersion)) : cliVersionLabel(cliVersion),
  });
  handle.setAttribute("aria-label", `Reorder ${label}`);
  const section = el("section", {
    class: `family-section${isCollapsed ? " is-collapsed" : ""}`,
    "aria-label": label,
    "data-provider": id,
  }, head, body);

  toggle.addEventListener("click", () => {
    body.hidden = !body.hidden;
    collapsedProviders.set(id, body.hidden);
    saveCollapsedProviders(collapsedProviders);
    toggle.setAttribute("aria-expanded", String(!body.hidden));
    section.classList.toggle("is-collapsed", body.hidden);
  });
  reorder(id, section, handle);
  return section;
}

export function providersToolbar(totalAttention, filterState) {
  const attentionBtn = el("button", {
    type: "button",
    class: `btn btn-sm providers-attention-toggle${filterState.attention ? " is-active" : ""}`,
    "aria-pressed": filterState.attention ? "true" : "false",
  },
  totalAttention > 0 ? dot("warning") : null,
  "Needs attention",
  totalAttention > 0 ? el("span", { class: "seg-count mono" }, String(totalAttention)) : null);

  attentionBtn.addEventListener("click", () => {
    location.hash = providersHash({ family: filterState.family, attention: !filterState.attention });
  });

  return el("div", { class: "providers-toolbar" }, attentionBtn);
}

export function collectDrivers(config, machine) {
  const names = new Set([
    ...Object.keys((config.catalog && config.catalog.drivers) || {}),
    ...Object.keys((machine && machine.drivers) || {}),
  ]);
  for (const route of Object.values(config.routes || {})) {
    if (route && route.driver) names.add(route.driver);
  }
  return [...names].sort();
}

function routesForDriver(config, driver) {
  const sanctions = config.route_sanctions || {};
  return Object.entries(config.routes || {})
    .filter(([, route]) => route && route.driver === driver)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, route]) => ({
      name,
      route,
      sanction: sanctions[name] || null,
    }));
}

function driverPlacesLabel(catalogEntry) {
  if (!catalogEntry || !catalogEntry.places) return "—";
  const places = Object.keys(catalogEntry.places).sort();
  return places.length ? places.join(", ") : "—";
}

function driverStatusDot(install, routes, machineOk) {
  if (routes.some((r) => r.sanction && r.sanction.sanction === "needs_ack")) {
    return dot("ring-warning");
  }
  if (install && install.cli_binary) {
    return dot("positive");
  }
  if (machineOk && routes.length > 0) {
    return dot("positive");
  }
  return dot("");
}

function renderRoutesSection(routes, filterState = {}) {
  return el("div", { class: "sub-section" },
    el("div", { class: "sub-head" },
      el("h3", { class: "sub-title" }, "Routes using this driver"),
      el("span", { class: "mono small muted" }, String(routes.length))),
    routes.length === 0
      ? el("p", { class: "hint" }, "No routes reference this driver yet.")
      : el("div", { class: "driver-list" }, routes.map(({ name, route, sanction }) => {
        const status = sanctionOf(sanction && sanction.sanction);
        return el("div", { class: "sub-card" },
          el("div", { class: "sub-card-head" },
            el("a", { class: "mono", href: `#/routes/${encodeURIComponent(name)}` }, name),
            el("span", { class: "row-status small" }, dot(status.tone), status.label)),
          el("dl", { class: "kv" },
            el("dt", {}, "Model"),
            el("dd", { class: "mono" }, route.model || "—"),
            el("dt", {}, "Connection"),
            el("dd", { class: "mono" }, route.connection
              ? el("a", { href: connectionHash(route.connection, filterState) }, route.connection)
              : "—")),
          sanction && sanction.ack_stale
            ? el("p", { class: "error" }, "Acknowledgement is out of date after route or connection edits.")
            : null);
      })));
}

export function openDriverPeek(drivers, selected, config, machine, machineError, filterState = {}) {
  if (selected === null) return;
  const backHash = providersHash(filterState);
  const onClose = () => { location.hash = backHash; };
  if (!drivers.includes(selected)) {
    openPeek({
      titleMono: true,
      title: selected,
      subtitle: "Not found",
      body: el("div", { class: "stack" },
        el("p", { class: "error", role: "alert" }, `Driver "${selected}" was not found.`),
        el("a", { href: backHash }, "Back to providers")),
      onClose,
    });
    return;
  }
  const catalogEntry = ((config.catalog && config.catalog.drivers) || {})[selected];
  const install = driverInstall(machine, selected);
  const routes = routesForDriver(config, selected);
  const subtitleParts = [];
  if (catalogEntry && catalogEntry.provider) subtitleParts.push(`provider: ${catalogEntry.provider}`);
  const places = driverPlacesLabel(catalogEntry);
  if (places !== "—") subtitleParts.push(`places: ${places}`);

  openPeek({
    titleMono: true,
    title: selected,
    subtitle: subtitleParts.join(" · ") || "Driver",
    body: [
      renderInstallSection(install, machine, machineError),
      renderRoutesSection(routes, filterState),
    ],
    onClose,
  });
}

export function groupByProvider(connections, drivers, tools, config, setSecretNames) {
  const entries = new Map();
  function entryFor(id) {
    if (!entries.has(id)) entries.set(id, { id, connections: [], drivers: new Map(), tools: [] });
    return entries.get(id);
  }
  for (const id of KNOWN_PROVIDERS) {
    if (!ENDPOINT_ONLY_PROVIDERS.has(id)) entryFor(id);
  }
  for (const conn of connections) {
    const badge = connectionAuthBadge(conn, setSecretNames);
    if (isExpiredByTimestamp(conn.state)) {
      badge.tone = "negative";
      badge.label = "expired";
    }
    entryFor(conn.provider).connections.push({
      ...conn, badge, attention: connectionAttention(conn, setSecretNames),
    });
  }
  for (const tool of tools) entryFor(tool.provider).tools.push(tool);
  for (const driver of drivers) {
    const routes = routesForDriver(config, driver);
    if (driver === "cli.print" || driver === "cli.acp") {
      const providersByConnection = new Map(connections.map((conn) => [conn.id, conn.provider]));
      for (const route of routes) {
        const entry = entries.get(providersByConnection.get(route.route.connection));
        if (!entry) continue;
        if (!entry.drivers.has(driver)) entry.drivers.set(driver, []);
        entry.drivers.get(driver).push(route);
      }
      continue;
    }
    const provider = config.catalog?.drivers?.[driver]?.provider;
    const entry = provider ? entryFor(provider) : entries.get(driver.split(".")[0]);
    entry?.drivers.set(driver, routes);
  }
  for (const entry of entries.values()) {
    entry.connections.sort((a, b) =>
      Number(b.attention.needsAttention) - Number(a.attention.needsAttention)
      || String(a.id).localeCompare(String(b.id)));
  }
  return entries;
}
