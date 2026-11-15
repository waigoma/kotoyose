// Machine: read-only snapshot of host execution settings (drivers, cells, clients, rooms capacity, plugins, policy).

import { api } from "../api.js";
import { dot, el, errorLine } from "../dom.js";
import { bytesLabel, count } from "../format.js";

function statCard(label, value, sub) {
  return el("section", { class: "card stat-card" },
    el("span", { class: "stat-label" }, label),
    el("span", { class: "stat-value" }, value),
    sub ? el("span", { class: "stat-sub" }, sub) : null);
}

function summaryGrid(machine) {
  const container = machine.agent_container;
  const sanctionText = machine.sanction_enforcement || "off";
  const legacyText = machine.legacy_bearer ? "On" : "Off";
  const roomsText = container ? `${count(container.max_containers)} max` : "Off";
  const roomsSub = container
    ? `${bytesLabel(container.workspace_memory_bytes)} · ${container.cpus} CPUs · ${count(container.pids_limit)} PIDs`
    : "No agent_container configured";
  return el("div", { class: "stat-grid" },
    statCard("Execution config", machine.enabled ? "Active" : "Legacy mode",
      machine.native_worker ? `worker: ${machine.native_worker}` : "No native worker"),
    statCard("Sanction enforcement", sanctionText,
      sanctionText === "all" ? "Blocks agent & chat" : sanctionText === "agent" ? "Blocks agent only" : "Warn only"),
    statCard("Legacy bearer", legacyText, "File setting (legacy_bearer)"),
    statCard("Rooms capacity", roomsText, roomsSub));
}

function roomsCard(machine) {
  const c = machine.agent_container;
  return el("section", { class: "card", "aria-label": "Rooms capacity" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Agent rooms capacity"),
      el("span", { class: "mono small muted" }, c ? `${count(c.max_containers)} containers` : "Disabled")),
    el("div", { class: "card-body" },
      !c
        ? el("p", { class: "muted" }, "Agent container rooms are not configured on this machine.")
        : el("dl", { class: "kv" },
          el("dt", {}, "Max containers"),
          el("dd", { class: "mono" }, count(c.max_containers)),
          el("dt", {}, "Workspace memory"),
          el("dd", { class: "mono" }, bytesLabel(c.workspace_memory_bytes)),
          el("dt", {}, "CPUs"),
          el("dd", { class: "mono" }, String(c.cpus)),
          el("dt", {}, "PIDs limit"),
          el("dd", { class: "mono" }, count(c.pids_limit)),
          el("dt", {}, "Min free disk"),
          el("dd", { class: "mono" }, bytesLabel(c.min_free_disk_bytes)),
          el("dt", {}, "Agent root"),
          el("dd", { class: "mono" }, c.agent_root),
          el("dt", {}, "Home root"),
          el("dd", { class: "mono" }, c.home_root),
          el("dt", {}, "Socket root"),
          el("dd", { class: "mono" }, c.egress_socket_root))));
}

function driversCard(machine) {
  const entries = Object.entries(machine.drivers || {}).sort(([a], [b]) => a.localeCompare(b));
  return el("section", { class: "card", "aria-label": "Machine drivers" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Drivers and rootfs cells"),
      el("span", { class: "mono small muted" }, String(entries.length))),
    el("div", { class: "card-body" },
      entries.length === 0
        ? el("p", { class: "muted" }, "No drivers declared in machine settings.")
        : el("div", { class: "driver-list" }, entries.map(([name, install]) => {
          const cellEntries = Object.entries(install.cells || {});
          const versionText = install.cli_version || install.cli_version_note || "—";
          return el("div", { class: "sub-card" },
            el("div", { class: "sub-card-head" },
              el("a", { class: "mono", href: `#/providers/${encodeURIComponent(name)}` }, name),
              el("span", { class: "mono small muted" }, install.cli_version || "—")),
            el("dl", { class: "kv" },
              el("dt", {}, "CLI binary"),
              el("dd", { class: "mono" }, install.cli_binary || "None"),
              el("dt", {}, "CLI version"),
              el("dd", { class: install.cli_version ? "mono" : "muted" }, versionText),
              el("dt", {}, "Cells"),
              el("dd", {}, cellEntries.length === 0
                ? el("span", { class: "muted" }, "None")
                : el("div", { class: "driver-list" }, cellEntries.map(([cellName, cell]) => {
                  const egress = cell.codex_egress_limits;
                  const egressText = egress
                    ? `egress: total ${bytesLabel(egress.total_bytes)}, conns ${egress.total_connections}, req ${bytesLabel(egress.request_bytes)}, resp ${bytesLabel(egress.response_bytes)}`
                    : null;
                  return el("div", { class: "stack" },
                    el("span", { class: "mono small" },
                      `${cellName} · ${cell.rootfs} · ${cell.rootfs_digest_prefix}…`),
                    egressText ? el("span", { class: "mono small muted" }, egressText) : null);
                })))));
        }))));
}

function clientsCard(machine) {
  const clients = machine.clients || [];
  return el("section", { class: "card", "aria-label": "Clients' ceilings" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Clients' ceilings"),
      el("span", { class: "mono small muted" }, String(clients.length))),
    clients.length === 0
      ? el("p", { class: "card-body muted" }, "No clients configured.")
      : el("div", { class: "table-scroll" },
        el("table", { class: "table" },
          el("thead", {}, el("tr", {},
            el("th", {}, "Client"),
            el("th", {}, "Places"),
            el("th", {}, "Max surface"),
            el("th", { class: "num" }, "Concurrent"),
            el("th", {}, "Models"),
            el("th", {}, "Limits"))),
          el("tbody", {}, clients.map((client) => {
            const limits = [
              client.max_run_seconds !== null && client.max_run_seconds !== undefined ? `${client.max_run_seconds}s` : null,
              client.max_memory_bytes !== null && client.max_memory_bytes !== undefined ? bytesLabel(client.max_memory_bytes) : null,
              client.max_cpus !== null && client.max_cpus !== undefined ? `${client.max_cpus} CPU` : null,
              client.max_processes !== null && client.max_processes !== undefined ? `${client.max_processes} PIDs` : null,
            ].filter(Boolean);
            return el("tr", {},
              el("td", { class: "mono small" }, client.name),
              el("td", { class: "mono small" }, (client.places || []).join(", ") || "—"),
              el("td", { class: "mono small" }, client.max_surface || "—"),
              el("td", { class: "mono small num" }, count(client.max_concurrent_runs)),
              el("td", {}, (client.models || []).length === 0
                ? el("span", { class: "muted small" }, "None")
                : el("div", { class: "chips" }, client.models.map((m) => el("span", { class: "chip" }, m)))),
              el("td", { class: "mono small muted" }, limits.join(" · ") || "—"));
          })))));
}

function pluginsCard(machine) {
  const plugins = machine.plugins || [];
  const warnings = machine.plugin_warnings || [];
  const rows = plugins.map((plugin) => el("tr", {},
    el("td", { class: "mono small" }, plugin.name),
    el("td", { class: "mono small" }, plugin.version),
    el("td", { class: "small" },
      el("span", { class: "row-status" },
        dot(plugin.loaded ? "positive" : "warning"),
        plugin.loaded ? "Loaded" : "Not loaded")),
    el("td", {}, (plugin.drivers || []).length === 0
      ? el("span", { class: "muted small" }, "—")
      : el("div", { class: "chips" }, plugin.drivers.map((d) => el("span", { class: "chip" }, d)))),
    el("td", {}, (plugin.routers || []).length === 0
      ? el("span", { class: "muted small" }, "—")
      : el("div", { class: "chips" }, plugin.routers.map((r) => el("span", { class: "chip" }, r)))),
    el("td", { class: "mono small" },
      `${(plugin.places || []).join(", ") || "—"} · max ${plugin.max_surface || "—"}`)));

  return el("section", { class: "card", "aria-label": "Plugins" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "Plugins"),
      el("span", { class: "mono small muted" }, String(plugins.length))),
    plugins.length === 0
      ? el("p", { class: "card-body muted" }, "No external plugins configured. Built-in drivers (ahs-builtin) are active.")
      : el("div", { class: "table-scroll" },
        el("table", { class: "table" },
          el("thead", {}, el("tr", {},
            el("th", {}, "Plugin"),
            el("th", {}, "Version"),
            el("th", {}, "Status"),
            el("th", {}, "Granted drivers"),
            el("th", {}, "Granted routers"),
            el("th", {}, "Scope"))),
          el("tbody", {}, rows))),
    warnings.length > 0
      ? el("div", { class: "card-body stack" },
        warnings.map((w) => el("p", { class: "error" }, `${w.plugin || "plugin"}: ${w.reason} — ${w.detail}`)))
      : null);
}

export async function renderMachine(main) {
  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Machine"),
        el("p", { class: "page-sub" },
          "Read-only view of host execution settings. These are edited in the machine settings file (HARNESS_EXECUTION_CONFIG).")),
      el("span", { class: "chip" }, "Read-only")));

  let machine;
  try {
    machine = await api.machine();
  } catch (error) {
    if (!main.isConnected) return;
    main.append(el("section", { class: "card card-body" },
      errorLine(`Could not load machine settings: ${error.message}`)));
    return;
  }
  if (!main.isConnected) return;

  main.append(
    summaryGrid(machine),
    driversCard(machine),
    clientsCard(machine),
    roomsCard(machine),
    pluginsCard(machine),
  );
}
