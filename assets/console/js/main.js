// Entry point: wires the router (core) to the shell (sidebar + side peek) and the pages.
// Every navigation reloads /admin/config and re-renders the shell, except a move within a page that handles it itself
// (another entry of a list page), which keeps the shell and only updates the sidebar counts.

import { api } from "./core/api.js";
import { el } from "./core/dom.js";
import { createRouter } from "./core/router.js";
import { refreshNavCounts, renderSidebar } from "./components/nav.js";
import {
  beginPeekRender,
  captureTriggerFocus,
  closePeek,
  confirmDiscardChanges,
  destroyPeek,
  isPeekDirty,
  isPeekOpen,
  restoreTriggerFocus,
  wasPeekReused,
} from "./components/peek.js";
import { renderAliases } from "./pages/aliases/index.js";
import { renderChat } from "./pages/chat/index.js";
import { renderChildren } from "./pages/children/index.js";
import { renderCombos } from "./pages/combos/index.js";
import { renderDashboard } from "./pages/dashboard/index.js";
import { renderModels } from "./pages/models/index.js";
import { renderExecutions } from "./pages/executions/index.js";
import { renderImports } from "./pages/imports/index.js";
import { renderMcps } from "./pages/mcps/index.js";
import { renderPlaces } from "./pages/places/index.js";
import { renderPrompts } from "./pages/prompts/index.js";
import { renderProviders } from "./pages/providers/index.js";
import { renderSettings, settingsSection, SETTINGS_SECTIONS } from "./pages/settings/index.js";
import { renderSkills } from "./pages/skills/index.js";
import { renderToolsets } from "./pages/toolsets/index.js";
import { renderSources } from "./pages/sources/index.js";
import { renderUsage } from "./pages/usage/index.js";

const PAGES = {
  dashboard: renderDashboard,
  settings: renderSettings,
  chat: renderChat,
  providers: renderProviders,
  children: renderChildren,
  combos: renderCombos,
  aliases: renderAliases,
  models: renderModels,
  engines: () => { location.replace("#/models"); },
  toolsets: renderToolsets,
  places: renderPlaces,
  prompts: renderPrompts,
  skills: renderSkills,
  mcps: renderMcps,
  sources: renderSources,
  usage: renderUsage,
  imports: renderImports,
  executions: renderExecutions,
};

async function handleSignOut() {
  try {
    await api.logout();
  } catch (error) {
    // Navigate to login even if the session already expired.
  }
  location.assign("/admin/login");
}

async function load() {
  const [configResult, sessionResult] = await Promise.allSettled([api.config(), api.session()]);
  return {
    config: configResult.status === "fulfilled" ? configResult.value : null,
    configError: configResult.status === "rejected" ? configResult.reason : null,
    session: sessionResult.status === "fulfilled" ? sessionResult.value : null,
  };
}

let host = null;
let sidebar;
let consoleHash = "#/dashboard";
let hostRequest = 0;

async function refreshHost() {
  const request = ++hostRequest;
  try {
    const view = await api.hostUpdate({ redirectOnUnauthorized: false });
    if (request === hostRequest) {
      host = view;
      sidebar?.setHost(host);
    }
  } catch {
    // The Console remains usable when host update information cannot be loaded.
  }
}

/** Draw the sidebar and an empty #main. Without the configuration no page can render, so say why and stop. */
function frame({ page, rest, data: { config, configError, session } }) {
  const counts = { attention: undefined };
  if (page !== "settings") consoleHash = location.hash;
  const main = el("main", { class: "main", id: "main" });
  sidebar?.closeAccountMenu();
  sidebar = renderSidebar({
    current: page, config, counts, host, session, onSignOut: handleSignOut,
    sections: SETTINGS_SECTIONS, section: settingsSection(rest[0]).key, consoleHash,
  });
  document.getElementById("app").replaceChildren(sidebar, main);
  if (configError) {
    destroyPeek();
    main.append(el("p", { class: "error", role: "alert" },
      `Could not load the configuration: ${configError.message}`));
    return null;
  }
  return { main, context: { config, counts, refreshHost } };
}

/** Keep the drawn shell for a move the shown page handles itself; without the configuration, draw it again. */
function reuseFrame({ page, data: { config, configError } }) {
  if (configError || !sidebar?.isConnected) return null;
  if (page !== "settings") consoleHash = location.hash;
  sidebar.closeAccountMenu();
  refreshNavCounts(config);
  return { config, counts: { attention: undefined }, refreshHost };
}

let currentPageKey;
const router = createRouter({
  pages: PAGES,
  fallback: "dashboard",
  redirects: {
    machine: "settings/general",
    endpoint: "settings/endpoint",
    secrets: "settings/secrets",
    limits: "settings/limits",
  },
  canonicalHash({ page, rest }) {
    if (page === "settings" && rest[0] && settingsSection(rest[0]).key !== rest[0]) return "#/settings/general";
  },
  load,
  frame,
  reuseFrame,
  hooks: {
    // Unsaved edits in the side peek: ask before a link, Back or a typed address leaves them.
    beforeNavigate: () => (isPeekDirty() ? confirmDiscardChanges() : true),
    navigate({ page, rest }) {
      const pageKey = page === "settings" ? `settings/${settingsSection(rest[0]).key}` : page;
      captureTriggerFocus();
      if (currentPageKey && currentPageKey !== pageKey) destroyPeek();
      currentPageKey = pageKey;
    },
    beforePage: beginPeekRender,
    missingPage: destroyPeek,
    // A page that did not reopen the peek this render leaves it closed, and focus goes back to its trigger.
    afterPage(main) {
      if (wasPeekReused()) return;
      if (isPeekOpen()) closePeek({ force: true, skipOnClose: true });
      else restoreTriggerFocus(main);
    },
  },
});

// Reloading or closing the tab with unsaved edits gets the browser's own warning.
window.addEventListener("beforeunload", (event) => {
  if (!isPeekDirty()) return;
  event.preventDefault();
  event.returnValue = "";
});

document.addEventListener("keydown", (event) => {
  if (event.defaultPrevented || !event.ctrlKey || event.altKey || event.metaKey || event.shiftKey || event.key !== ",") return;
  event.preventDefault();
  if (!/^#\/settings(?:[/?]|$)/.test(location.hash)) location.hash = "#/settings/general";
});

refreshHost();
router.start();
