// Library component pages (Engines, Toolsets, Places): the Build nav order, the engine list and its exact PUT body,
// the toolset save, and the place form that hides isolation for a child machine.
import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { flush, installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
globalThis.requestAnimationFrame = (callback) => callback();
globalThis.location = { hash: "" };

const root = process.argv[2] || join(process.cwd(), "assets/console");
const load = (module) => import(pathToFileURL(join(root, "js", module)));
const { api } = await load("core/api.js");
const { el } = await load("core/dom.js");
const { destroyPeek } = await load("components/peek.js");
const { NAV_GROUPS, renderSidebar } = await load("components/nav.js");
const { renderEngines } = await load("pages/engines/index.js");
const { renderToolsets } = await load("pages/toolsets/index.js");
const { renderPlaces } = await load("pages/places/index.js");

const panel = () => document.body.querySelectorAll("aside")[0];
const button = (label, rootNode = panel()) => {
  const found = rootNode.querySelectorAll("button").find((node) => node.textContent === label);
  assert.ok(found, `Missing button: ${label}`);
  return found;
};
const control = (label, rootNode = panel()) => {
  const found = [...rootNode.querySelectorAll("input"), ...rootNode.querySelectorAll("textarea"), ...rootNode.querySelectorAll("select")]
    .find((node) => node.attributes["aria-label"] === label);
  assert.ok(found, `Missing control: ${label}`);
  return found;
};
const buttonsNamed = (label, rootNode = panel()) => rootNode.querySelectorAll("button").filter((node) => node.textContent === label);
const type = async (node, value) => {
  node.value = value;
  await node.fire("input", { bubbles: true });
};
const submit = () => panel().querySelectorAll("form")[0].fire("submit", { preventDefault() {} });

async function mount(render, config, rest, { catalog = componentCatalog, children = [], refresh = async () => {} } = {}) {
  destroyPeek();
  api.componentsCatalog = async () => catalog;
  api.children = async () => ({ children });
  const main = el("main");
  document.body.replaceChildren(main);
  await render(main, { config, rest, refresh, notice: null });
  return main;
}

// What GET /admin/components/catalog returns for the fixtures below (only the fields these pages read).
const componentCatalog = {
  presets: [
    { id: "read-only", label: "Read only" },
    { id: "edit-auto", label: "Auto edit, no commands" },
    { id: "ask-all", label: "Ask for everything but reads" },
  ],
  default_preset: "edit-auto",
  effort_steps: { claude: ["low", "medium", "high", "max"], codex: ["none", "low", "high"], openai: [], acp: [] },
  engines: [
    {
      name: "sol", label: "sol", provider: "claude", description: null, driver: "claude", model: "claude-sol",
      effort: "medium", efforts: ["low", "high"], context_window: 200000,
      places: { local: { connection: "claude-cli" }, win: { error: "no connection for engine 'sol' on place 'win'" } },
    },
  ],
  toolsets: [],
  places: [
    { name: "home", on: "host", isolation: "isolated", cwd: "/work", roots: ["/work"], browse: "host" },
    { name: "win-work", on: "child:win", cwd: "C:/work", roots: [], browse: "none" },
  ],
  aliases: [
    { name: "reviewer", form: "compose", compose: { engine: "sol", toolset: "dev", place: "win-work" }, approval_preset: null },
    { name: "plain", form: "flat", compose: null, place: "local" },
  ],
};

const engineConfig = {
  connections: { "claude-cli": { driver: "claude", provider: "claude" } },
  engines: {
    sol: { provider: "claude", model: "claude-sol", label: "sol", effort: "medium", efforts: ["low", "high"], context_window: 200000, connections: ["claude-cli"] },
  },
};

test("nav_build_group_order: Build lists Combos, Aliases, Engines, Toolsets, Places", () => {
  const build = NAV_GROUPS.find((group) => group.label === "Build");
  assert.deepEqual(build.items.map((item) => item.key), ["combos", "aliases", "engines", "toolsets", "places"]);
  const sidebar = renderSidebar({ current: "engines", config: {}, counts: {} });
  const links = sidebar.querySelectorAll("a").map((link) => link.getAttribute("data-nav")).filter(Boolean);
  const start = links.indexOf("combos");
  assert.deepEqual(links.slice(start, start + 5), ["combos", "aliases", "engines", "toolsets", "places"]);
});

test("engines_page_lists_and_saves: the list shows each engine and the PUT body is exact", async () => {
  const puts = [];
  const refreshes = [];
  api.putEngine = async (...args) => puts.push(args);
  await mount(renderEngines, engineConfig, [], { refresh: async (options) => refreshes.push(options) });
  assert.match(document.body.textContent, /sol.*claude · claude-sol/);

  await mount(renderEngines, engineConfig, ["sol"], { refresh: async (options) => refreshes.push(options) });
  await type(control("Label"), "Sol");
  await type(control("Context window"), "300000");
  control("Default effort").value = "high";
  await submit();
  assert.deepEqual(puts, [["sol", {
    provider: "claude",
    model: "claude-sol",
    label: "Sol",
    description: null,
    effort: "high",
    efforts: ["low", "high"],
    context_window: 300000,
    connections: ["claude-cli"],
  }]]);
  assert.deepEqual(refreshes, [{ notice: "Saved." }]);
});

test("toolset_form_saves_its_fields", async () => {
  const puts = [];
  api.putToolset = async (...args) => puts.push(args);
  const config = {
    prompts: { house: { description: "House" } },
    mcps: { git: { type: "stdio", command: "git" } },
    skills: {},
    aliases: {},
    toolsets: {
      dev: { description: "Dev tools", prompts: ["house"], mcps: ["git"], skills: [], skills_mode: "inline", delegates: [], approval: "ask-all" },
    },
  };
  await mount(renderToolsets, config, ["dev"]);
  await type(control("Description"), "Dev tools v2");
  control("Default approval preset").value = "read-only";
  await submit();
  assert.deepEqual(puts, [["dev", {
    description: "Dev tools v2",
    prompts: ["house"],
    mcps: ["git"],
    skills: [],
    skills_mode: "inline",
    delegates: [],
    approval: "read-only",
  }]]);
});

test("place_form_child_hides_isolation: isolation is offered for the host only", async () => {
  const puts = [];
  api.putPlace = async (...args) => puts.push(args);
  const config = {
    places: {
      "win-work": { on: "child:win", cwd: "C:/work", roots: [] },
      home: { on: "host", isolation: "isolated", cwd: "/work", roots: ["/work"] },
    },
  };
  const children = [{ name: "win" }];

  await mount(renderPlaces, config, ["win-work"], { children });
  const machine = control("Machine");
  assert.equal(machine.value, "child:win");
  const isolation = control("Isolation");
  assert.equal(isolation.parent.hidden, true, "a child machine has no isolation choice");
  await submit();
  assert.deepEqual(puts.at(-1), ["win-work", { on: "child:win", cwd: "C:/work", roots: [], description: null }],
    "a child place saves without isolation");

  await mount(renderPlaces, config, ["home"], { children });
  assert.equal(control("Isolation").parent.hidden, false);
  assert.equal(control("Isolation").value, "isolated");
  control("Machine").value = "child:win";
  await control("Machine").fire("change", {});
  assert.equal(control("Isolation").parent.hidden, true, "switching to a child hides isolation again");
  control("Machine").value = "host";
  await control("Machine").fire("change", {});
  assert.equal(control("Isolation").parent.hidden, false, "switching back to the host shows it");
});

test("place roots: a browsable place picks folders through the folder API, a child place only types them", async () => {
  const puts = [];
  const calls = [];
  api.putPlace = async (...args) => puts.push(args);
  api.placeFolders = async (place, path = null) => {
    calls.push([place, path]);
    if (path === null) return { path: null, parent: null, directories: [{ name: "work", path: "/work" }], truncated: false };
    if (path === "/work") return { path: "/work", parent: null, directories: [{ name: "api", path: "/work/api" }], truncated: false };
    return { path, parent: "/work", directories: [], truncated: false };
  };
  const config = {
    places: {
      home: { on: "host", isolation: "isolated", cwd: "/work", roots: ["/work"] },
      "win-work": { on: "child:win", cwd: "C:/work", roots: [] },
    },
  };

  await mount(renderPlaces, config, ["home"]);
  assert.equal(buttonsNamed("Browse…").length, 1, "the host place can browse");
  buttonsNamed("Browse…")[0].click();
  await flush();
  buttonsNamed("work")[0].click();
  await flush();
  buttonsNamed("api")[0].click();
  await flush();
  button("Use this folder").click();
  await flush();
  button("+ add").click();
  await submit();
  assert.deepEqual(calls, [["home", null], ["home", "/work"], ["home", "/work/api"]]);
  assert.deepEqual(puts.at(-1), ["home", { on: "host", isolation: "isolated", cwd: "/work", roots: ["/work/api"], description: null }],
    "the chosen folder replaces the root and the empty row is dropped");

  await mount(renderPlaces, config, ["win-work"]);
  assert.equal(buttonsNamed("Browse…").length, 0, "a place that cannot browse offers no folder picker");
  assert.equal(buttonsNamed("+ add").length, 1);
});
