// Machine: what this host offers the agents (platform, process isolation, agent CLIs), and a config reload.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { dot } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { dataTable, listRow, pathText } from "../../components/list.js";
import { pageHeader } from "../../components/page.js";
import { emptyState, errorState, loadingState } from "../../components/states.js";

const ISOLATION = [
  { key: "bwrap", title: "Bubblewrap (bwrap)", sub: "Sandbox that runs the isolated place", yes: "Available", no: "Not installed" },
  { key: "landlock", title: "Landlock", sub: "Kernel file-access restrictions", yes: "Available", no: "Not available" },
  { key: "enabled", title: "Isolated runs", sub: "Aliases with place \"isolated\" need bwrap", yes: "Enabled", no: "Unavailable" },
];

function status(ok, yes, no, missingTone = "warning") {
  return [dot(ok ? "positive" : missingTone), ok ? yes : no];
}

function hostCard(data) {
  return card({
    title: "Host",
    body: el("dl", { class: "kv" },
      el("dt", {}, "Platform"), el("dd", { class: "mono" }, data.platform || "—"),
      el("dt", {}, "Architecture"), el("dd", { class: "mono" }, data.arch || "—")),
  });
}

function isolationCard(isolation = {}) {
  return card({
    title: "Isolation",
    flush: true,
    body: el("div", { class: "rows" }, ISOLATION.map((item) => listRow({
      title: item.title,
      sub: item.sub,
      meta: status(Boolean(isolation[item.key]), item.yes, item.no),
    }))),
  });
}

function driversCard(drivers = {}) {
  const entries = Object.entries(drivers).sort(([a], [b]) => a.localeCompare(b));
  return card({
    title: "Agent drivers",
    count: entries.length,
    flush: true,
    body: entries.length === 0
      ? emptyState("No drivers reported.")
      : dataTable(
        [{ label: "Driver" }, { label: "Status" }, { label: "CLI version" }, { label: "Binary" }],
        entries.map(([name, driver]) => [
          el("span", { class: "mono" }, name),
          el("span", { class: "row-status" }, status(driver.installed, "Installed", "Not installed", "")),
          el("span", { class: "mono small" }, driver.cli_version || "—"),
          pathText(driver.cli_binary) || el("span", { class: "muted" }, "—"),
        ])),
  });
}

export async function renderMachine(main, { title = "Machine" } = {}) {
  const reloadStatus = el("p", { class: "hint", role: "status" });
  const reload = el("button", { class: "btn", type: "button", onclick: async () => {
    if (reload.disabled) return;
    reload.disabled = true;
    reloadStatus.textContent = "";
    try {
      await api.reloadConfig();
      reloadStatus.textContent = "Configuration reloaded.";
    } catch (error) {
      reloadStatus.textContent = error.message;
    } finally {
      reload.disabled = false;
    }
  } }, "Reload config");
  const body = el("div", { class: "page-stack" }, card({ title: "Host", flush: true, body: loadingState() }));
  main.append(
    pageHeader({
      title,
      subtitle: "What this host offers the agents. Reload config re-reads the configuration file from disk.",
      actions: [reloadStatus, reload],
    }),
    body,
  );

  const load = async () => {
    try {
      const data = await api.machine();
      if (!main.isConnected) return;
      body.replaceChildren(hostCard(data), isolationCard(data.isolation), driversCard(data.drivers));
    } catch (error) {
      if (!main.isConnected) return;
      const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => {
        body.replaceChildren(card({ title: "Host", flush: true, body: loadingState() }));
        load();
      } }, "Retry");
      body.replaceChildren(card({ title: "Host", flush: true, body: errorState(error.message, retry) }));
    }
  };
  await load();
}
