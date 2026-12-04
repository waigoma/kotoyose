// Entry point: wires the router (core) to the shell (sidebar + side peek) and the pages.
// Every navigation re-renders the shell and reloads /admin/config.

import { api } from "./core/api.js";
import { el } from "./core/dom.js";
import { createRouter } from "./core/router.js";
import { renderSidebar } from "./components/nav.js";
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
import { renderEndpoint } from "./pages/endpoint/index.js";
import { renderModels } from "./pages/models/index.js";
import { renderExecutions } from "./pages/executions/index.js";
import { renderImports } from "./pages/imports/index.js";
import { renderLimits } from "./pages/limits/index.js";
import { renderMachine } from "./pages/machine/index.js";
import { renderMcps } from "./pages/mcps/index.js";
import { renderPlaces } from "./pages/places/index.js";
import { renderPrompts } from "./pages/prompts/index.js";
import { renderProviders } from "./pages/providers/index.js";
import { renderSecrets } from "./pages/secrets/index.js";
import { renderSkills } from "./pages/skills/index.js";
import { renderToolsets } from "./pages/toolsets/index.js";
import { renderSources } from "./pages/sources/index.js";
import { renderUsage } from "./pages/usage/index.js";

const PAGES = {
  dashboard: renderDashboard,
  chat: renderChat,
  providers: renderProviders,
  endpoint: renderEndpoint,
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
  machine: renderMachine,
  secrets: renderSecrets,
  limits: renderLimits,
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

/** Draw the sidebar and an empty #main. Without the configuration no page can render, so say why and stop. */
function frame({ page, data: { config, configError, session } }) {
  const counts = { attention: undefined };
  const main = el("main", { class: "main", id: "main" });
  document.getElementById("app").replaceChildren(
    renderSidebar({ current: page, config, counts, session, onSignOut: handleSignOut }),
    main,
  );
  if (configError) {
    destroyPeek();
    main.append(el("p", { class: "error", role: "alert" },
      `Could not load the configuration: ${configError.message}`));
    return null;
  }
  return { main, context: { config, counts } };
}

const router = createRouter({
  pages: PAGES,
  fallback: "dashboard",
  load,
  frame,
  hooks: {
    // Unsaved edits in the side peek: ask before a link, Back or a typed address leaves them.
    beforeNavigate: () => (isPeekDirty() ? confirmDiscardChanges() : true),
    navigate({ pageChanged }) {
      captureTriggerFocus();
      if (pageChanged) destroyPeek();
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

router.start();
