import { encodeSegment } from "../../core/api.js";
import { el, preservingFocus } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { connectionHash } from "../../components/provider-connections.js";
import { cliVersionLabel } from "../../components/provider-badges.js";
import { editorHeader, moreMenu } from "../../components/settings-parts.js";
import { emptyState, errorLine } from "../../components/states.js";
import { NEW_CONNECTION } from "./helpers.js";
import { providerProgram } from "./providers-model.js";

function connectionRow(provider, { id, authLabel, keySource, on, badge }) {
  return el("a", { class: "connection-row", href: connectionHash(id, provider) },
    el("span", { class: "connection-name mono" }, id),
    el("span", { class: "small muted" }, authLabel),
    keySource && el("span", { class: "mono small muted" }, keySource),
    el("span", { class: "mono small muted" }, on),
    statusChip(badge),
    el("span", { class: "connection-chevron", "aria-hidden": "true" }, "›"));
}

function driverDetails(provider, driver, { install, version, places, routes }) {
  return el("div", { class: "sub-card" },
    el("div", { class: "sub-card-head" },
      el("span", { class: "mono" }, driver),
      cliVersionLabel(install?.cli_version || version) || el("span", { class: "hint" }, "Version unavailable")),
    install?.cli_binary ? el("span", { class: "small mono" }, install.cli_binary) : null,
    install ? el("p", { class: "hint" },
      install.installed ? "Installed" : "Not installed",
      install.available ? " · Available" : " · Unavailable") : null,
    places.length ? el("p", { class: "hint" }, `Places: ${places.join(", ")}`) : null,
    routes.length ? el("div", { class: "stack" }, el("h4", {}, "Aliases using this driver"),
      routes.map(([name, route]) =>
        el("div", { class: "sub-card-head" },
          el("a", { class: "mono", href: `#/aliases/${encodeSegment(name)}` }, name),
          el("span", { class: "small muted" }, route.model, " · ", route.place || "local"),
          el("a", { class: "mono small", href: connectionHash(route.connection, provider) }, route.connection)))) : null);
}

function hostSection(entry, error) {
  if (!entry.drivers.size && !entry.tools.length) return null;
  return el("section", { class: "provider-pane-section" },
    el("h3", { class: "sub-title" }, "On this host"),
    error ? errorLine(error.message) : null,
    [...entry.drivers].map(([driver, details]) => driverDetails(entry.id, driver, details)),
    entry.tools.map((tool) =>
      el("div", { class: "sub-card" },
        el("div", { class: "sub-card-head" },
          el("span", { class: "small" }, "Managed CLI"),
          cliVersionLabel(tool.binary_version)),
        el("span", { class: "small mono" }, tool.path || tool.profile),
        el("span", { class: "hint" }, tool.installed ? "Installed" : "Not installed"))));
}

export function renderProviderPane(pane, entry, ctx) {
  const { id, product, vendor } = entry;
  const check = el("button", { class: "btn btn-sm", type: "button", onclick: () => ctx.checkProvider(id) }, "Check now");
  const menu = moreMenu([
    { label: "Move up", disabled: () => !ctx.canMove(id, -1), onSelect: () => ctx.move(id, -1) },
    { label: "Move down", disabled: () => !ctx.canMove(id, 1), onSelect: () => ctx.move(id, 1) },
  ]);
  const program = el("p", { class: "hint" });
  const head = editorHeader({
    name: el("h2", { class: "editor-name" }, product),
    badge: vendor && el("span", { class: "provider-vendor" }, vendor),
    description: program,
    actions: [check, menu],
  });
  const rows = el("div", { class: "provider-connections" });
  const host = el("div", { class: "provider-host" });
  pane.append(head,
    el("section", { class: "provider-pane-section" },
      el("h3", { class: "sub-title" }, "Connections"),
      rows,
      el("a", { class: "btn btn-sm provider-add", href: connectionHash(NEW_CONNECTION, id) }, "+ New connection")),
    host);
  if (ctx.declarations) pane.append(ctx.declarations);
  head.classList.add("provider-pane-header");

  let rowSignature;
  let hostSignature;
  return {
    update(next, machineError, checking) {
      const newProgram = providerProgram(next) || "";
      if (program.textContent !== newProgram) program.textContent = newProgram;
      check.disabled = Boolean(checking) || !next.connections.length;
      check.textContent = checking === id ? "Checking…" : "Check now";
      const items = next.connections.map(({ id, authLabel, keySource, on, badge }) =>
        ({ id, authLabel, keySource, on: on || "local", badge }));
      const nextRows = JSON.stringify(items);
      if (rowSignature !== nextRows) {
        rowSignature = nextRows;
        preservingFocus(rows, () => rows.replaceChildren(...(items.length ? items.map((item) => connectionRow(id, item))
          : [emptyState("No connections yet.")])));
      }
      const nextHost = JSON.stringify([[...next.drivers], next.tools, machineError?.message]);
      if (hostSignature !== nextHost) {
        hostSignature = nextHost;
        preservingFocus(host, () => {
          const section = hostSection(next, machineError);
          host.replaceChildren(...(section ? [section] : []));
        });
      }
    },
  };
}
