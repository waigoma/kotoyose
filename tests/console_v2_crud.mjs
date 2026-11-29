import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { join } from "node:path";

class Element {
  constructor(tag) {
    this.tag = tag;
    this.attributes = {};
    this.children = [];
    this.listeners = {};
    this.text = "";
    this.value = "";
    this.hidden = false;
    this.disabled = false;
    this.classList = { add() {} };
  }

  get parentNode() { return this.parent; }
  get isConnected() { return this === document.body || Boolean(this.parent?.isConnected); }
  get textContent() { return this.text + this.children.map((child) => child.textContent).join(""); }
  set textContent(text) { this.text = text; this.replaceChildren(); }

  append(...children) {
    const nodes = children.map((child) => child instanceof Element ? child : Object.assign(new Element("#text"), { text: String(child) }));
    for (const child of nodes) child.parent = this;
    this.children.push(...nodes);
  }

  replaceChildren(...children) {
    for (const child of this.children) child.parent = null;
    this.children = [];
    this.append(...children);
  }

  remove() {
    if (!this.parent) return;
    this.parent.children = this.parent.children.filter((child) => child !== this);
    this.parent = null;
  }

  setAttribute(name, value) {
    this.attributes[name] = value;
    if (name === "value") this.value = value;
    if (name === "checked" || name === "hidden" || name === "disabled") this[name] = true;
  }

  getAttribute(name) { return this.attributes[name] ?? null; }
  focus() { document.activeElement = this; }
  addEventListener(name, callback) { (this.listeners[name] ??= []).push(callback); }
  dispatchEvent(event) { return this.fire(event.type, event); }

  async fire(name, event = {}) {
    await Promise.all((this.listeners[name] || []).map((callback) => callback(event)));
    if (event.bubbles) await this.parent?.fire(name, event);
  }

  querySelectorAll(tag) {
    return this.children.flatMap((child) => [
      ...(child.tag === tag ? [child] : []), ...child.querySelectorAll(tag),
    ]);
  }
}

globalThis.Node = Element;
globalThis.document = {
  body: new Element("body"),
  createElement: (tag) => new Element(tag),
  createElementNS: (_ns, tag) => new Element(tag),
  createTextNode: (text) => Object.assign(new Element("#text"), { text }),
  addEventListener() {},
  removeEventListener() {},
  querySelector: () => null,
};
globalThis.window = {};
const load = (module) => import(pathToFileURL(join(process.argv[2] || join(process.cwd(), "assets/console"), "js", module)));
const { api } = await load("api.js");
const { el } = await load("dom.js");
const main = el("main");
document.body.append(main);
const button = (label, root = main) => {
  const result = root.querySelectorAll("button").find((item) => item.textContent === label);
  assert.ok(result, `Missing button: ${label}`);
  return result;
};
const flush = () => new Promise((resolve) => setImmediate(resolve));

globalThis.location = { hash: "#/aliases" };
globalThis.requestAnimationFrame = (callback) => callback();
const { destroyPeek } = await load("peek.js");
const config = {
  connections: { host: { driver: "claude", provider: "claude" } },
  aliases: { sample: { connection: "host", model: "model", description: "example", place: "child:win", surface: "write", approval: "client", cwd: "/workspace", allow_cwd_override: true, cwd_allowed_roots: ["/workspace"], reasoning_effort: "high", timeout_seconds: 60, fixed_conversation_key: "fixed", mcps: ["mcp"], prompts: ["prompt"], skills: ["skill"], delegates: ["other"], bare: true } },
  pools: { sample: { candidates: ["sample"], description: "pool" } },
  prompts: { sample: { path: "/prompt.md", description: "prompt" } },
  skills: { sample: { path: "/SKILL.md", description: "skill" } },
  mcps: { sample: { type: "stdio", command: "mcp-command", args: ["arg"], env: { TOKEN: "secret:token" } } },
};
api.children = async () => ({ children: [{ name: "win", connected: true, state: "online", mcp: [{ name: "child-mcp" }] }] });
api.poolState = async () => ({ pools: { sample: { cooldown_until: "2030-01-01T00:00:00Z", last_error: "rate limit" } } });
for (const [page, singular, exported] of [["aliases", "Alias", "renderAliases"], ["combos", "Pool", "renderCombos"], ["prompts", "Prompt", "renderPrompts"], ["skills", "Skill", "renderSkills"], ["mcps", "Mcp", "renderMcps"]]) {
  const key = page === "combos" ? "pools" : page;
  const writes = [];
  const deletes = [];
  api[`put${singular}`] = async (...args) => writes.push(args);
  api[`delete${singular}`] = async (name) => deletes.push(name);
  const render = (await load(`pages/${page}.js`))[exported];
  const context = { config, rest: ["sample"], refresh: async () => {} };
  main.replaceChildren();
  destroyPeek();
  await render(main, context);
  const panel = document.body.querySelectorAll("aside")[0];
  const form = panel.querySelectorAll("form")[0];
  await form.fire("submit", { preventDefault() {} });
  assert.deepEqual(writes, [["sample", config[key].sample]], `${key} must round trip its native definition`);
  if (key === "mcps") {
    const type = panel.querySelectorAll("select")[0];
    type.value = "http";
    await type.fire("change", { bubbles: true });
    const url = panel.querySelectorAll("input").find((input) => input.parentNode.textContent.startsWith("url"));
    url.value = "https://mcp.invalid";
    await form.fire("submit", { preventDefault() {} });
    assert.deepEqual(writes.at(-1), ["sample", { type: "http", url: "https://mcp.invalid", headers: {} }]);
    const headers = panel.querySelectorAll("textarea").at(-1);
    headers.value = "{";
    await form.fire("submit", { preventDefault() {} });
    assert.equal(writes.length, 2, "Invalid JSON must not be submitted");
  }
  const deletion = button("Delete", panel);
  await deletion.fire("click");
  assert.deepEqual(deletes, []);
  await deletion.fire("click");
  assert.deepEqual(deletes, ["sample"]);
  destroyPeek();
  main.replaceChildren();
  await render(main, { ...context, rest: ["new"] });
  const newPanel = document.body.querySelectorAll("aside")[0];
  const inputs = newPanel.querySelectorAll("input");
  inputs[0].value = "created";
  await newPanel.querySelectorAll("form")[0].fire("submit", { preventDefault() {} });
  assert.equal(writes.at(-1)[0], "created");
}
destroyPeek();
main.replaceChildren();
const { renderChildren } = await load("pages/children.js");
await renderChildren(main, { refresh: async () => {} });
assert.match(main.textContent, /child-mcp/);
assert.doesNotMatch(main.textContent, /\[object Object\]/);
const enrolled = [];
api.enrollChild = async (...args) => { enrolled.push(args); return { code: "one-time" }; };
await button("Issue enrollment code").fire("click");
assert.equal(enrolled.length, 0, "A name is required");
main.querySelectorAll("input")[0].value = "new-child";
await button("Issue enrollment code").fire("click");
assert.deepEqual(enrolled, [["new-child", ""]]);
assert.match(main.textContent, /one-time/);
api.pushChildDeclarations = async (name) => assert.equal(name, "win");
await button("Push declarations").fire("click", { currentTarget: button("Push declarations") });
assert.match(main.textContent, /Declarations sent/);
console.log("Console v2 native CRUD tests passed");
// Native connection auth must preserve env/base_url, with no legacy top-level form keys.
destroyPeek();
main.replaceChildren();
const { connectionForm } = await load("pages/providers/connection-form.js");
const { createDirtyTracker } = await load("peek.js");
const connection = { id: "key", driver: "openai", profile: "openai", on: "child:win", data_policy: "trains", show_quota: true, auth: { kind: "api_key", secret: null, env: "OPENAI_API_KEY", base_url: "https://endpoint.invalid/v1" } };
const connectionWrites = [];
api.putConnection = async (...args) => connectionWrites.push(args);
const connectionNode = connectionForm(connection, false, [], [], async () => {}, createDirtyTracker());
main.append(connectionNode);
await connectionNode.fire("submit", { preventDefault() {} });
assert.deepEqual(connectionWrites, [["key", { driver: "openai", provider: "openai", on: "child:win", data_policy: "training_allowed", show_quota: true, auth: connection.auth }]]);

for (const provider of ["custom-provider", ""]) {
  main.replaceChildren();
  // A raw connection has provider and no Console profile projection.
  const raw = { ...connection, provider };
  delete raw.profile;
  const rawNode = connectionForm(raw, false, [], [], async () => {}, createDirtyTracker());
  main.append(rawNode);
  await rawNode.fire("submit", { preventDefault() {} });
  assert.equal(connectionWrites.at(-1)[1].provider, provider || null);
}

// Running execution polling must advance the sequence and stop on teardown.
main.replaceChildren();
const { renderExecutions } = await load("pages/executions.js");
const running = { id: 1, model: "sample", status: "in_progress", prompt: "hello", response: "", received_at: new Date().toISOString() };
api.sessions = async () => ({ items: [], total: 0 });
api.sessionDetail = async () => ({ turns: [running] });
api.interaction = async () => running;
api.handoffPreview = async () => ({});
const eventQueries = [];
api.interactionEvents = async (id, after = -1) => { eventQueries.push(after); return { events: [{ seq: 2, kind: "thinking", text: "working" }] }; };
const timers = new Map();
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
let timerId = 0;
globalThis.setTimeout = (callback) => { const id = ++timerId; timers.set(id, callback); return id; };
globalThis.clearTimeout = (id) => timers.delete(id);
try {
  const teardown = await renderExecutions(main, { config, rest: ["session", "conversation"], query: new URLSearchParams() });
  await flush();
  assert.deepEqual(eventQueries, [-1, 2]);
  assert.ok(timers.size > 0, "Polling should be scheduled while running");
  teardown();
  assert.equal(timers.size, 0, "Teardown must clear all scheduled polling");
  await flush();
  assert.deepEqual(eventQueries, [-1, 2]);
  destroyPeek();
  main.replaceChildren();
  api.interaction = async () => ({ ...running, status: "completed", response: "final output" });
  const completedTeardown = await renderExecutions(main, { config, rest: ["session", "conversation"], query: new URLSearchParams() });
  await flush();
  assert.equal(timers.size, 0, "Completed executions must not schedule another poll");
  assert.match(document.body.textContent, /final output/);
  completedTeardown();
} finally {
  globalThis.setTimeout = realSetTimeout;
  globalThis.clearTimeout = realClearTimeout;
  destroyPeek();
}
console.log("Console v2 connection and polling tests passed");
