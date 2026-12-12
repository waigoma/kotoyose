// Library component pages (Models, Toolsets, Places): the Build nav order, the model list and its exact PUT body,
// the toolset save, and the place form that hides isolation for a child machine.
import assert from "node:assert/strict";
import { join } from "node:path";
import { beforeEach, test } from "node:test";
import { pathToFileURL } from "node:url";
import { flush, installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
globalThis.requestAnimationFrame = (callback) => callback();
globalThis.location = { hash: "", replace(hash) { this.hash = hash; } };

const root = process.argv[2] || join(process.cwd(), "assets/console");
const load = (module) => import(pathToFileURL(join(root, "js", module)));
const { api, ApiError } = await load("core/api.js");
const { el } = await load("core/dom.js");
const { entityPage, resetTagViews, SAVED } = await load("components/entity-page.js");
beforeEach(resetTagViews);
const { confirmDiscardChanges, destroyPeek, isPeekDirty } = await load("components/peek.js");
const { pickerButton, propertyRows } = await load("components/settings-parts.js");
const { NAV_GROUPS, renderSidebar } = await load("components/nav.js");
const { renderModels } = await load("pages/models/index.js");
const { renderToolsets } = await load("pages/toolsets/index.js");
const { renderPlaces } = await load("pages/places/index.js");
const { renderAliases } = await load("pages/aliases/index.js");
const { renderPrompts } = await load("pages/prompts/index.js");
const { usageByRef } = await load("core/references.js");

test("propertyRows shows a row hint under its control", () => {
  const input = el("input");
  const note = el("span", {}, "A node hint.");
  const rows = propertyRows([
    { label: "First", control: input, hint: "A string hint." },
    { label: "Second", control: el("input"), hint: note },
    { label: "Third", control: el("input") },
  ]);
  const [first, second, third] = withClass(rows, "prop-value");
  assert.equal(first.children[0], input);
  assert.equal(first.children[1].tag, "p");
  assert.equal(first.children[1].className, "hint");
  assert.equal(first.children[1].textContent, "A string hint.");
  assert.equal(second.children[1].children[0], note);
  assert.equal(third.children.length, 1);
});

test("provider panel heads show the product before the vendor", async () => {
  const { providerPanelHead } = await load("components/provider-badges.js");
  const { head, label } = providerPanelHead("claude", "1 connection");
  assert.equal(label, "Claude Code (Anthropic)");
  assert.match(head.textContent, /Claude CodeAnthropic/);
});

test("provider panel heads: group ids carry no vendor and only custom ids get Custom", async () => {
  const { providerPanelHead } = await load("components/provider-badges.js");

  const other = providerPanelHead("other", "2 connections");
  assert.equal(other.label, "Other");
  assert.ok(!other.head.textContent.includes("Custom"));

  for (const [id, label] of [["openai", "OpenAI"], ["anthropic", "Anthropic"]]) {
    const group = providerPanelHead(id, "1 connection");
    assert.equal(group.label, label);
    assert.ok(!group.label.includes("("), `${id} label must not carry a vendor`);
    assert.ok(!group.head.textContent.includes("Custom"));
  }

  const custom = providerPanelHead("my-acp", "1 connection");
  assert.equal(custom.label, "my-acp (Custom)");
  assert.match(custom.head.textContent, /Custom/);
});

test("provider monograms use the company letter for company tiles and the product letter otherwise", async () => {
  const { providerPanelHead } = await load("components/provider-badges.js");
  const mark = (head) => head.all("span").find((node) => node.className.includes("provider-mark")).textContent;
  const expected = { claude: "A", codex: "O", antigravity: "G", grok: "X", cursor: "C", openai_compat: "O", "my-acp": "M", openai: "O", anthropic: "A", other: "O" };
  for (const [id, letter] of Object.entries(expected)) {
    assert.equal(mark(providerPanelHead(id, "1").head), letter, `monogram for ${id}`);
  }
});

const panel = () => document.body.all("aside")[0];
const button = (label, rootNode = panel()) => {
  const found = rootNode.all("button").find((node) => node.textContent === label || node.getAttribute("aria-label") === label);
  assert.ok(found, `Missing button: ${label}`);
  return found;
};
const control = (label, rootNode = panel()) => {
  const found = [...rootNode.all("input"), ...rootNode.all("textarea"), ...rootNode.all("select")]
    .find((node) => node.attributes["aria-label"] === label);
  assert.ok(found, `Missing control: ${label}`);
  return found;
};
const picker = (label) => panel().all("button").find((node) => node.getAttribute("aria-label") === label);
const composeModel = () => picker("Model");
const pick = (label, option) => {
  picker(label).click();
  const match = document.body.all("button").find((node) =>
    node.className.includes("search-option") && node.querySelector("span")?.textContent === option);
  assert.ok(match, `Missing picker option: ${option}`);
  match.click();
};
const buttonsNamed = (label, rootNode = panel()) => rootNode.all("button").filter((node) => node.textContent === label || node.getAttribute("aria-label") === label);
const type = async (node, value) => {
  node.value = value;
  await node.fire("input", new Event("input", { bubbles: true }));
};
const submit = async () => {
  // Controls dispatch bubbling events that the fake DOM delivers asynchronously.
  await flush();
  await panel().all("form")[0].fire("submit", { preventDefault() {} });
};

async function mount(render, config, rest, { catalog = componentCatalog, children = [], query, notice = null, refresh = async () => {} } = {}) {
  destroyPeek();
  api.componentsCatalog = async () => catalog;
  api.children = async () => ({ children });
  api.models = async () => ({ models: config.models || {} });
  const main = el("main");
  document.body.replaceChildren(main);
  await render(main, { config, rest, query, refresh, notice });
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
  models: [
    {
      model_ref: "openrouter/openai/gpt-x", label: "Sol", provider: "openrouter", description: null, driver: "claude", model: "openai/gpt-x", sources: ["bundled", "api", "config"],
      effort: "medium", efforts: ["low", "high"], context_window: 200000,
      places: { local: { connection: "claude-cli" }, win: { error: "no connection for model 'sol' on place 'win'" } },
    },
  ],
  toolsets: [],
  places: [
    { name: "home", on: "host", isolation: "isolated", cwd: "/work", roots: ["/work"], browse: "host" },
    { name: "win-work", on: "child:win", cwd: "C:/work", roots: [], browse: "none" },
  ],
  aliases: [
    { name: "reviewer", form: "compose", compose: { model: "openrouter/openai/gpt-x", toolset: "dev", place: "win-work" }, approval_preset: null },
    { name: "plain", form: "flat", compose: null, place: "local" },
  ],
};

const modelConfig = {
  connections: { "claude-cli": { driver: "claude", provider: "claude" } },
  models: {
    "openrouter/openai/gpt-x": { label: "openrouter/openai/gpt-x", effort: "medium", efforts: ["low", "high"], context_window: 200000, connections: ["claude-cli"] },
  },
};

test("sidebar follows the regrouped menu order", () => {
  assert.deepEqual(NAV_GROUPS.map(({ label, items }) => [label, items.map(({ label }) => label)]), [
    [undefined, ["Dashboard", "Chat"]],
    ["Models", ["Providers", "Models", "Combos"]],
    ["Agents", ["Aliases", "Toolsets"]],
    ["Library", ["Prompts", "Skills", "MCPs", "Sources"]],
    ["Machines", ["Children", "Places"]],
    ["Monitor", ["Usage", "Imports", "Executions"]],
  ]);
  const sidebar = renderSidebar({ current: "children", config: modelConfig, counts: {} });
  assert.equal(sidebar.all("a").find((link) => link.getAttribute("data-nav") === "models").textContent, "Models");
});

test("the legacy engines route redirects to models", async () => {
  const app = el("div", { id: "app" });
  document.body.replaceChildren(app);
  globalThis.location.hash = "#/engines";
  const previous = window.addEventListener;
  window.addEventListener = () => {};
  api.config = async () => ({});
  api.session = async () => ({});
  api.hostUpdate = async () => null;
  await load("main.js");
  await flush();
  window.addEventListener = previous;
  assert.equal(globalThis.location.hash, "#/models");
});

test("models_page_lists_and_saves: the list shows each model and the PUT body is exact", async () => {
  const puts = [];
  const refreshes = [];
  api.putModel = async (...args) => puts.push(args);
  await mount(renderModels, modelConfig, [], { refresh: async (options) => refreshes.push(options) });
  const row = document.body.all("a").find((node) => node.className === "list-row compact");
  assert.equal(row.all("span").find((node) => node.className === "row-title").textContent, "Sol");
  assert.equal(row.all("span").find((node) => node.className === "mono model-id").textContent, "openai/gpt-x");

  await mount(renderModels, modelConfig, ["openrouter/openai/gpt-x"], { refresh: async (options) => refreshes.push(options) });
  const header = panel().all("form")[0].children[0];
  assert.equal(header.className, "editor-header");
  button("Save", header);
  assert.equal(control("Description", header).tag, "textarea");
  assert.equal(withClass(panel(), "form-actions").length, 0);
  await type(control("Label"), "Sol");
  await type(control("Context window"), "300000");
  await button("high", effortGroup("Default effort")).click();
  await submit();
  assert.deepEqual(puts, [["openrouter/openai/gpt-x", {
    label: "Sol",
    description: null,
    effort: "high",
    efforts: ["low", "high"],
    context_window: 300000,
    connections: ["claude-cli"],
  }]]);
  assert.deepEqual(refreshes, [{ notice: "Saved." }]);
});

test("model editor lays its fields out as property rows", async () => {
  await mount(renderModels, modelConfig, ["openrouter/openai/gpt-x"]);
  assert.ok(withClass(panel(), "prop-rows").length);
  const labels = withClass(panel(), "prop-label").map((node) => node.textContent);
  for (const label of ["Label", "Context window", "Default effort", "Allowed efforts", "Input price", "Output price"]) {
    assert.ok(labels.includes(label), label);
  }
});

test("model connection preferences add only remaining catalog options and save the chosen order", async () => {
  const ref = "claude/sonnet";
  const config = {
    connections: { primary: {}, secondary: {}, standby: {}, agy: {} },
    models: { [ref]: { connections: ["retired", "secondary"] } },
  };
  const catalog = { ...componentCatalog, models: [{
    model_ref: ref, provider: "claude", connections: ["primary", "secondary", "standby"].map((name) => ({ name })),
  }] };
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  await mount(renderModels, config, [ref], { catalog });
  const group = effortGroup("Preferred connections, in order");
  const rows = () => withClass(group, "settings-item-row").map((row) => withClass(row, "mono")[0].textContent);
  assert.deepEqual(rows(), ["retired", "secondary"]);
  assert.match(panel().textContent, /Tried top to bottom on each place\. Empty uses the connections of the provider\./);
  assert.equal(button("Move retired up", group).disabled, true);
  assert.equal(button("Move secondary down", group).disabled, true);
  await button("Move secondary up", group).click();
  assert.deepEqual(rows(), ["secondary", "retired"]);
  await button("Remove retired", group).click();
  const add = button("+ Add connection", group);
  await add.click();
  const menu = withClass(document.body, "search-menu")[0];
  const optionLabels = () => menu.all("button").map((option) => option.querySelector("span").textContent);
  assert.deepEqual(optionLabels(), ["primary", "standby"]);
  await type(menu.querySelector("input"), "stand");
  assert.deepEqual(optionLabels(), ["standby"]);
  await menu.querySelector("button").click();
  assert.equal(menu.isConnected, false);
  assert.equal(document.activeElement, add);
  assert.deepEqual(rows(), ["secondary", "standby"]);
  await button("Move secondary down", group).click();
  await submit();
  assert.deepEqual(puts[0][1].connections, ["standby", "secondary"]);
  await button("Remove standby", group).click();
  await button("Remove secondary", group).click();
  await submit();
  assert.deepEqual(puts[1][1].connections, []);
});

test("a saved one-connection preference can add another provider-serving connection", async () => {
  const ref = "claude/sonnet";
  const catalog = { ...componentCatalog, models: [{
    model_ref: ref, provider: "claude", connections: [{ name: "primary" }], connection_options: ["secondary", "primary"],
  }] };
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  await mount(renderModels, { models: { [ref]: { connections: ["primary"] } } }, [ref], { catalog });
  const add = button("+ Add connection");
  await add.click();
  const menu = withClass(document.body, "search-menu")[0];
  assert.deepEqual(menu.all("button").map((option) => option.querySelector("span").textContent), ["secondary"]);
  await menu.querySelector("button").click();
  assert.equal(add.disabled, true);
  assert.equal(document.activeElement, button("Remove secondary"));
  await submit();
  assert.deepEqual(puts[0][1].connections, ["primary", "secondary"]);
});

test("models page groups compact rows by product name in catalog order", async () => {
  const catalog = { ...componentCatalog, models: [
    { model_ref: "codex/gpt", label: "GPT", provider: "codex", model: "gpt", efforts: ["low", "high"], cost: 2 },
    { model_ref: "claude/opus", label: "Opus 5.5", provider: "claude", model: "claude-opus-5-5",
      efforts: ["low", "medium", "high", "max"], cost: 5 },
    { model_ref: "claude/haiku", label: "Haiku 5.5", provider: "claude", model: "claude-haiku-5-5" },
  ] };
  const main = await mount(renderModels, modelConfig, [], { catalog });
  assert.ok(main.classList.contains("main--split"));
  assert.deepEqual(withClass(listPane(main), "sr-only").map((node) => node.textContent), ["Cost: 2 of 5", "Cost: 5 of 5"]);
  const list = listPane(main);
  assert.deepEqual(list.all("section").map((node) => node.getAttribute("aria-label")), ["Codex", "Claude Code"]);
  const rows = list.all("a");
  assert.deepEqual(rows.map((row) => withClass(row, "row-title")[0].textContent), ["GPT", "Opus 5.5", "Haiku 5.5"]);
  const secondary = withClass(rows[1], "model-secondary")[0];
  const id = withClass(secondary, "model-id")[0];
  assert.ok(id.className.split(" ").includes("mono"));
  assert.equal(id.textContent, "claude-opus-5-5");
  const meta = withClass(secondary, "model-meta")[0];
  assert.equal(withClass(rows[1], "compact-aside").length, 0);
  assert.equal(withClass(meta, "effort-range")[0].textContent, "low–max");
  const cost = withClass(meta, "cost-tier")[0];
  assert.equal(cost.getAttribute("title"), "Cost: 5 of 5");
  assert.equal(withClass(cost, "sr-only")[0].textContent, "Cost: 5 of 5");
  const header = withClass(main, "page-head")[0];
  assert.equal(button("Refresh list", header).textContent, "Refresh list");
  assert.equal(header.all("a").find((node) => node.textContent === "Add model").className, "btn btn-primary");
  await type(control("Search Models", list), "haiku");
  assert.deepEqual(list.all("a").map((row) => withClass(row, "row-title")[0].textContent), ["Haiku 5.5"]);
});

test("model search matches visible labels and model references", async () => {
  const catalog = { ...componentCatalog, models: [
    { model_ref: "claude/claude-fable-5-2", provider: "claude", model: "claude-fable-5-2" },
    ...componentCatalog.models,
  ] };
  const main = await mount(renderModels, modelConfig, [], { catalog });
  const list = listPane(main);
  const search = control("Search Models", list);
  for (const [query, ref] of [
    ["Fable 5.2", "claude/claude-fable-5-2"],
    ["Sol", "openrouter/openai/gpt-x"],
    ["openrouter/openai/gpt-x", "openrouter/openai/gpt-x"],
  ]) {
    await type(search, query);
    assert.deepEqual(list.all("a").map((row) => row.getAttribute("href")), [`#/models/${encodeURIComponent(ref)}`]);
  }
});

const effortGroup = (label) => panel().all("div").find((node) =>
  node.getAttribute("role") === "group" && node.getAttribute("aria-label") === label);

test("model effort buttons can widen a narrowed catalog list and save the provider default", async () => {
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  const ref = "openrouter/openai/gpt-x";
  const narrowed = ["low", "medium"];
  const catalog = { ...componentCatalog, models: [{
    ...componentCatalog.models[0], efforts: narrowed, effort_options: ["low", "medium", "high", "max"],
  }] };
  await mount(renderModels, { models: { [ref]: { effort: "medium", efforts: narrowed } } }, [ref], { catalog });
  const defaults = effortGroup("Default effort");
  const allowed = effortGroup("Allowed efforts");
  assert.deepEqual(defaults.all("button").map((node) => node.textContent), ["Default", "low", "medium", "high", "max"]);
  assert.equal(button("medium", defaults).getAttribute("aria-pressed"), "true");
  assert.deepEqual(allowed.all("button").map((node) => node.getAttribute("aria-pressed")), ["true", "true", "false", "false"]);
  assert.equal(button("Save").disabled, true);
  await button("Default", defaults).click();
  assert.equal(button("Default", defaults).getAttribute("aria-pressed"), "true");
  assert.equal(button("medium", defaults).getAttribute("aria-pressed"), "false");
  await submit();
  assert.equal(puts[0][1].effort, null);
  assert.deepEqual(puts[0][1].efforts, narrowed);
  await button("high", allowed).click();
  assert.equal(button("high", allowed).getAttribute("aria-pressed"), "true");
  await submit();
  assert.deepEqual(puts[1][1].efforts, ["low", "medium", "high"]);
});

test("ACP model efforts appear in both Models editor controls and can be saved", async () => {
  const ref = "agy/sample";
  const catalog = { ...componentCatalog, models: [{
    model_ref: ref, provider: "agy", driver: "acp", efforts: ["quick", "think"],
  }] };
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  await mount(renderModels, {}, [ref], { catalog });
  const defaults = effortGroup("Default effort");
  const allowed = effortGroup("Allowed efforts");
  assert.deepEqual(defaults.all("button").map((node) => node.textContent), ["Default", "quick", "think"]);
  assert.deepEqual(allowed.all("button").map((node) => node.textContent), ["quick", "think"]);
  await button("think", defaults).click();
  await button("quick", allowed).click();
  await submit();
  assert.equal(puts[0][1].effort, "think");
  assert.deepEqual(puts[0][1].efforts, ["think"]);
});

test("the empty effort hint distinguishes an existing ACP model from a new model", async () => {
  const ref = "agy/sample";
  const catalog = { ...componentCatalog, models: [{
    model_ref: ref, provider: "agy", driver: "acp", efforts: [], effort_options: [],
  }] };
  await mount(renderModels, {}, [ref], { catalog });
  assert.equal(effortGroup("Allowed efforts").all("button").length, 0);
  assert.match(panel().textContent, /The agent has not reported effort levels yet\./);

  await mount(renderModels, {}, ["new"], { catalog });
  assert.match(panel().textContent, /Choose the effort steps after the model is saved\./);
});

test("restoring an allowed effort leaves the model editor clean", async () => {
  await mount(renderModels, modelConfig, ["openrouter/openai/gpt-x"]);
  const chip = button("low", effortGroup("Allowed efforts"));
  assert.equal(chip.getAttribute("aria-pressed"), "true");
  await chip.click();
  await flush();
  assert.equal(chip.getAttribute("aria-pressed"), "false");
  assert.equal(button("Save").disabled, false);
  assert.equal(isPeekDirty(), true);
  await chip.click();
  await flush();
  assert.equal(chip.getAttribute("aria-pressed"), "true");
  assert.equal(button("Save").disabled, true);
  assert.equal(isPeekDirty(), false);
  assert.equal(await confirmDiscardChanges(), true);
});

test("choosing a default effort replaces the unavailable saved effort and removes its hint", async () => {
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  const ref = "openrouter/openai/gpt-x";
  await mount(renderModels, { models: { [ref]: { effort: "legacy" } } }, [ref]);
  const defaults = effortGroup("Default effort");
  assert.match(panel().textContent, /Saved effort: legacy \(currently unavailable\)/);
  await button("low", defaults).click();
  assert.doesNotMatch(panel().textContent, /Saved effort: legacy/);
  await submit();
  assert.equal(puts[0][1].effort, "low");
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
  assert.ok(panel().all("h3").some((node) => node.textContent === "When it hands work off"));
  await type(control("Description"), "Dev tools v2");
  await button("Read only", toolsetGroup("Default approval")).fire("click");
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

test("place editor lays out Starts in and Workspaces with their hints", async () => {
  await mount(renderPlaces, { places: { demo: { on: "host", cwd: "/work" } } }, ["demo"], { children: [{ name: "win" }] });
  assert.ok(withClass(panel(), "prop-rows").length);
  const labels = withClass(panel(), "prop-label");
  assert.deepEqual(labels.map((node) => node.textContent), ["Machine", "Isolation", "Starts in", "Workspaces"]);
  assert.equal(control("Starts in").value, "/work");
  const values = withClass(panel(), "prop-value");
  assert.match(values[2].textContent, /default folder.*compose aliases/i);
  assert.match(values[3].textContent, /may use and browse.*Empty leaves them unlimited/i);
  const isolation = control("Isolation").parent;
  for (const [machine, hidden] of [["child:win", true], ["host", false]]) {
    control("Machine").value = machine;
    await control("Machine").fire("change");
    assert.equal(labels[1].hidden, hidden);
    assert.equal(isolation.hidden, hidden);
  }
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
  const header = panel().all("form")[0].children[0];
  assert.equal(header.className, "editor-header");
  button("Save", header);
  assert.equal(control("Description", header).tag, "textarea");
  assert.equal(withClass(panel(), "form-actions").length, 0);
  const machine = control("Machine");
  assert.equal(machine.value, "child:win");
  const isolation = control("Isolation");
  assert.equal(isolation.parent.hidden, true, "a child machine has no isolation choice");
  await editAndRevertDescription(header);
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

const keydown = (name) => ({ key: name, preventDefault() {}, stopPropagation() {} });
// Save is disabled until something changes, so a test that saves an untouched form first edits and reverts a field.
const editAndRevertDescription = async (rootNode = panel()) => {
  const description = control("Description", rootNode);
  await type(description, "x");
  await type(description, "");
};
const withClass = (rootNode, name) => {
  const found = [];
  const walk = (node) => {
    if (String(node.className ?? "").split(" ").includes(name)) found.push(node);
    node.children.forEach(walk);
  };
  walk(rootNode);
  return found;
};
const placeConfig = {
  places: {
    home: { on: "host", isolation: "isolated", cwd: "/work", roots: ["/work"] },
    "win-work": { on: "child:win", cwd: "C:/work", roots: [] },
  },
};
const folderTree = (calls) => async (place, path = null) => {
  calls.push([place, path]);
  if (path === null) return { path: null, parent: null, directories: [{ name: "work", path: "/work" }], truncated: false };
  if (path === "/work") return { path: "/work", parent: null, directories: [{ name: "api", path: "/work/api" }], truncated: false };
  return { path, parent: "/work", directories: [], truncated: false };
};

test("place roots: Browse… narrows a root through the place's folder API", async () => {
  const puts = [];
  const calls = [];
  api.putPlace = async (...args) => puts.push(args);
  api.placeFolders = folderTree(calls);

  await mount(renderPlaces, placeConfig, ["home"]);
  assert.equal(buttonsNamed("Browse…").length, 1, "the host place can browse");
  buttonsNamed("Browse…")[0].click();
  await flush();
  const dialog = document.body.querySelector("dialog");
  button("api", dialog).click();
  await flush();
  button("Choose this folder", dialog).click();
  await flush();
  button("+ Add folder").click();
  await submit();
  assert.deepEqual(calls, [["home", "/work"], ["home", "/work/api"]], "the picker opens at the typed root");
  assert.deepEqual(puts.at(-1), ["home", { on: "host", isolation: "isolated", cwd: "/work", roots: ["/work/api"], description: null }],
    "the chosen folder replaces the root and the empty row is dropped");
});

test("place roots: the folder picker keeps the shared picker's keyboard, status and layout", async () => {
  const calls = [];
  api.placeFolders = async (place, path = null) => {
    calls.push([place, path]);
    if (path === "/work") return { path, parent: null, directories: [{ name: "api", path: "/work/api" }, { name: "web", path: "/work/web" }], truncated: true };
    return { path, parent: "/work", directories: [], truncated: false };
  };
  const main = await mount(renderPlaces, placeConfig, ["home"]);
  const browse = buttonsNamed("Browse…")[0];
  assert.equal(browse.getAttribute("aria-label"), "Browse server paths for Workspace folder 1", "the host's Browse names where the folders are");
  const workspaces = withClass(panel(), "place-workspaces")[0];
  assert.ok(workspaces.all("input").includes(control("Workspace folder 1")));
  const row = withClass(panel(), "path-picker-row")[0];
  assert.equal(row.children.length, 2, "a row keeps the two-column grid: picker and Remove");
  assert.equal(row.children[1].textContent, "Remove");

  let pending;
  const gate = new Promise((resolve) => { pending = resolve; });
  const original = api.placeFolders;
  api.placeFolders = async (...args) => { await gate; return original(...args); };
  await browse.fire("click");
  assert.equal(browse.getAttribute("aria-expanded"), "true");
  const dialog = document.body.querySelector("dialog");
  assert.match(dialog.textContent, /Loading…/);
  pending();
  await flush();
  assert.equal(document.activeElement, dialog.querySelector("input"), "focus moves into the browser");
  assert.match(dialog.textContent, /truncated/i, "a truncated listing says so");
  const section = dialog.querySelector("section");
  button("Roots", dialog).focus();
  await section.fire("keydown", keydown("ArrowDown"));
  assert.equal(document.activeElement, button("api", dialog));
  await section.fire("keydown", keydown("ArrowDown"));
  assert.equal(document.activeElement, button("web", dialog));
  await button("web", dialog).fire("click");
  assert.match(dialog.textContent, /No folders here\./);
  await dialog.fire("keydown", keydown("Escape"));
  assert.equal(dialog.isConnected, false);
  assert.equal(browse.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, browse);
  await browse.fire("click");
  await flush();
  const reopened = document.body.querySelector("dialog");
  assert.notEqual(reopened, dialog);
  await button("Cancel", reopened).fire("click");
  assert.ok(main.isConnected);
});

test("place roots: a child place with browse child offers Browse…, one that cannot browse says why", async () => {
  api.placeFolders = folderTree([]);
  const withBrowse = (browse) => ({
    ...componentCatalog,
    places: [{ name: "win-work", on: "child:win", cwd: "C:/work", roots: ["C:/work"], browse }],
  });
  const config = { places: { "win-work": { on: "child:win", cwd: "C:/work", roots: ["C:/work"] } } };
  await mount(renderPlaces, config, ["win-work"], { catalog: withBrowse("child") });
  assert.equal(buttonsNamed("Browse…").length, 1, "a child that can list folders offers Browse…");

  await mount(renderPlaces, config, ["win-work"], { catalog: withBrowse("child_offline") });
  assert.equal(buttonsNamed("Browse…").length, 0);
  assert.match(panel().textContent, /Child is offline/, "the reason is shown as a hint");
  assert.equal(buttonsNamed("+ Add folder").length, 1);

  await mount(renderPlaces, placeConfig, ["win-work"]);
  assert.equal(buttonsNamed("Browse…").length, 0, "a place that cannot browse offers no folder picker");
  assert.equal(buttonsNamed("+ Add folder").length, 1);
});

test("places page: a failed children request is shown with the server's text and the form stays usable", async () => {
  const puts = [];
  api.putPlace = async (...args) => puts.push(args);
  await mount(renderPlaces, placeConfig, ["home"]);
  api.children = async () => { throw new Error("children are unavailable: 503"); };
  const main = el("main");
  document.body.replaceChildren(main);
  destroyPeek();
  await renderPlaces(main, { config: placeConfig, rest: ["home"], refresh: async () => {}, notice: null });
  assert.match(document.body.textContent, /children are unavailable: 503/);
  assert.equal(control("Machine").value, "host", "the machine choice still offers Host");
  await editAndRevertDescription();
  await submit();
  assert.equal(puts.length, 1);
});

test("component pages: a catalog failure shows the notice and keeps the form usable", async () => {
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  destroyPeek();
  api.componentsCatalog = async () => { throw new Error("catalog down: 500"); };
  api.models = async () => ({ models: modelConfig.models });
  api.children = async () => ({ children: [] });
  const main = el("main");
  document.body.replaceChildren(main);
  await renderModels(main, { config: modelConfig, rest: ["openrouter/openai/gpt-x"], refresh: async () => {}, notice: null });
  assert.match(document.body.textContent, /Could not load the component catalog: catalog down: 500/);
  const connections = effortGroup("Preferred connections, in order");
  assert.ok(button("Remove claude-cli", connections));
  assert.equal(button("+ Add connection", connections).disabled, true);
  assert.deepEqual(effortGroup("Default effort").all("button").map((node) => node.textContent), ["Default"]);
  assert.match(panel().textContent, /Used when an alias or turn does not choose an effort/);
  await type(control("Label"), "Sol 2");
  await submit();
  assert.equal(puts.length, 1);
  assert.equal(puts[0][1].effort, "medium", "the saved effort survives without catalog steps");
  assert.deepEqual(puts[0][1].efforts, ["low", "high"]);
  assert.deepEqual(puts[0][1].connections, ["claude-cli"]);
});

test("model places matrix: the server's reason is shown verbatim", async () => {
  await mount(renderModels, modelConfig, ["openrouter/openai/gpt-x"]);
  assert.match(panel().textContent, /no connection for model 'sol' on place 'win'/);
  assert.match(panel().textContent, /via claude-cli/);
});

test("toolset form: empty lists and skills mode can be edited", async () => {
  const puts = await mountToolset({});
  for (const label of ["+ Add prompt", "+ Add skill", "+ Add MCP server", "+ Add alias"]) {
    assert.ok(button(label));
  }
  const advanced = panel().all("details").find((node) => node.all("summary")[0].textContent === "Advanced");
  assert.equal(advanced.getAttribute("open"), null);
  const mode = toolsetGroup("Skills reach it as");
  assert.equal(button("A list to load from", mode).getAttribute("aria-pressed"), "true");
  await button("Full text up front", mode).fire("click");
  await submit();
  assert.equal(puts[0][1].skills_mode, "inline");
});

test("used by: the compose aliases link to their editors through the shared renderer", async () => {
  await mount(renderPlaces, { places: { "win-work": { on: "child:win", roots: [] } } }, ["win-work"]);
  assert.match(panel().textContent, /Used by/);
  assert.ok(panel().all("a").some((link) => link.attributes.href === "#/aliases/reviewer"));
});

// The catalog the alias form reads: presets, surfaces and approval modes, the effort steps by driver, and the names a
// compose alias picks from.
const aliasCatalog = {
  ...componentCatalog,
  surfaces: ["read", "write", "full"],
  approval_modes: ["auto", "client"],
  toolsets: [{ name: "dev" }],
  places: [{ name: "home", on: "host" }, { name: "win-work", on: "child:win" }],
  effort_steps: { claude: ["low", "medium", "high", "max"] },
};
const aliasConfig = {
  connections: { "claude-cli": { driver: "claude", provider: "claude" } },
  models: modelConfig.models,
  toolsets: { dev: {} },
  places: placeConfig.places,
  prompts: {},
  skills: {},
  mcps: {},
  pools: {},
  aliases: {
    plain: { connection: "claude-cli", model: "m", place: "local" },
    reviewer: { compose: { model: "openrouter/openai/gpt-x", toolset: "dev", place: "win-work" }, description: "Reviews", timeout_seconds: 90 },
  },
};
async function mountAlias(config, rest, { catalog = aliasCatalog, children = [], notice = null } = {}) {
  destroyPeek();
  api.componentsCatalog = async () => catalog;
  api.children = async () => ({ children });
  api.models = async () => ({ models: config.models || {} });
  const main = el("main");
  document.body.replaceChildren(main);
  await renderAliases(main, { config, rest, refresh: async () => {}, notice });
  return main;
}

test("alias_form_compose_mode_saves_compose_only: A toolset saves the reference and the shared fields", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  await mountAlias(aliasConfig, ["new"]);
  button("A toolset").click();
  await flush();
  assert.equal(button("A toolset").getAttribute("aria-pressed"), "true");
  assert.equal(hiddenWithin(control("Model")), true, "flat-only controls are hidden in Compose mode");
  await type(control("Name"), "lead");
  assert.equal(composeModel().value, "openrouter/openai/gpt-x");
  pick("Named place", "win-work");
  pick("Toolset", "dev");
  await type(control("Description"), "Lead reviewer");
  await type(control("Time limit (seconds)"), "45");
  await submit();
  assert.deepEqual(writes, [["lead", {
    compose: { model: "openrouter/openai/gpt-x", place: "win-work", toolset: "dev" },
    description: "Lead reviewer",
    timeout_seconds: 45,
    fixed_conversation_key: null,
  }]]);
});

test("compose groups identical model names by provider and saves the selected reference", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  const catalog = { ...aliasCatalog, models: [
    { model_ref: "claude/opus", model: "opus", label: "Claude Opus 5.5", provider: "claude" },
    { model_ref: "antigravity/opus", model: "opus", label: "Claude Opus 5.5", provider: "antigravity" },
  ], combos: [{ name: "fallback" }] };
  const config = { ...aliasConfig, aliases: {
    sample: { compose: { model: "claude/opus", place: "home" } },
  } };
  await mountAlias(config, ["sample"], { catalog });
  assert.equal(buttonsNamed("Model").filter((node) => !hiddenWithin(node)).length, 1);
  assert.ok(hiddenWithin(picker("Connection")));
  assert.equal(composeModel().querySelector("small").textContent, "Claude Code");
  assert.equal(composeModel().getAttribute("title"), "Claude Opus 5.5 · Claude Code");
  composeModel().click();
  const headings = document.body.all("div").filter((node) => node.className === "search-menu-group");
  assert.deepEqual(headings.map((node) => node.textContent), ["Claude Code", "Antigravity", "Combos"]);
  await type(document.body.all("input").find((node) => node.getAttribute("aria-label") === "Search options"), "opus");
  const results = document.body.all("button").filter((node) => node.className.includes("search-option"));
  assert.deepEqual(results.map((node) => node.querySelector("span").textContent), ["Claude Opus 5.5", "Claude Opus 5.5"]);
  results[1].click();
  assert.equal(composeModel().querySelector("small").textContent, "Antigravity");
  assert.equal(composeModel().getAttribute("title"), "Claude Opus 5.5 · Antigravity");
  assert.equal(composeModel().getAttribute("aria-description"), "Claude Opus 5.5, Antigravity");
  await submit();
  assert.deepEqual(writes[0][1].compose, { model: "antigravity/opus", place: "home" });
  assert.equal(writes[0][1].connection, undefined);
});

test("flat alias round-trips a saved connection/model pair absent from the catalog", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  const value = { connection: "retired-cli", model: "m", place: "local", reasoning_effort: "high" };
  const catalog = { ...aliasCatalog, models: [
    { model_ref: "claude/m", model: "m", label: "M", provider: "claude", connection_options: ["claude-cli"] },
  ] };
  await mountAlias({ ...aliasConfig, aliases: { plain: value } }, ["plain"], { catalog });
  assert.equal(buttonsNamed("Model").filter((node) => !hiddenWithin(node))[0].getAttribute("title"), "Other…");
  assert.equal(picker("Connection").value, "retired-cli");
  assert.equal(control("Model").value, "m");
  await type(control("Description"), "Keep routing");
  await submit();
  assert.equal(writes[0][1].connection, value.connection);
  assert.equal(writes[0][1].model, value.model);
  assert.equal(writes[0][1].reasoning_effort, value.reasoning_effort);
});

test("alias_form_flat_mode_saves_the_flat_body_with_the_catalog_preset", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  await mountAlias(aliasConfig, ["plain"]);
  assert.equal(button("Its own list").getAttribute("aria-pressed"), "true");
  assert.ok(button("Default · Auto edit"));
  assert.deepEqual(control("Surface").children.map((option) => option.value), ["read", "write", "full"], "surface choices come from the catalog");
  buttonsNamed("Read only").find((node) => !hiddenWithin(node)).click();
  await submit();
  assert.deepEqual(writes, [["plain", {
    connection: "claude-cli",
    model: "m",
    description: null,
    reasoning_effort: null,
    place: "local",
    surface: "read",
    approval: "auto",
    approval_preset: "read-only",
    cwd: null,
    allow_cwd_override: false,
    cwd_allowed_roots: [],
    prompts: [],
    skills: [],
    skills_mode: "index",
    mcps: [],
    delegates: [],
    timeout_seconds: null,
    fixed_conversation_key: null,
    bare: false,
  }]]);
});

test("alias_form_opens_a_compose_alias_in_compose_mode", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  await mountAlias(aliasConfig, ["reviewer"]);
  assert.equal(button("A toolset").getAttribute("aria-pressed"), "true");
  assert.equal(composeModel().value, "openrouter/openai/gpt-x");
  assert.equal(picker("Toolset").value, "dev");
  assert.equal(picker("Named place").value, "win-work");
  const description = control("Description");
  const savedDescription = description.value;
  await type(description, "Updated description");
  await type(description, savedDescription);
  await submit();
  assert.deepEqual(writes, [["reviewer", { compose: { model: "openrouter/openai/gpt-x", place: "win-work", toolset: "dev" }, description: "Reviews", timeout_seconds: 90, fixed_conversation_key: null }]]);
});

test("alias_form_keeps_the_saved_choices_when_the_catalog_fails_to_load", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  destroyPeek();
  api.componentsCatalog = async () => { throw new Error("catalog down: 500"); };
  api.models = async () => ({ models: modelConfig.models });
  api.children = async () => ({ children: [] });
  const main = el("main");
  document.body.replaceChildren(main);
  await renderAliases(main, { config: aliasConfig, rest: ["plain"], refresh: async () => {}, notice: null });
  assert.match(document.body.textContent, /Could not load the component catalog: catalog down: 500/);
  await type(control("Description"), "Updated description");
  await submit();
  assert.equal(writes.at(-1)[1].surface, "read", "the saved surface survives without the catalog");
});

const hiddenWithin = (node) => { for (let n = node; n; n = n.parent) if (n.hidden) return true; return false; };
const formControls = () => ["input", "select", "textarea"].flatMap((tag) => panel().all(tag));

test("alias_form_required_follows_the_mode: a hidden control is never required", async () => {
  // With no offered models a new alias opens on Other…, so the Model field is the one that is required.
  await mountAlias(aliasConfig, ["new"], { catalog: { ...aliasCatalog, models: [] } });
  assert.notEqual(control("Model").getAttribute("required"), null, "Flat requires Model");
  button("A toolset").click();
  await flush();
  const hiddenRequired = formControls().filter((node) => hiddenWithin(node) && node.getAttribute("required") !== null);
  assert.deepEqual(hiddenRequired, [], "the browser would refuse to submit over a hidden required control");
  assert.equal(control("Model").getAttribute("required"), null);
  button("Its own list").click();
  await flush();
  assert.notEqual(control("Model").getAttribute("required"), null, "Model is required again in Flat");
});

test("alias_form_flat_compose_flat_keeps_typed_values and a new alias saves in Flat mode", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  await mountAlias(aliasConfig, ["new"], { catalog: { ...aliasCatalog, models: [] } });
  await type(control("Name"), "fresh");
  await type(control("Model"), "claude-x");
  await type(control("Description"), "Typed");
  button("A toolset").click();
  await flush();
  button("Its own list").click();
  await flush();
  assert.equal(control("Model").value, "claude-x");
  assert.equal(control("Description").value, "Typed");
  await submit();
  assert.equal(writes.length, 1);
  assert.equal(writes[0][0], "fresh");
  assert.equal(writes[0][1].model, "claude-x");
  assert.equal(writes[0][1].description, "Typed");
  assert.equal(writes[0][1].compose, undefined, "a Flat body carries no compose reference");
});

test("alias_form_effort_choices_follow_the_selected_connection", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  const config = {
    ...aliasConfig,
    connections: { "claude-cli": { driver: "claude", provider: "claude" }, "codex-cli": { driver: "codex", provider: "codex" } },
    aliases: { plain: { connection: "claude-cli", model: "m", place: "local", reasoning_effort: "max" } },
  };
  const catalog = { ...aliasCatalog, effort_steps: { claude: ["low", "medium", "high", "max"], codex: ["none", "low", "high"] } };
  await mountAlias(config, ["plain"], { catalog });
  const effortButtons = () => panel().all("div")
    .find((node) => node.getAttribute("aria-label") === "Thinking" && !hiddenWithin(node)).all("button");
  assert.deepEqual(effortButtons().map((option) => option.textContent), ["Default", "Low", "Medium", "High", "Max"]);
  pick("Connection", "codex-cli");
  assert.deepEqual(effortButtons().map((option) => option.textContent), ["Default", "None", "Low", "High", "max (not offered)"]);
  assert.equal(effortButtons().at(-1).getAttribute("aria-pressed"), "true");
  effortButtons().find((node) => node.textContent === "High").click();
  await submit();
  assert.equal(writes.at(-1)[1].reasoning_effort, "high");
});

test("place workspace picker is titled after the place's machine", async () => {
  api.placeFolders = folderTree([]);
  const config = { places: { "win-work": { on: "child:win", cwd: "C:/work", roots: ["C:/work"] } } };
  const catalog = { ...componentCatalog, places: [{ name: "win-work", on: "child:win", cwd: "C:/work", roots: ["C:/work"], browse: "child" }] };
  await mount(renderPlaces, config, ["win-work"], { catalog });
  const browse = button("Browse…");
  assert.equal(browse.getAttribute("aria-label"), "Browse folders on win for Workspace folder 1", "a Child's Browse names its machine");
  await browse.fire("click");
  const dialog = document.body.querySelector("dialog");
  assert.equal(dialog.getAttribute("aria-label"), "Folders on win", "the dialog names the Child");
  await button("Cancel", dialog).fire("click");
});

test("used by: a compose alias counts for prompts through its expanded flat view", () => {
  const config = {
    aliases: {
      plain: { prompts: ["house"] },
      reviewer: { compose: { model: "openrouter/openai/gpt-x", place: "home" }, expanded: { prompts: ["house", "tone"] } },
    },
  };
  assert.deepEqual(usageByRef(config, "prompts").get("house").models, ["plain", "reviewer"]);
  assert.deepEqual(usageByRef(config, "prompts").get("tone").models, ["reviewer"]);
});

// Tags: GET /admin/tags answers `{ tags: { <kind>: { <name>: [tag] } } }`; PUT /admin/tags/{kind}/{name} answers the
// normalized list the server stored, which the field shows as it comes back (no tag rules in the Console).
const tagsAnswer = (tags) => async () => ({ tags });
// The add button reads "Add tags" while the list is empty and "Add tag" once it has tags.
const addTagButton = (rootNode = panel()) => {
  const found = rootNode.all("button").find((node) => ["Add tag", "Add tags"].includes(node.getAttribute("aria-label")));
  assert.ok(found, "Missing the add tag button");
  return found;
};
async function addToolsetTag(value) {
  await addTagButton().fire("click");
  const input = control("New tag");
  await type(input, value);
  await input.fire("keydown", keydown("Enter"));
}

const toolsetOf = (extra = {}) => ({ description: "Dev", prompts: [], mcps: [], skills: [], skills_mode: "index", delegates: [], approval: "", ...extra });
const rowHrefs = (rootNode, prefix) => rootNode.all("a")
  .map((link) => link.attributes.href || "")
  .filter((href) => href.startsWith(prefix) && href !== `${prefix}new`)
  .map((href) => href.slice(prefix.length));

test("tags_field_saves_via_put_tags: the entity is saved first, then its tags go through PUT /admin/tags/{kind}/{name}", async () => {
  const saves = [];
  const refreshes = [];
  api.putToolset = async (name) => saves.push(["toolset", name]);
  api.putTags = async (kind, name, tags) => {
    saves.push(["tags", kind, name, tags]);
    return { tags: tags.map((tag) => tag.toLowerCase()) };
  };
  api.tags = tagsAnswer({ toolset: { dev: ["prod"] } });
  const config = { toolsets: { dev: toolsetOf() }, prompts: {}, mcps: {}, skills: {}, aliases: {} };
  await mount(renderToolsets, config, ["dev"], { refresh: async (options) => refreshes.push(options) });
  assert.match(panel().textContent, /# prod/);
  await addToolsetTag("DB");
  await submit();
  assert.deepEqual(saves, [["toolset", "dev"], ["tags", "toolset", "dev", ["prod", "DB"]]]);
  assert.deepEqual(refreshes, [{ notice: "Saved." }]);
  assert.match(panel().textContent, /# db/);
});

test("tags_unavailable_never_clears_tags: when the tag list failed to load the field is read-only and no tag save is sent", async () => {
  const puts = [];
  api.putToolset = async () => {};
  api.putTags = async (...args) => puts.push(args);
  api.tags = async () => { throw new ApiError(0, "Could not reach the server."); };
  await mount(renderToolsets, { toolsets: { dev: toolsetOf() }, prompts: {}, mcps: {}, skills: {}, aliases: {} }, ["dev"]);
  assert.match(panel().textContent, /Tags could not be loaded: Could not reach the server\./);
  assert.equal(buttonsNamed("Add tag").length, 0, "no tag can be added while the list is unknown");
  await type(control("Description"), "Updated description");
  await submit();
  assert.deepEqual(puts, [], "saving the toolset must not send an empty tag list over the stored one");
});

const listPane = (main) => main.all("nav").find((node) => node.className === "entity-list-pane");
const headings = (main) => listPane(main).all("h3").map((node) => node.textContent);
const toolsetRows = (main) => rowHrefs(listPane(main), "#/toolsets/");
const searchToolsets = (main) => control("Search Toolsets", main);

test("entity_list_filters_and_groups_by_tag: name search retains matching tag sections", async () => {
  api.tags = tagsAnswer({ toolset: { alpha: ["prod", "db"], beta: ["prod"], gamma: [], delta: ["db"] } });
  const config = { toolsets: { alpha: toolsetOf(), beta: toolsetOf(), gamma: toolsetOf(), delta: toolsetOf() } };
  const main = await mount(renderToolsets, config, []);
  assert.deepEqual(headings(main), ["# db", "# prod", "# untagged"]);
  await type(searchToolsets(main), "LPH");
  assert.deepEqual(toolsetRows(main), ["alpha", "alpha"]);
  assert.deepEqual(headings(main), ["# db", "# prod"]);
  await type(searchToolsets(main), "");
  assert.deepEqual(toolsetRows(main), ["alpha", "delta", "alpha", "beta", "gamma"]);
});

const splitFixture = (main, context, options = {}) => entityPage(main, context, {
  route: "entries", title: "Entries", newLabel: "+ New", singular: "entry",
  items: { b: {}, a: {} }, emptyText: "No entries yet.",
  editor: async () => ({ body: el("p", {}, "Editor") }),
  ...options,
});
const renderSplit = (options) => (main, context) => splitFixture(main, context, options);
const detailPane = (main) => main.all("section").find((node) => node.className === "entity-detail-pane");

test("split page lists entries grouped by tag with untagged last", async () => {
  const main = await mount(renderSplit({ tagKind: "entry", tagsByName: { a: ["x"], b: [] } }), {}, []);
  assert.deepEqual(headings(main), ["# x", "# untagged"]);
});

test("split page search filters rows", async () => {
  const main = await mount(renderSplit(), {}, []);
  await type(control("Search Entries", main), "zz");
  assert.match(listPane(main).textContent, /No matches\./);
});

test("split list titles expose the full name and keep the row tooltip", async () => {
  const name = "a-very-long-library-entry-name-that-can-overflow-the-list-pane";
  const main = await mount(renderSplit({ items: { [name]: {} }, row: () => ({ sub: "Entry description" }) }), {}, []);
  const title = withClass(listPane(main), "row-title")[0];
  assert.equal(title.textContent, name);
  assert.equal(title.getAttribute("title"), name);
  assert.equal(title.parentNode.getAttribute("title"), "Entry description");
});

test("compact row status-dot labels stay in the split list pane", async () => {
  const main = await mount(renderSplit({ row: () => ({ dot: { tone: "positive", label: "Ready" } }) }), {}, []);
  const rows = withClass(listPane(main), "compact");
  assert.equal(rows.length, 2);
  for (const row of rows) assert.equal(withClass(row, "sr-only")[0].textContent, "Ready");
});

test("secret picker tracks the full selected value in its title", () => {
  const name = "a-very-long-secret-name-that-can-overflow-the-header-row";
  const button = pickerButton({ label: "Secret", value: "", options: [{ value: name, label: name }], onChange() {} });
  button.setValue(name);
  assert.equal(button.getAttribute("title"), name);
  button.setValue("");
  assert.equal(button.getAttribute("title"), "");
});

test("split page renders the editor inside the detail pane", async () => {
  const main = await mount(renderSplit(), {}, ["a"]);
  assert.equal(detailPane(main).all("aside").length, 1);
  assert.equal(listPane(main).all("a").find((link) => link.textContent === "a").getAttribute("aria-current"), "page");
});

test("split page auto-selects the first entry", async (t) => {
  t.mock.method(globalThis.location, "replace", function (hash) { this.hash = hash; });
  globalThis.matchMedia = (query) => ({ matches: query === "(min-width: 960px)" });
  t.after(() => { delete globalThis.matchMedia; });
  location.hash = "#/entries";
  await mount(renderSplit(), {}, []);
  assert.equal(location.hash, "#/entries/a");
  location.hash = "#/entries";
  await mount(renderSplit({ tagKind: "entry", tagsByName: { a: ["y"], b: ["x"] } }), {}, []);
  assert.equal(location.hash, "#/entries/b");
  location.hash = "#/entries";
  await mount(renderSplit({ autoSelect: false }), {}, []);
  assert.equal(location.hash, "#/entries");
});

test("split list click while dirty asks to discard", async () => {
  const { createRouter } = await load("core/router.js");
  api.tags = tagsAnswer({});
  destroyPeek();
  location.hash = "#/toolsets/a";
  const config = { toolsets: { a: toolsetOf(), b: toolsetOf() } };
  const main = el("main");
  document.body.replaceChildren(main);
  const router = createRouter({
    pages: { toolsets: renderToolsets },
    load: async () => ({}),
    frame: () => ({ main, context: { config } }),
    hooks: { beforeNavigate: () => (isPeekDirty() ? confirmDiscardChanges() : true) },
  });
  await router.render();
  const description = control("Description");
  await type(description, "Unsaved edit");
  const row = listPane(main).all("a").find((link) => link.getAttribute("href") === "#/toolsets/b");
  // The fake DOM only supports bare tag selectors in closest().
  row.closest = (selector) => selector === "a[href]" ? row : null;
  document.body.addEventListener("click", router.onClick, true);
  try {
    await row.fire("click", { bubbles: true, target: row, button: 0, preventDefault() {} });
    const dialog = document.body.all("div").find((node) => node.getAttribute("role") === "alertdialog");
    assert.ok(dialog);
    await button("Keep editing", dialog).fire("click");
    await flush();
    assert.equal(location.hash, "#/toolsets/a");
    assert.equal(control("Description").value, "Unsaved edit");
    assert.ok(isPeekDirty());
  } finally {
    document.body.removeEventListener("click", router.onClick, true);
    destroyPeek();
  }
});

test("split page with no entries shows the empty state and create link", async () => {
  const main = await mount(renderSplit({ items: {} }), {}, []);
  assert.match(listPane(main).textContent, /No entries yet\./);
  assert.ok(listPane(main).all("a").some((link) => link.getAttribute("href") === "#/entries/new"));
  assert.match(detailPane(main).textContent, /Nothing here yet/);
});

test("tag_save_failure_shows_the_server_text_and_keeps_the_entity_saved", async () => {
  const saves = [];
  const refreshes = [];
  api.putToolset = async (name) => saves.push(name);
  api.putTags = async () => { throw new ApiError(422, "tag 'bad tag' is not allowed"); };
  api.tags = tagsAnswer({ toolset: {} });
  await mount(renderToolsets, { toolsets: { dev: toolsetOf() }, prompts: {}, mcps: {}, skills: {}, aliases: {} }, ["dev"],
    { refresh: async (options) => refreshes.push(options) });
  await addToolsetTag("bad tag");
  await submit();
  assert.deepEqual(saves, ["dev"], "the toolset itself was saved");
  assert.match(panel().textContent, /tag 'bad tag' is not allowed/, "the server's text is shown");
  assert.deepEqual(refreshes, [], "the page is not re-rendered, so the tags can be corrected and saved again");
});

test("tags follow a library rename: the entry is renamed first, then its tags are saved under the new name", async () => {
  const calls = [];
  api.libraryList = async () => ({ storage: "postgres", items: {} });
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "managed", description: "Notes", storage: "postgres", exists: true, content: "x" });
  api.putPrompt = async () => {};
  api.renameLibraryEntry = async (kind, from, to) => { calls.push(["rename", kind, from, to]); };
  api.putTags = async (kind, name, tags) => { calls.push(["tags", kind, name, tags]); return { tags }; };
  api.tags = tagsAnswer({ prompt: { notes: ["house"] } });
  await mount(renderPrompts, { prompts: { notes: { description: "Notes" } }, skills: {}, aliases: {} }, ["notes"]);
  await button("⋯").click();
  await button("Rename", document.body).click();
  await type(control("Name"), "house-notes");
  await button("Add tag").click();
  await type(control("New tag"), "review");
  await control("New tag").fire("keydown", keydown("Enter"));
  await submit();
  assert.deepEqual(calls, [
    ["rename", "prompts", "notes", "house-notes"],
    ["tags", "prompt", "house-notes", ["house", "review"]],
  ]);
  assert.equal(location.hash, "#/prompts/house-notes");
});

test("a failed tag save after a rename keeps the new name: the retry does not rename again", async () => {
  const calls = [];
  let failTags = true;
  api.libraryList = async () => ({ storage: "postgres", items: {} });
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "managed", description: "Notes", storage: "postgres", exists: true, content: "x" });
  api.putPrompt = async (name) => { calls.push(["put", name]); };
  api.renameLibraryEntry = async (kind, from, to) => { calls.push(["rename", from, to]); };
  api.putTags = async (kind, name) => {
    calls.push(["tags", name]);
    if (failTags) throw new ApiError(422, "tag 'x' is not allowed");
    return { tags: [] };
  };
  api.tags = tagsAnswer({ prompt: { notes: [] } });
  await mount(renderPrompts, { prompts: { notes: { description: "Notes" } }, skills: {}, aliases: {} }, ["notes"]);
  location.hash = "";
  await button("⋯").click();
  await button("Rename", document.body).click();
  await type(control("Name"), "house-notes");
  await button("+ Tags").click();
  await type(control("New tag"), "x");
  await control("New tag").fire("keydown", keydown("Enter"));
  await submit();
  assert.match(panel().textContent, /tag 'x' is not allowed/);
  failTags = false;
  await submit();
  assert.deepEqual(calls, [
    ["rename", "notes", "house-notes"],
    ["tags", "house-notes"],
    ["tags", "house-notes"],
  ], "the entry is renamed once; the retry saves the tags under the name it already has");
  assert.equal(location.hash, "#/prompts/house-notes", "the retry moves the page to the new name");
});

test("tag_chips_wrap_and_multi_select: each tag gets a coloured heading and shared entries appear twice", async () => {
  const { tagColor } = await load("core/tag-view.js");
  api.tags = tagsAnswer({ toolset: { alpha: ["prod", "db"], beta: ["prod"] } });
  const main = await mount(renderToolsets, { toolsets: { alpha: toolsetOf(), beta: toolsetOf() } }, []);
  assert.deepEqual(headings(main), ["# db", "# prod"]);
  assert.deepEqual(toolsetRows(main), ["alpha", "alpha", "beta"]);
  assert.deepEqual(listPane(main).all("h3").map((node) => node.style.color), [tagColor("db").fg, tagColor("prod").fg]);
});

test("tag_view_survives_opening_an_entry: search survives opening and closing the editor", async () => {
  api.tags = tagsAnswer({ toolset: { alpha: ["db"], beta: ["prod"] } });
  const config = { toolsets: { alpha: toolsetOf(), beta: toolsetOf() } };
  let main = await mount(renderToolsets, config, []);
  await type(searchToolsets(main), "BET");
  for (const rest of [["beta"], []]) {
    main = await mount(renderToolsets, config, rest);
    assert.deepEqual(toolsetRows(main), ["beta"]);
    assert.deepEqual(headings(main), ["# prod"]);
    assert.equal(searchToolsets(main).value, "BET");
  }
});

test("list_scroll_survives_selecting_an_entry: the list keeps its position when the page is drawn again", async () => {
  api.tags = tagsAnswer({});
  const config = { toolsets: { alpha: toolsetOf(), beta: toolsetOf(), gamma: toolsetOf() } };
  let main = await mount(renderToolsets, config, ["alpha"]);
  listPane(main).scrollTop = 180;
  await listPane(main).fire("scroll");
  main = await mount(renderToolsets, config, ["gamma"]);
  assert.equal(listPane(main).scrollTop, 180, "opening another entry keeps the list where it was");
  main = await mount(renderPlaces, { places: { host: { on: "host" } } }, ["host"]);
  assert.equal(listPane(main).scrollTop, 0, "another page's list starts at the top");
  main = await mount(renderToolsets, config, []);
  assert.equal(listPane(main).scrollTop, 180, "closing the editor keeps the list where it was");
});

test("selecting_another_entry_keeps_the_header_and_list: only the selection and the editor change", async () => {
  api.tags = tagsAnswer({});
  const config = { toolsets: { alpha: toolsetOf(), beta: toolsetOf({ description: "Beta" }) } };
  destroyPeek();
  const main = el("main");
  document.body.replaceChildren(main);
  const drawn = await renderToolsets(main, { config, rest: ["alpha"], refresh: async () => {} });
  assert.equal(typeof drawn.select, "function", "a list page hands the router its select");
  const header = main.all("h1")[0];
  const pane = listPane(main);
  const current = () => pane.all("a").filter((link) => link.getAttribute("aria-current") === "page")
    .map((link) => link.getAttribute("href"));
  const editorNames = () => main.all("h2").filter((node) => node.className.includes("editor-name"))
    .map((node) => node.textContent);
  assert.deepEqual(current(), ["#/toolsets/alpha"]);
  assert.equal(await drawn.select({ config, rest: ["beta"] }), true);
  assert.equal(main.all("h1")[0], header, "the page header is the same node");
  assert.equal(main.all("h1").length, 1);
  assert.equal(listPane(main), pane, "the list is the same node");
  assert.deepEqual(current(), ["#/toolsets/beta"]);
  assert.deepEqual(editorNames(), ["beta"], "the editor shows the new entry");

  assert.equal(await drawn.select({ config, rest: ["alpha"], isCurrent: () => false }), true);
  assert.deepEqual(editorNames(), ["beta"], "a navigation that was overtaken changes nothing");

  const grown = { toolsets: { ...config.toolsets, gamma: toolsetOf() } };
  assert.equal(await drawn.select({ config: grown, rest: ["gamma"] }), false, "a changed list asks to be drawn again");
});

test("a_slow_entry_keeps_the_previous_editor_until_it_is_ready", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  destroyPeek();
  const main = el("main");
  document.body.replaceChildren(main);
  const config = { things: { a: {}, b: {}, c: {} } };
  const waiting = {};
  const editor = ({ name }) => (name === "a"
    ? { body: el("p", {}, "editor a") }
    : new Promise((resolve) => { waiting[name] = resolve; }));
  const page = await entityPage(main, { config, rest: ["a"] }, {
    route: "things", title: "Things", newLabel: "New thing", singular: "thing", items: config.things,
    emptyText: "None.", showLoading: true, editor,
  });
  const peekText = () => main.all("aside").map((node) => node.textContent).join("");
  assert.match(peekText(), /editor a/);

  const toB = page.select({ config, rest: ["b"] });
  await flush();
  assert.match(peekText(), /editor a/, "the previous editor stays while the next one loads");
  t.mock.timers.tick(300);
  assert.match(peekText(), /Loading…/, "a slow entry says it is loading");
  assert.equal(main.all("header").find((node) => node.className === "peek-head").hidden, true,
    "the loading panel hides the small title, like the editor it becomes");
  const toC = page.select({ config, rest: ["c"] });
  waiting.c({ body: el("p", {}, "editor c") });
  await toC;
  waiting.b({ body: el("p", {}, "editor b") });
  await toB;
  assert.match(peekText(), /editor c/, "an entry selected earlier does not replace a later one");
  assert.doesNotMatch(peekText(), /editor b/);
  destroyPeek();
});

test("a_saved_filter_without_tags_resets: grouping disappears when tags are removed and search still works", async () => {
  api.tags = tagsAnswer({ toolset: { alpha: ["prod"], beta: [] } });
  const config = { toolsets: { alpha: toolsetOf(), beta: toolsetOf() } };
  let main = await mount(renderToolsets, config, []);
  await type(searchToolsets(main), "alpha");
  api.tags = tagsAnswer({ toolset: { alpha: [], beta: [] } });
  main = await mount(renderToolsets, config, []);
  assert.deepEqual(headings(main), []);
  assert.deepEqual(toolsetRows(main), ["alpha"]);
  await type(searchToolsets(main), "");
  assert.deepEqual(toolsetRows(main), ["alpha", "beta"]);
});

test("alias tags are in the header and save after the alias", async () => {
  const calls = [];
  api.putAlias = async (name) => calls.push(["alias", name]);
  api.putTags = async (kind, name, tags) => { calls.push(["tags", kind, name, tags]); return { tags }; };
  api.tags = tagsAnswer({ alias: { plain: ["fast"], reviewer: ["slow"] } });
  const add = async (tag) => {
    addTagButton().click();
    const input = control("New tag");
    input.value = tag;
    await input.fire("keydown", keydown("Enter"));
  };
  await mountAlias(aliasConfig, ["new"]);
  const tagGroup = () => panel().all("div").find((node) => node.getAttribute("aria-label") === "Tags");
  assert.equal(tagGroup().textContent, "+ Tags");
  await type(control("Name"), "fresh");
  control("Model").value = "m";
  await add("new");
  await submit();
  assert.deepEqual(calls, [["alias", "fresh"], ["tags", "alias", "fresh", ["new"]]]);
  calls.length = 0;
  await mountAlias(aliasConfig, ["plain"]);
  assert.match(tagGroup().textContent, /fast/);
  await add("x");
  await submit();
  assert.deepEqual(calls.at(-1), ["tags", "alias", "plain", ["fast", "x"]]);
});

test("toolset_editor_saves_team_frame", async () => {
  const team = { models: ["openrouter/openai/gpt-x"], toolsets: ["dev"], places: ["home"], max_approval: "ask-all" };
  const puts = [];
  api.putToolset = async (...args) => puts.push(args);
  await mount(renderToolsets, { toolsets: { dev: { team } } }, ["dev"], {
    catalog: { ...componentCatalog, toolsets: [{ name: "dev" }] },
  });
  assert.ok(panel().all("button").some((node) => node.getAttribute("aria-label") === "Remove openrouter/openai/gpt-x"));
  await button("+ Add place").fire("click");
  const menu = withClass(document.body, "search-menu")[0];
  const win = menu.all("button").find((node) => node.querySelector("span")?.textContent === "win-work");
  assert.ok(win);
  await win.fire("click");
  await document.fire("keydown", keydown("Escape"));
  await button("Read only", toolsetGroup("Approval up to")).fire("click");
  await submit();
  assert.deepEqual(puts[0][1].team, { ...team, places: ["home", "win-work"], max_approval: "read-only" });
  await teamSwitch().fire("click");
  await submit();
  assert.equal(Object.hasOwn(puts[1][1], "team"), false);
});

test("toolset_editor_saves_background_settings", async () => {
  const puts = [];
  api.putToolset = async (...args) => puts.push(args);
  await mount(renderToolsets, {
    toolsets: {
      dev: { background: { auto_wake: 15, timeout_minutes: 90 } },
    },
  }, ["dev"]);
  assert.equal(control("Auto-wake turns").value, "15");
  assert.equal(control("Child timeout (minutes)").value, "90");
  const wake = control("Auto-wake turns");
  const timeout = control("Child timeout (minutes)");
  assert.deepEqual([wake.attributes.min, wake.attributes.max, wake.attributes.placeholder], ["0", "200", "30"]);
  assert.deepEqual([timeout.attributes.min, timeout.attributes.max, timeout.attributes.placeholder], ["1", "1440", "60"]);

  await type(control("Auto-wake turns"), "0");
  await type(control("Child timeout (minutes)"), "120");
  await submit();
  assert.deepEqual(puts[0][1].background, { auto_wake: 0, timeout_minutes: 120 });

  // Clearing both fields omits background so server defaults apply
  await type(control("Auto-wake turns"), "");
  await type(control("Child timeout (minutes)"), "");
  await submit();
  assert.equal(Object.hasOwn(puts[1][1], "background"), false);
});

test("toolset_editor_round_trip_keeps_a_legacy_toolset_without_background", async () => {
  const puts = [];
  api.putToolset = async (...args) => puts.push(args);
  await mount(renderToolsets, { toolsets: { dev: {} } }, ["dev"]);
  assert.equal(control("Auto-wake turns").value, "");
  assert.equal(control("Child timeout (minutes)").value, "");
  await type(control("Description"), "Updated description");
  await submit();
  assert.equal(puts.length, 1);
  assert.equal(Object.hasOwn(puts[0][1], "background"), false, "an untouched legacy toolset must not gain a background key");
});

test("model_editor_saves_cost", async () => {
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  await mount(renderModels, { models: { ["openrouter/openai/gpt-x"]: { ...modelConfig.models["openrouter/openai/gpt-x"], cost: "medium" } } }, ["openrouter/openai/gpt-x"], {
    catalog: {
      ...componentCatalog, costs: [1, 2, 3, 4, 5],
      models: [{ ...componentCatalog.models[0], price: { input: 1, output: 5 }, cost: 3 }],
    },
  });
  assert.deepEqual(control("Cost").children.map((option) => option.value), ["", "1", "2", "3", "4", "5"]);
  assert.deepEqual(control("Cost").children.map((option) => option.textContent).slice(1, 3), ["1 · cheapest", "2"]);
  assert.equal(control("Cost").children.at(-1).textContent, "5 · most expensive");
  assert.equal(control("Cost").children[0].textContent, "$$ (auto)");
  assert.equal(control("Cost").value, "3", "a saved legacy word shows as its tier");
  await type(control("Cost"), "5");
  await submit();
  assert.equal(puts[0][1].cost, 5);
  await type(control("Cost"), "");
  await submit();
  assert.equal(puts[1][1].cost, undefined);
});

test("model_editor_saves_both_prices_or_neither", async () => {
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  const catalog = { ...componentCatalog, costs: [1, 2, 3, 4, 5], models: componentCatalog.models.map((model) => ({ ...model, price: { input: 2, output: 10 } })) };
  await mount(renderModels, modelConfig, ["openrouter/openai/gpt-x"], { catalog });
  const cost = control("Cost");
  assert.equal(cost.value, "");
  assert.equal(cost.children[0].textContent, "$$$ (auto)");
  assert.match(panel().textContent, /Auto follows the output price\./);
  assert.equal(control("Input price").getAttribute("placeholder"), "2", "the price in effect shows through");
  assert.equal(control("Output price").getAttribute("placeholder"), "10");
  assert.equal(panel().all("div").some((node) => node.getAttribute("aria-label") === "Price, USD per 1M tokens"), false, "the price is two top-level rows");
  assert.match(panel().textContent, /USD per 1M tokens/);
  await type(control("Description"), "Keep the bundled price.");
  await submit();
  assert.equal(Object.hasOwn(puts[0][1], "price"), false);
  assert.equal(Object.hasOwn(puts[0][1], "cost"), false);
  await type(control("Input price"), "1.5");
  await submit();
  assert.equal(puts.length, 1, "one price without the other is not saved");
  assert.match(panel().textContent, /Set both the input and the output price/);
  await type(control("Output price"), "30");
  assert.equal(cost.children[0].textContent, "$$$$ (auto)");
  assert.equal(cost.value, "");
  await submit();
  assert.deepEqual(puts[1][1].price, { input: 1.5, output: 30 });
  assert.equal(Object.hasOwn(puts[1][1], "cost"), false);
});

test("model_editor_offers_only_auto_without_catalog_costs", async () => {
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  await mount(renderModels, { models: { ["openrouter/openai/gpt-x"]: { ...modelConfig.models["openrouter/openai/gpt-x"], cost: "medium" } } }, ["openrouter/openai/gpt-x"]);
  const cost = control("Cost");
  assert.deepEqual(cost.children.map((option) => option.textContent), ["Auto"]);
  assert.equal(cost.disabled, true);
  await type(control("Label"), "Sol");
  await submit();
  assert.equal(puts[0][1].cost, "medium");
});

test("automatic cost shows the bundled tier when its model has no output price", async () => {
  const ref = "openrouter/openai/gpt-x";
  const model = { ...componentCatalog.models[0], cost: 4, price: null };
  const catalog = { ...componentCatalog, costs: [1, 2, 3, 4, 5], models: [model] };
  await mount(renderModels, {}, [ref], { catalog });
  const cost = control("Cost");
  assert.equal(cost.children[0].textContent, "$$$$ (auto)");
  assert.equal(cost.value, "");
  await type(control("Output price"), "1");
  assert.equal(cost.children[0].textContent, "$ (auto)");
  await mount(renderModels, { models: { [ref]: { cost: 2 } } }, [ref], {
    catalog: { ...catalog, models: [{ ...model, cost: 2 }] },
  });
  assert.equal(control("Cost").children[0].textContent, "Auto");
  assert.equal(control("Cost").value, "2");
});

test("alias_editor_prefills_compose_from_hash", async () => {
  const compose = { model: "openrouter/openai/gpt-x", toolset: "dev", place: "win-work", approval: "ask-all" };
  const puts = [];
  api.putAlias = async (...args) => puts.push(args);
  await mount(renderAliases, {}, ["new"], { query: new URLSearchParams({ compose: JSON.stringify({ ...compose, effort: "high" }) }) });
  assert.equal(composeModel().value, "openrouter/openai/gpt-x");
  assert.equal(picker("Toolset").value, "dev");
  assert.equal(picker("Named place").value, "win-work");
  assert.ok(buttonsNamed("Ask all").some((node) => !hiddenWithin(node) && node.getAttribute("aria-pressed") === "true"));
  assert.equal(hiddenWithin(picker("Named place")), false);
  await type(control("Name"), "delegated-reviewer");
  await submit();
  assert.deepEqual(puts.map(([name, body]) => [name, body.compose]), [["delegated-reviewer", { ...compose, effort: "high" }]]);
});

test("add model uses a connected provider and accepts a model ID containing a slash", async () => {
  const puts = [];
  api.putModel = async (...args) => puts.push(args);
  await mount(renderModels, {
    connections: { router: { provider: "openrouter" }, native: { driver: "claude" } },
  }, ["new"]);
  const provider = control("Provider");
  const connections = effortGroup("Preferred connections, in order");
  assert.equal(connections.textContent, "Save the model to choose connections.");
  assert.equal(buttonsNamed("+ Add connection", connections).length, 0);
  assert.deepEqual(provider.children.map((option) => option.value), ["openrouter"]);
  provider.value = "openrouter";
  await type(control("Model ID"), "openai/new-model");
  await submit();
  assert.equal(puts[0][0], "openrouter/openai/new-model");
  assert.equal(location.hash, "#/models/openrouter%2Fopenai%2Fnew-model");
});

test("Refresh list handles an unavailable endpoint as a status", async () => {
  api.refreshModels = async () => { throw new ApiError(404, "missing"); };
  const main = await mount(renderModels, modelConfig, []);
  await button("Refresh list", main).fire("click");
  assert.match(main.textContent, /missing/);
  assert.equal(button("Refresh list", main).disabled, false);
});


test("refresh reports counts and per-connection errors after redrawing Models", async () => {
  api.refreshModels = async () => ({ providers: { claude: 4 }, errors: { secondary: "timed out" } });
  const main = await mount(renderModels, modelConfig, [], {
    refresh: async ({ notice }) => {
      main.replaceChildren();
      await renderModels(main, { config: modelConfig, rest: [], notice });
    },
  });
  await button("Refresh list", main).fire("click");
  const notices = withClass(main, "entity-split-notices")[0];
  const status = notices.children.find((node) => node.getAttribute("role") === "status");
  assert.match(status.textContent, /List refreshed · Claude Code: 4 · secondary: timed out/);
  assert.ok(main.children.indexOf(notices) < main.children.indexOf(withClass(main, "entity-split")[0]));
});

test("model editor offers reset for catalog models and delete for config-only models", async () => {
  const ref = "openrouter/openai/gpt-x";
  await mount(renderModels, modelConfig, [ref]);
  await button("⋯").click();
  const reset = button("Reset overrides", document.body);
  await reset.fire("click");
  assert.equal(reset.textContent, "Confirm reset overrides");
  const catalog = { ...componentCatalog, models: [{ ...componentCatalog.models[0], sources: ["config"] }] };
  await mount(renderModels, modelConfig, [ref], { catalog });
  await button("⋯").click();
  assert.ok(button("Delete", document.body));
  await mount(renderModels, {}, [ref]);
  assert.equal(buttonsNamed("⋯").length, 0);
});

test("model editor mounts in the detail pane with a label and mono reference", async () => {
  const ref = "openrouter/openai/gpt-x";
  const main = await mount(renderModels, modelConfig, [ref]);
  const pane = detailPane(main);
  assert.ok(pane.all("form")[0], "the editor form is inside .entity-detail-pane");
  const header = withClass(pane, "editor-header")[0];
  assert.equal(header.all("h2")[0].textContent, "Sol");
  const badge = withClass(header, "model-ref")[0];
  assert.ok(badge.className.split(" ").includes("mono"));
  assert.equal(badge.textContent, ref);
  assert.equal(button("Save", header).textContent, "Save");
  assert.equal(button("⋯", header).textContent, "⋯");
  assert.equal(withClass(document.body, "peek-backdrop").length, 0);
});

test("alias summary includes its compose effort", async () => {
  const reviewer = aliasConfig.aliases.reviewer;
  await mountAlias({ ...aliasConfig, aliases: { reviewer: { ...reviewer, compose: { ...reviewer.compose, effort: "high" } } } }, []);
  const row = document.body.all("a").find((link) => link.getAttribute("href") === "#/aliases/reviewer");
  assert.equal(row.getAttribute("title"), "Reviews");
  assert.match(row.textContent, /Sol High/);
});

const { toolsetBody } = await load("pages/library-components/component-model.js");
const savedToolset = {
  prompts: ["p1", "p2"], skills: ["s"], mcps: ["m"], delegates: ["a"], approval: "full", skills_mode: "inline",
  team: { models: ["x"], toolsets: ["t"], places: ["pl"], max_approval: "edit-auto" },
  background: { auto_wake: 5, timeout_minutes: 30 },
};
const toolsetGroup = (label) => {
  const group = panel().all("div").find((node) => node.getAttribute("role") === "group" && node.getAttribute("aria-label") === label);
  assert.ok(group, `Missing group: ${label}`);
  return group;
};
const teamSwitch = () => {
  const toggle = panel().all("button").find((node) => node.getAttribute("role") === "switch");
  assert.ok(toggle, "Missing team switch");
  return toggle;
};
async function mountToolset(value = savedToolset, { notice } = {}) {
  const puts = [];
  api.putToolset = async (...args) => puts.push(args);
  let tagReads = 0;
  api.tags = async () => {
    tagReads += 1;
    return { tags: { prompt: { p1: ["docs"] } } };
  };
  const main = await mount(renderToolsets, {
    prompts: { p1: { description: "House style" }, p2: {} },
    toolsets: { dev: value },
  }, ["dev"], {
    notice,
    catalog: { ...componentCatalog, presets: [
      ...componentCatalog.presets, { id: "edit-auto-ask", label: "Auto edit, ask for the rest" }, { id: "full", label: "Full" },
    ] },
  });
  assert.equal(tagReads, 1);
  assert.ok(main.all("span").some((node) => node.getAttribute("title") === "Used by 1 alias" && node.textContent === "1 alias"));
  assert.equal(searchToolsets(main).getAttribute("placeholder"), "Search toolsets…");
  assert.equal(control("Description").getAttribute("placeholder"), "Add a description…");
  return puts;
}

test("toolset editor shows the saved notice", async () => {
  await mountToolset(savedToolset, { notice: SAVED });
  assert.match(panel().textContent, /Saved\./);
});

test("toolset preserves approval presets missing from the catalog", async () => {
  const puts = await mountToolset({
    ...savedToolset, approval: "legacy-preset", team: { ...savedToolset.team, max_approval: "legacy-limit" },
  });
  const approval = toolsetGroup("Default approval");
  assert.equal(button("Default", approval).getAttribute("title"), "Default (edit-auto)");
  assert.equal(button("legacy-preset", approval).getAttribute("aria-pressed"), "true");
  assert.equal(button("legacy-limit", toolsetGroup("Approval up to")).getAttribute("aria-pressed"), "true");
  await type(control("Description"), "Updated description");
  await submit();
  assert.equal(puts[0][1].approval, "legacy-preset");
  assert.equal(puts[0][1].team.max_approval, "legacy-limit");
});

test("toolset editor round-trips team and background", async () => {
  const puts = await mountToolset();
  const description = control("Description");
  const savedDescription = description.value;
  await type(description, "Updated description");
  await type(description, savedDescription);
  await submit();
  assert.deepEqual(puts, [["dev", toolsetBody({ ...savedToolset, team: { ...savedToolset.team, enabled: true } })]]);
  assert.equal(withClass(panel(), "editor-header").length, 1);
  assert.equal(withClass(panel(), "peek-head")[0].hidden, true);
  assert.ok(panel().all("a").some((link) => link.getAttribute("href") === "#/aliases/reviewer"));
  await button("+ Add prompt").fire("click");
  const menu = withClass(document.body, "search-menu")[0];
  assert.match(menu.textContent, /# docs.*p1House style/);
  await document.fire("keydown", keydown("Escape"));
});

test("toolset prompts reorder", async () => {
  const puts = await mountToolset();
  await panel().all("button").find((node) => node.getAttribute("aria-label") === "Move p1 down").fire("click");
  await submit();
  assert.deepEqual(puts[0][1].prompts, ["p2", "p1"]);
  assert.match(panel().textContent, /joined in this order/);
});

test("toolset team switch reveals limits", async () => {
  await mountToolset({});
  const approval = toolsetGroup("Approval up to");
  const hidden = (node) => Boolean(node && (node.hidden || hidden(node.parent)));
  assert.equal(hidden(approval), true);
  await teamSwitch().fire("click");
  assert.equal(hidden(approval), false);
});

test("toolset default approval segmented", async () => {
  const puts = await mountToolset();
  for (const label of ["Default approval", "Approval up to"]) {
    const group = toolsetGroup(label);
    assert.deepEqual(group.all("button").map((item) => item.textContent), ["Default", "Read only", "Auto edit", "Ask all", "Auto edit, ask", "Full"]);
    assert.equal(button("Auto edit", group).getAttribute("title"), "Auto edit, no commands");
  }
  await button("Read only", toolsetGroup("Default approval")).fire("click");
  await submit();
  assert.equal(puts[0][1].approval, "read-only");
});

test("toolset team without max_approval round-trips", async () => {
  const { max_approval, ...team } = savedToolset.team;
  const puts = await mountToolset({ ...savedToolset, team });
  const group = toolsetGroup("Approval up to");
  assert.equal(group.all("button").length, 6);
  assert.equal(button("Default", group).getAttribute("aria-pressed"), "true");
  await type(control("Description"), "Updated description");
  await submit();
  assert.deepEqual(puts[0][1].team, team);
});

test("new toolset ignores tags under the reserved route name", async () => {
  api.tags = tagsAnswer({ toolset: { new: ["legacy"] } });
  await mount(renderToolsets, { toolsets: {} }, ["new"]);
  assert.equal(panel().all("div").find((node) => node.getAttribute("aria-label") === "Tags").textContent, "+ Tags");
});

test("alias editor shows the saved notice and the description placeholder", async () => {
  await mountAlias(aliasConfig, ["plain"], { notice: SAVED });
  assert.match(panel().textContent, /Saved\./);
  assert.equal(control("Description").getAttribute("placeholder"), "Add a description…");
});

test("flat alias pickers group resource tags and skills mode still saves the same value", async (t) => {
  const tags = t.mock.method(api, "tags", tagsAnswer({
    prompt: { rules: ["docs"] }, skill: { code: ["work"] }, mcp: { git: ["repo"] }, alias: { reviewer: ["team"] },
  }));
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  await mountAlias({ ...aliasConfig, prompts: { rules: {} }, skills: { code: {} }, mcps: { git: {} } }, ["plain"]);
  assert.equal(tags.mock.callCount(), 1);
  for (const [unit, tag] of [["prompt", "docs"], ["skill", "work"], ["MCP server", "repo"], ["delegate", "team"]]) {
    await button(`+ Add ${unit}`).fire("click");
    assert.match(withClass(document.body, "search-menu")[0].textContent, new RegExp(`# ${tag}`));
    await document.fire("keydown", keydown("Escape"));
  }
  const group = toolsetGroup("Skills mode");
  assert.equal(button("A list to load from", group).getAttribute("aria-pressed"), "true");
  await button("Full text up front", group).fire("click");
  await submit();
  assert.equal(writes[0][1].skills_mode, "inline");
});

test("alias editor round-trips all flat alias values", async () => {
  const value = { connection: "c", model: "m", place: "local", surface: "write", approval: "client",
    approval_preset: "full", cwd: "/srv/w", allow_cwd_override: true, cwd_allowed_roots: ["/srv"],
    prompts: ["p"], skills: ["s"], skills_mode: "inline", mcps: ["x"], delegates: ["d"], bare: true,
    timeout_seconds: 30, fixed_conversation_key: "k", description: "d" };
  const { flatAliasBody } = await load("pages/aliases/alias-model.js");
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  await mountAlias({ ...aliasConfig, aliases: { sample: value } }, ["sample"]);
  const description = control("Description");
  const savedDescription = description.value;
  await type(description, "Updated description");
  await type(description, savedDescription);
  await submit();
  assert.deepEqual(writes, [["sample", flatAliasBody(Object.entries({ ...value, reasoning_effort: null }))]]);
});

test("alias editor round-trips a compose alias with no approval", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  await mountAlias(aliasConfig, ["reviewer"]);
  await type(control("Description"), "Updated description");
  await submit();
  assert.deepEqual(writes[0][1].compose, aliasConfig.aliases.reviewer.compose);
});

test("alias thinking follows the model's offered efforts", async () => {
  const catalog = { ...aliasCatalog, models: [
    { model_ref: "c/m", driver: "claude", efforts: ["low", "high"] },
    { model_ref: "a/m", driver: "acp", efforts: ["quick", "think"] },
    { model_ref: "a/no-efforts", driver: "acp", efforts: [] },
  ], effort_steps: { claude: ["low", "medium", "high", "xhigh", "max"], acp: [] } };
  const compose = { model: "c/m", place: "home" };
  await mountAlias({ ...aliasConfig, aliases: { sample: { compose } } }, ["sample"], { catalog });
  const thinking = () => panel().all("div").find((node) => node.getAttribute("aria-label") === "Thinking" && !hiddenWithin(node));
  const choices = () => thinking().all("button").map((node) => node.textContent.toLowerCase());
  await mountAlias({ ...aliasConfig, aliases: { sample: { compose: { ...compose, model: "a/m" } } } }, ["sample"], { catalog });
  assert.deepEqual(choices(), ["default", "quick", "think"]);
  await mountAlias({ ...aliasConfig, aliases: { sample: { compose: { ...compose, model: "a/no-efforts" } } } }, ["sample"], { catalog });
  assert.equal(thinking(), undefined);
  await mountAlias({ ...aliasConfig, aliases: { sample: { compose } } }, ["sample"], { catalog });
  assert.deepEqual(choices(), ["default", "low", "high"]);
});

test("changing a compose alias to a combo clears its effort", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  const catalog = { ...aliasCatalog, models: [{ model_ref: "c/m", driver: "claude" }], combos: [{ name: "fallback" }] };
  const compose = { model: "c/m", place: "home", effort: "high" };
  await mountAlias({ ...aliasConfig, aliases: { sample: { compose } } }, ["sample"], { catalog });
  assert.equal(button("High").getAttribute("aria-pressed"), "true");
  pick("Model", "fallback");
  assert.ok(panel().all("div").filter((node) => node.getAttribute("aria-label") === "Thinking").every(hiddenWithin));
  await submit();
  assert.deepEqual(writes[0][1].compose, { model: "fallback", place: "home" });
});

test("changing a flat alias model keeps its reasoning effort", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  const plain = { ...aliasConfig.aliases.plain, reasoning_effort: "high" };
  await mountAlias({ ...aliasConfig, aliases: { plain } }, ["plain"]);
  const model = control("Model");
  await type(model, "new-model");
  await model.fire("change", { bubbles: true });
  await submit();
  assert.equal(writes[0][1].model, "new-model");
  assert.equal(writes[0][1].reasoning_effort, "high");
});

test("a flat alias shows and preserves an approval preset missing from the catalog", async () => {
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  const plain = { ...aliasConfig.aliases.plain, approval_preset: "legacy-preset" };
  await mountAlias({ ...aliasConfig, aliases: { plain } }, ["plain"]);
  const preset = button("legacy-preset (not offered)");
  assert.ok(!hiddenWithin(preset));
  assert.equal(preset.getAttribute("aria-pressed"), "true");
  await type(control("Description"), "Updated description");
  await submit();
  assert.equal(writes[0][1].approval_preset, "legacy-preset");
});

test("alias tools-from switches to the flat lists", async () => {
  await mountAlias(aliasConfig, ["reviewer"]);
  const toolsFrom = panel().all("div").find((node) => node.getAttribute("aria-label") === "Tools from");
  assert.deepEqual(toolsFrom.all("button").map((node) => node.textContent), ["A toolset", "Its own list"]);
  button("Its own list").click();
  assert.ok(!hiddenWithin(button("+ Add prompt")));
  assert.ok(hiddenWithin(panel().all("button").find((node) => node.getAttribute("aria-label") === "Toolset")));
});

test("alias uses shows mcp status", async () => {
  const { aliasUses } = await load("pages/aliases/uses.js");
  const args = { toolset: { mcps: ["github"] }, config: {} };
  const status = aliasUses({ ...args, mcpStatus: { items: { github: { state: "connected", tool_count: 12 } } } });
  assert.match(status.textContent, /Connected · 12 tools/);
  for (const entry of [{ state: "unknown" }, undefined, { state: "auth_error" }, { state: "error" }]) {
    const expected = { auth_error: ["Auth error", "negative"], error: ["Error", "warning"] }[entry?.state] ?? ["Not checked", ""];
    const preview = aliasUses({ ...args, mcpStatus: { items: { github: entry } } });
    const chip = preview.all("span").find((node) => node.className.startsWith("state-chip"));
    assert.equal(chip.textContent, expected[0]);
    assert.equal(chip.querySelector("span").className, `dot ${expected[1]}`);
  }
  const unavailable = aliasUses({ ...args, mcpStatus: null });
  assert.ok(!unavailable.all("span").some((node) => (node.className || "").split(" ").includes("dot")));
  assert.doesNotMatch(unavailable.textContent, /Connected|Not checked yet/);
});

test("alias compose preserves unknown choices and explicit null approval without a catalog", async () => {
  const saved = { model: "old/model", place: "old-place", effort: "max", approval: null };
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  await mountAlias({ aliases: { sample: { compose: saved } } }, ["sample"], { catalog: null });
  assert.equal(button("max (not offered)").getAttribute("aria-pressed"), "true");
  await type(control("Description"), "Updated description");
  await submit();
  assert.deepEqual(writes[0][1].compose, saved);
});

test("alias default approval tracks the selected toolset and MCP status is optional", async () => {
  const config = { ...aliasConfig, toolsets: { dev: { approval: "ask-all", mcps: ["github"] }, safe: { approval: "read-only" } } };
  const originalStatus = api.mcpStatus;
  api.mcpStatus = async () => ({ items: { github: { state: "connected", tool_count: 12 } } });
  try {
    await mountAlias(config, ["reviewer"]);
    assert.ok(!hiddenWithin(button("Default · Ask all")));
    assert.match(panel().textContent, /Connected · 12 tools/);
    pick("Toolset", "safe");
    assert.ok(!hiddenWithin(button("Default · Read only")));
    api.mcpStatus = async () => { throw new Error("status unavailable"); };
    await mountAlias(config, ["reviewer"]);
    assert.doesNotMatch(panel().textContent, /Connected|Not checked yet/);
  } finally {
    api.mcpStatus = originalStatus;
  }
});

test("model rows keep a readable tooltip beside their id, effort range and cost", async () => {
  const { modelRow } = await load("pages/models/model-row.js");
  const row = modelRow({ model: "gpt-x", model_ref: "codex/gpt-x", efforts: ["none", "low", "high"], cost: 3 });
  assert.equal(row.tooltip, "gpt-x · none–high · Cost: 3 of 5");
});
