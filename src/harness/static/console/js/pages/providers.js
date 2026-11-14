// Providers: read-only view of drivers declared in machine settings joined with configured routes and sanctions.

import { api } from "../api.js";
import { dot, el, errorLine } from "../dom.js";
import { bytesLabel, sanctionOf } from "../format.js";

export function providerHash(driver) {
  return `#/providers/${encodeURIComponent(driver)}`;
}

function collectDrivers(config, machine) {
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
  if (install && (install.cli_binary || Object.keys(install.credentials || {}).length > 0)) {
    return dot("positive");
  }
  if (machineOk && routes.length > 0) {
    return dot("positive");
  }
  return dot("");
}

function driverSummarySub(catalogEntry, install, machine) {
  const parts = [];
  if (catalogEntry && catalogEntry.provider) parts.push(catalogEntry.provider);
  if (install) {
    if (install.cli_version) parts.push(install.cli_version);
    else if (install.cli_binary) parts.push(install.cli_binary);
    else parts.push("SDK / no CLI binary");
  } else if (machine && machine.enabled) {
    parts.push("Not declared in machine settings");
  } else {
    parts.push(driverPlacesLabel(catalogEntry));
  }
  return parts.join(" · ");
}

function providerRow(driver, catalogEntry, install, routes, machine, machineOk, selected) {
  const credEntries = Object.entries((install && install.credentials) || {});
  const cellKeys = Object.keys((install && install.cells) || {});
  const chips = [
    ...credEntries.map(([name, cred]) => el("span", { class: "chip" }, `${name} (${cred.mode})`)),
    ...cellKeys.map((cell) => el("span", { class: "chip" }, `cell:${cell}`)),
  ];
  const routeLabel = `${routes.length} ${routes.length === 1 ? "route" : "routes"}`;
  return el("a", {
    class: "row route-row",
    href: providerHash(driver),
    "aria-current": selected ? "true" : null,
  },
  el("div", { class: "row-main" },
    el("span", { class: "row-title mono" }, driver),
    el("span", { class: "row-sub" }, driverSummarySub(catalogEntry, install, machine)),
    chips.length ? el("div", { class: "chips chips-top" }, chips) : null),
  el("span", { class: "row-status mono small" }, driverStatusDot(install, routes, machineOk), routeLabel));
}

function listCard(drivers, config, machine, machineOk, selected) {
  const catalogDrivers = (config.catalog && config.catalog.drivers) || {};
  const machineDrivers = (machine && machine.drivers) || {};
  return el("section", { class: "card", "aria-label": "Driver list" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Drivers"),
      el("span", { class: "mono small muted" }, String(drivers.length))),
    drivers.length === 0
      ? el("p", { class: "card-body muted" }, "No drivers registered.")
      : el("div", { class: "rows" }, drivers.map((driver) => providerRow(
        driver,
        catalogDrivers[driver],
        machineDrivers[driver],
        routesForDriver(config, driver),
        machine,
        machineOk,
        driver === selected,
      ))));
}

function renderCellsDetail(cells) {
  const entries = Object.entries(cells || {});
  if (entries.length === 0) {
    return el("span", { class: "muted" }, "None");
  }
  return el("div", { class: "driver-list" }, entries.map(([cellName, cell]) => {
    const egress = cell.codex_egress_limits;
    const rows = [
      el("dt", {}, "Rootfs"),
      el("dd", { class: "mono" }, cell.rootfs || "—"),
      el("dt", {}, "Digest prefix"),
      el("dd", { class: "mono" }, cell.rootfs_digest_prefix || "—"),
    ];
    if (egress) {
      rows.push(
        el("dt", {}, "Egress limits"),
        el("dd", { class: "mono small" },
          `total ${bytesLabel(egress.total_bytes)} · conns ${egress.total_connections} · req ${bytesLabel(egress.request_bytes)} · resp ${bytesLabel(egress.response_bytes)}`),
      );
    }
    return el("div", { class: "sub-card" },
      el("div", { class: "sub-card-head" },
        el("span", { class: "mono small" }, cellName)),
      el("dl", { class: "kv" }, rows));
  }));
}

function renderCredentialsDetail(credentials) {
  const entries = Object.entries(credentials || {});
  if (entries.length === 0) {
    return el("span", { class: "muted" }, "None declared");
  }
  return el("div", { class: "driver-list" }, entries.map(([name, cred]) => {
    const meta = [cred.mode];
    if (cred.auth_file) meta.push(`auth_file: ${cred.auth_file}`);
    return el("div", { class: "sub-card" },
      el("span", { class: "mono small" }, name),
      el("span", { class: "small secondary mono" }, meta.join(" · ")));
  }));
}

function renderInstallSection(install, machine, machineError) {
  if (machineError) {
    return el("div", { class: "sub-section" },
      el("h3", { class: "sub-title" }, "Machine installation"),
      errorLine(`Machine details unavailable: ${machineError.message}`));
  }
  if (!machine || !machine.enabled) {
    return el("div", { class: "sub-section" },
      el("h3", { class: "sub-title" }, "Machine installation"),
      el("p", { class: "hint" }, "Native execution settings (HARNESS_EXECUTION_CONFIG) are not active on this server."));
  }
  if (!install) {
    return el("div", { class: "sub-section" },
      el("h3", { class: "sub-title" }, "Machine installation"),
      el("p", { class: "hint" }, "This driver is not declared in NativeExecutionConfig.drivers."));
  }
  const versionText = install.cli_version
    ? install.cli_version
    : (install.cli_version_note || "—");
  return el("div", { class: "sub-section" },
    el("h3", { class: "sub-title" }, "Machine installation"),
    el("dl", { class: "kv" },
      el("dt", {}, "CLI binary"),
      el("dd", { class: "mono" }, install.cli_binary || "None"),
      el("dt", {}, "CLI version"),
      el("dd", { class: install.cli_version ? "mono" : "muted" }, versionText),
      el("dt", {}, "Credentials"),
      el("dd", {}, renderCredentialsDetail(install.credentials)),
      el("dt", {}, "Rootfs cells"),
      el("dd", {}, renderCellsDetail(install.cells))));
}

function renderRoutesSection(routes) {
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
            el("dt", {}, "Credential"),
            el("dd", { class: "mono" }, route.credential || "—"),
            route.endpoint ? el("dt", {}, "Endpoint") : null,
            route.endpoint ? el("dd", { class: "mono" }, route.endpoint) : null,
            route.pool ? el("dt", {}, "Pool") : null,
            route.pool ? el("dd", { class: "mono" }, route.pool) : null),
          sanction && sanction.ack_stale
            ? el("p", { class: "error" }, "Acknowledgement is out of date after route edits.")
            : null);
      })));
}

function detailCard(drivers, selected, config, machine, machineError) {
  const panel = (...children) => el("aside", { class: "card", "aria-label": "Provider detail" }, ...children);
  if (selected === null) {
    return panel(el("div", { class: "card-body muted" },
      "Select a driver to inspect its installation, credentials, rootfs cells, and routes."));
  }
  if (!drivers.includes(selected)) {
    return panel(el("div", { class: "card-body stack" },
      el("p", { class: "error", role: "alert" }, `Driver "${selected}" was not found.`),
      el("a", { href: "#/providers" }, "Back to providers")));
  }
  const catalogEntry = ((config.catalog && config.catalog.drivers) || {})[selected];
  const install = ((machine && machine.drivers) || {})[selected] || null;
  const routes = routesForDriver(config, selected);
  const subtitleParts = [];
  if (catalogEntry && catalogEntry.provider) subtitleParts.push(`provider: ${catalogEntry.provider}`);
  const places = driverPlacesLabel(catalogEntry);
  if (places !== "—") subtitleParts.push(`places: ${places}`);

  return panel(
    el("div", { class: "card-head" },
      el("div", { class: "title-stack" },
        el("h2", { class: "card-title mono" }, selected),
        el("span", { class: "small muted" }, subtitleParts.join(" · ") || "Driver"))),
    el("div", { class: "card-body detail-body" },
      renderInstallSection(install, machine, machineError),
      renderRoutesSection(routes)));
}

export async function renderProviders(main, { config, rest }) {
  const selected = rest[0] || null;
  let machine = null;
  let machineError = null;
  try {
    machine = await api.machine();
  } catch (error) {
    machineError = error;
  }
  if (!main.isConnected) return;

  const drivers = collectDrivers(config, machine);
  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Providers"),
        el("p", { class: "page-sub" },
          "Read-only view of drivers installed on this machine, credentials, rootfs cells, and configured routes."))),
    el("div", { class: "split" },
      listCard(drivers, config, machine, !machineError, selected),
      detailCard(drivers, selected, config, machine, machineError)),
  );
}
