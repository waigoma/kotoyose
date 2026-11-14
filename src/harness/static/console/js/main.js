// Entry point: hash router and shell. Every navigation re-renders the shell and reloads /admin/config.

import { api } from "./api.js";
import { el } from "./dom.js";
import { PAGE_KEYS, renderSidebar } from "./nav.js";
import { renderAgents } from "./pages/agents.js";
import { renderAliases } from "./pages/aliases.js";
import { renderCombos } from "./pages/combos.js";
import { renderDashboard } from "./pages/dashboard.js";
import { renderMcps } from "./pages/mcps.js";
import { renderPlaceholder } from "./pages/placeholder.js";
import { renderPrompts } from "./pages/prompts.js";
import { renderRoutes } from "./pages/routes.js";
import { renderSkills } from "./pages/skills.js";

const PAGES = {
  dashboard: renderDashboard,
  routes: renderRoutes,
  combos: renderCombos,
  aliases: renderAliases,
  prompts: renderPrompts,
  skills: renderSkills,
  mcps: renderMcps,
  agents: renderAgents,
};

/** `#/routes/<name>` → { page: "routes", rest: ["<name>"] }. Unknown pages fall back to the dashboard. */
export function parseHash(hash) {
  const parts = String(hash || "").replace(/^#\/?/, "").split("/").filter(Boolean);
  const decoded = parts.map((part) => {
    try {
      return decodeURIComponent(part);
    } catch (cause) {
      return part;
    }
  });
  const page = PAGE_KEYS.has(decoded[0]) ? decoded[0] : "dashboard";
  return { page, rest: decoded.slice(1) };
}

let generation = 0;

async function render() {
  const run = ++generation;
  const app = document.getElementById("app");
  const { page, rest } = parseHash(location.hash);
  let config = null;
  let configError = null;
  try {
    config = await api.config();
  } catch (error) {
    configError = error;
  }
  // A newer navigation started while this one was loading: let that one draw.
  if (run !== generation) return;

  const counts = { attention: undefined };
  const main = el("main", { class: "main", id: "main" });
  app.replaceChildren(renderSidebar({ current: page, config, counts }), main);

  if (configError) {
    main.append(el("p", { class: "error", role: "alert" },
      `Could not load the configuration: ${configError.message}`));
    return;
  }
  const renderPage = PAGES[page];
  if (renderPage) {
    await renderPage(main, { config, rest, counts, refresh: render });
  } else {
    renderPlaceholder(main, page);
  }
}

window.addEventListener("hashchange", () => { render(); });

if (!location.hash) {
  history.replaceState(null, "", "#/dashboard");
}
render();
