// Sidebar: the order and grouping are fixed by the owner's design. Counts come from /admin/config where data exists.

import { el } from "../core/dom.js";
import { renderAccountMenu } from "./account-menu.js";
import { brandMark } from "./brand-mark.js";


// `count` names a key of the config payload whose length is shown; "attention" is set by the dashboard.
export const NAV_GROUPS = [
  { items: [
    { key: "dashboard", label: "Dashboard", count: "attention" },
    { key: "chat", label: "Chat" },
  ] },
  { label: "Models", items: [
    { key: "providers", label: "Providers" },
    { key: "models", label: "Models" },
    { key: "combos", label: "Combos", count: "pools" },
  ] },
  { label: "Agents", items: [
    { key: "aliases", label: "Aliases", count: "aliases" },
    { key: "toolsets", label: "Toolsets", count: "toolsets" },
  ] },
  { label: "Library", items: [
    { key: "prompts", label: "Prompts", count: "prompts" },
    { key: "skills", label: "Skills", count: "skills" },
    { key: "mcps", label: "MCPs", count: "mcps" },
    { key: "sources", label: "Sources" },
  ] },
  { label: "Machines", items: [
    { key: "children", label: "Children" },
    { key: "places", label: "Places", count: "places" },
  ] },
  { label: "Monitor", items: [
    { key: "usage", label: "Usage" },
    { key: "imports", label: "Imports" },
    { key: "executions", label: "Executions" },
  ] },
];

function countOf(item, config, counts) {
  // Empty until the dashboard has counted; the span exists so setNavCount can fill it in.
  if (item.count === "attention") return counts.attention ?? "";
  if (!item.count || !config) return null;
  const source = config[item.count];
  return source ? Object.keys(source).length : null;
}

/** The sidebar as a node. `counts.attention` is filled in by the dashboard once it has loaded. */
export function renderSidebar({
  current, config, counts, host = null, session = null, onSignOut = null,
  sections = [], section = "general", consoleHash = "#/dashboard",
}) {
  const inSettings = current === "settings";
  const navigation = inSettings ? [{ label: "Host", items: sections }] : NAV_GROUPS;
  const groups = navigation.map((group) => el("div", { class: "nav-section" },
    group.label ? el("span", { class: "nav-section-label" }, group.label) : null,
    el("ul", { class: group.label ? "nav-list is-grouped" : "nav-list" }, group.items.map((item) => {
      const value = countOf(item, config, counts);
      return el("li", {},
        el("a", {
          class: "nav-link",
          href: inSettings ? `#/settings/${item.key}` : `#/${item.key}`,
          "aria-current": item.key === (inSettings ? section : current) ? "page" : null,
          "data-nav": item.key,
        }, item.label, value === null || value === undefined
          ? null
          : el("span", { class: "nav-count", "data-count": item.key }, String(value))));
    })),
  ));
  const drawerId = "console-nav-drawer";
  const toggleBtn = el("button", {
    type: "button",
    class: "btn btn-sm nav-toggle",
    "aria-expanded": "false",
    "aria-controls": drawerId,
  }, "Menu");

  const account = renderAccountMenu({ host, session, onSignOut });
  const foot = el("div", { class: "sidebar-foot" }, account.node);

  const drawer = el("div", { class: "sidebar-drawer", id: drawerId },
    el("nav", { "aria-label": inSettings ? "Settings" : "Main" },
      inSettings && el("a", { class: "nav-link", href: consoleHash }, "← Back to Console"),
      inSettings && el("div", { class: "sidebar-settings-title" }, "Settings"),
      groups),
    foot,
  );

  const sidebar = el("aside", { class: "sidebar", "aria-label": "Console" },
    el("div", { class: "sidebar-bar" },
      el("div", { class: "brand" }, brandMark(), "Kotoyose"),
      toggleBtn),
    drawer,
  );

  const setMenuOpen = (open) => {
    sidebar.classList.toggle("is-menu-open", open);
    toggleBtn.setAttribute("aria-expanded", open ? "true" : "false");
  };

  toggleBtn.addEventListener("click", () => {
    setMenuOpen(!sidebar.classList.contains("is-menu-open"));
  });

  drawer.addEventListener("click", (event) => {
    const target = event.target;
    if (target && typeof target.closest === "function" && target.closest("a.nav-link")) {
      account.close();
      setMenuOpen(false);
    }
  });

  sidebar.setHost = account.setHost;
  sidebar.closeAccountMenu = account.close;
  return sidebar;
}

/** Update the sidebar's configuration counts in place, when the shell is kept across a navigation. */
export function refreshNavCounts(config) {
  for (const item of NAV_GROUPS.flatMap((group) => group.items)) {
    if (item.count === "attention") continue;
    const value = countOf(item, config, {});
    if (value !== null) setNavCount(item.key, value);
  }
}

/** Update a count shown in the sidebar, for counts that a page computes after loading. */
export function setNavCount(key, value) {
  const node = document.querySelector(`[data-count="${key}"]`);
  if (node) node.textContent = String(value);
}
