// Secrets: transitional view listing credential reference names in use by routes and machine drivers.

import { api } from "../api.js";
import { el, errorLine } from "../dom.js";

function collectCredentialRefs(config, machine) {
  const byName = new Map();
  const ensure = (name) => {
    if (!byName.has(name)) {
      byName.set(name, {
        name,
        routes: [],
        drivers: [],
      });
    }
    return byName.get(name);
  };

  for (const [routeName, route] of Object.entries(config.routes || {})) {
    if (!route || !route.credential) continue;
    ensure(route.credential).routes.push(routeName);
  }

  for (const [driverName, install] of Object.entries((machine && machine.drivers) || {})) {
    for (const [credName, cred] of Object.entries((install && install.credentials) || {})) {
      ensure(credName).drivers.push({
        driver: driverName,
        mode: cred.mode,
        authFile: cred.auth_file || null,
      });
    }
  }

  for (const entry of byName.values()) {
    entry.routes.sort();
    entry.drivers.sort((a, b) => a.driver.localeCompare(b.driver));
  }
  return [...byName.values()].sort((a, b) => a.name.localeCompare(b.name));
}

function referenceKind(entry) {
  if (entry.name.startsWith("env:")) {
    return `Environment variable (${entry.name.slice(4)})`;
  }
  if (entry.drivers.length > 0) {
    return entry.drivers.map((d) => d.mode).join(", ");
  }
  return "Named credential";
}

export async function renderSecrets(main, { config }) {
  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Secrets"),
        el("p", { class: "page-sub" }, "Credential references currently used by routes and machine drivers."))),
    el("section", { class: "card", "aria-label": "Secret storage notice" },
      el("div", { class: "card-body stack" },
        el("p", { class: "secondary" },
          "Secret storage arrives in a later step. Today credentials are referenced by name (env:NAME or a credential name)."),
        el("p", { class: "hint" },
          "Only reference names are shown here; secret values and auth files are never read or exposed."))),
  );

  let machine = null;
  let machineError = null;
  try {
    machine = await api.machine();
  } catch (error) {
    machineError = error;
  }
  if (!main.isConnected) return;

  const refs = collectCredentialRefs(config, machine);
  const bodyChildren = [];
  if (machineError) {
    bodyChildren.push(errorLine(`Machine driver credentials unavailable: ${machineError.message}`));
  }

  if (refs.length === 0) {
    bodyChildren.push(el("p", { class: "card-body muted" }, "No credential references in use."));
  } else {
    const rows = refs.map((entry) => el("tr", {},
      el("td", { class: "mono small" }, entry.name),
      el("td", { class: "small secondary" }, referenceKind(entry)),
      el("td", {}, entry.routes.length === 0
        ? el("span", { class: "muted small" }, "—")
        : el("div", { class: "chips" }, entry.routes.map((routeName) => el("a", {
          class: "chip",
          href: `#/routes/${encodeURIComponent(routeName)}`,
        }, routeName)))),
      el("td", {}, entry.drivers.length === 0
        ? el("span", { class: "muted small" }, "—")
        : el("div", { class: "chips" }, entry.drivers.map((d) => el("a", {
          class: "chip",
          href: `#/providers/${encodeURIComponent(d.driver)}`,
        }, d.authFile ? `${d.driver} (${d.authFile})` : d.driver))))));
    bodyChildren.push(el("div", { class: "table-scroll" },
      el("table", { class: "table" },
        el("thead", {}, el("tr", {},
          el("th", {}, "Reference"),
          el("th", {}, "Kind"),
          el("th", {}, "Used by routes"),
          el("th", {}, "Declared on drivers"))),
        el("tbody", {}, rows))));
  }

  main.append(
    el("section", { class: "card", "aria-label": "Credential references in use" },
      el("div", { class: "card-head" },
        el("h2", { class: "card-title" }, "Credential references in use"),
        el("span", { class: "mono small muted" }, String(refs.length))),
      ...bodyChildren),
  );
}
