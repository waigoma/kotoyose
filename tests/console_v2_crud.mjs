import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
const load = (module) => import(pathToFileURL(join(process.argv[2] || join(process.cwd(), "assets/console"), "js", module)));
const { api } = await load("core/api.js");
const originalFetch = globalThis.fetch;
const conflictSession = { session_id: "existing-session", status: "awaiting_code" };
globalThis.fetch = async () => ({ ok: false, status: 409, text: async () => JSON.stringify({ detail: "login already in progress", session: conflictSession }) });
try {
  await assert.rejects(api.startConnectionLogin("host"), (error) => {
    assert.equal(error.status, 409);
    assert.deepEqual(error.data.session, conflictSession);
    return true;
  });
} finally {
  globalThis.fetch = originalFetch;
}

const { el } = await load("core/dom.js");
const main = el("main");
document.body.append(main);
const button = (label, root = main) => {
  const result = root.all("button").find((item) => item.textContent === label);
  assert.ok(result, `Missing button: ${label}`);
  return result;
};
const flush = () => new Promise((resolve) => setImmediate(resolve));
const editDescription = async (form, value) => {
  const input = form.all("textarea").find((node) => node.getAttribute("aria-label") === "Description");
  input.value = value;
  await input.fire("input", new Event("input", { bubbles: true }));
};

globalThis.location = { hash: "#/aliases" };
globalThis.requestAnimationFrame = (callback) => callback();
const { destroyPeek } = await load("components/peek.js");
const config = {
  connections: { host: { driver: "claude", provider: "claude" } },
  aliases: { sample: { connection: "host", model: "model", description: "example", place: "child:win", surface: "write", approval: "client", cwd: "/workspace", allow_cwd_override: true, cwd_allowed_roots: ["/workspace"], reasoning_effort: "high", timeout_seconds: 60, fixed_conversation_key: "fixed", mcps: ["mcp"], prompts: ["prompt"], skills: ["skill"], delegates: ["other"], skills_mode: "inline", bare: true } },
  pools: { sample: { candidates: [{ model: "openrouter/openai/gpt-x", effort: "high" }, { model: "claude/sol" }], description: "pool" } },
  prompts: { sample: { path: "/prompt.md", description: "prompt" } },
  skills: { sample: { path: "/SKILL.md", description: "skill" } },
  mcps: { sample: { type: "stdio", command: "mcp-command", args: ["arg"], env: { TOKEN: "secret:token" } } },
};
api.children = async () => ({ children: [{ name: "win", connected: true, state: "online", mcp: [{ name: "child-mcp" }] }] });
api.componentsCatalog = async () => ({ models: [{ model_ref: "openrouter/openai/gpt-x", label: "GPT X", efforts: ["high"] }, { model_ref: "claude/sol", label: "Sol" }] });
api.poolState = async () => ({ pools: { "host|openrouter/openai/gpt-x": { cooldown_until: "2030-01-01T00:00:00Z", last_error: "rate limit" } } });
// Prompts, Skills and MCPs have their own editors; tests/console_library_pages.mjs covers them.
for (const [page, singular, exported] of [["aliases", "Alias", "renderAliases"], ["combos", "Pool", "renderCombos"]]) {
  const key = page === "combos" ? "pools" : page;
  const writes = [];
  const deletes = [];
  api[`put${singular}`] = async (...args) => writes.push(args);
  api[`delete${singular}`] = async (name) => deletes.push(name);
  const render = (await load(`pages/${page}/index.js`))[exported];
  const context = { config, rest: ["sample"], refresh: async () => {} };
  main.replaceChildren();
  destroyPeek();
  await render(main, context);
  const panel = document.body.all("aside")[0];
  const form = panel.all("form")[0];
  const header = form.children[0];
  assert.equal(header.className, "editor-header");
  button("Save", header);
  assert.ok(!form.all("div").some((node) => node.className === "form-actions"));
  // Save stays disabled until a field changes: edit the description and revert it before saving.
  const original = page === "aliases" ? config.aliases.sample.description : config.pools.sample.description;
  await editDescription(form, "Updated");
  await editDescription(form, original);
  await form.fire("submit", { preventDefault() {} });
  assert.deepEqual(writes, [["sample", config[key].sample]], `${key} must round trip its native definition`);
  if (page === "combos") {
    assert.match(main.textContent, /host · GPT X/);
    const cooldown = main.all("a").find((link) => link.textContent.includes("host · GPT X"));
    assert.equal(cooldown.getAttribute("href"), "#/models/openrouter%2Fopenai%2Fgpt-x");
    const down = panel.all("button").find((node) => node.getAttribute("aria-label") === "Move candidate 1 down");
    await down.fire("click");
    await form.fire("submit", { preventDefault() {} });
    assert.deepEqual(writes.at(-1), ["sample", {
      ...config.pools.sample, candidates: [...config.pools.sample.candidates].reverse(),
    }]);
  }
  await button("⋯", header).fire("click");
  const deletion = button("Delete", document.body);
  await deletion.fire("click");
  assert.deepEqual(deletes, []);
  await deletion.fire("click");
  assert.deepEqual(deletes, ["sample"]);
  destroyPeek();
  main.replaceChildren();
  await render(main, { ...context, rest: ["new"] });
  const newPanel = document.body.all("aside")[0];
  const newHeader = newPanel.all("form")[0].children[0];
  button("Create", newHeader);
  newHeader.all("input").find((node) => node.getAttribute("aria-label") === "Name").value = "created";
  await newPanel.all("form")[0].fire("submit", { preventDefault() {} });
  assert.equal(writes.at(-1)[0], "created");
}
destroyPeek();
main.replaceChildren();
const { renderChildren } = await load("pages/children/index.js");
const activeChild = (await api.children()).children[0];
api.children = async () => ({ children: [activeChild, { name: "retired", state: "revoked", revoked: true }] });
let childRefreshes = 0;
await renderChildren(main, { refresh: async () => { childRefreshes += 1; } });
assert.match(main.textContent, /child-mcp/);
assert.doesNotMatch(main.textContent, /\[object Object\]/);
const enrolled = [];
api.enrollChild = async (...args) => { enrolled.push(args); return { code: "one-time" }; };
await button("Issue enrollment code").fire("click");
assert.equal(enrolled.length, 0, "A name is required");
main.all("input")[0].value = "new-child";
await button("Issue enrollment code").fire("click");
assert.deepEqual(enrolled, [["new-child", ""]]);
assert.match(main.textContent, /one-time/);
api.pushChildDeclarations = async (name) => assert.equal(name, "win");
main.replaceChildren();
globalThis.location = { hash: "#/children/win" };
await renderChildren(main, { refresh: async () => {}, rest: ["win"] });
const winPanel = document.body.all("aside")[0];
await button("Push declarations", winPanel).fire("click", { currentTarget: button("Push declarations", winPanel) });
assert.match(winPanel.textContent, /Declarations sent/);
assert.equal(winPanel.all("button").filter((node) => node.textContent === "Push declarations").length, 1);
destroyPeek();
// Details, revoke and delete live in the side peek; actions use a two-step button, not window.confirm.
const childRequests = [];
globalThis.fetch = async (path, init) => {
  childRequests.push([init.method, path]);
  return { ok: true, text: async () => "{}" };
};
globalThis.window.confirm = () => { throw new Error("window.confirm must not be used"); };
try {
  for (const [name, label, confirmLabel, request] of [
    ["retired", "Delete", "Confirm delete", ["DELETE", "/admin/children/retired?purge=1"]],
    ["win", "Revoke", "Confirm revoke", ["DELETE", "/admin/children/win"]],
  ]) {
    destroyPeek();
    main.replaceChildren();
    globalThis.location = { hash: `#/children/${name}` };
    await renderChildren(main, { refresh: async () => { childRefreshes += 1; }, rest: [name] });
    const panel = document.body.all("aside")[0];
    const action = button(label, panel);
    const before = childRequests.length;
    await action.fire("click");
    assert.equal(childRequests.length, before, "first click only arms the button");
    assert.equal(action.textContent, confirmLabel);
    await action.fire("click");
    assert.deepEqual(childRequests.at(-1), request);
    assert.equal(location.hash, "#/children");
  }
} finally {
  globalThis.fetch = originalFetch;
  destroyPeek();
}
// Alias editor: library inputs, skills_mode and list editors round trip through the form controls.
{
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  const { renderAliases } = await load("pages/aliases/index.js");
  main.replaceChildren();
  globalThis.location = { hash: "#/aliases/sample" };
  await renderAliases(main, { config, rest: ["sample"], refresh: async () => {} });
  const panel = document.body.all("aside")[0];
  const text = panel.textContent;
  for (const heading of ["Model", "Runs on", "What it can use", "Advanced"]) assert.ok(text.includes(heading), heading);
  const mode = panel.all("div").find((group) => group.getAttribute("aria-label") === "Skills mode");
  assert.equal(button("Full text up front", mode).getAttribute("aria-pressed"), "true");
  await button("A list to load from", mode).fire("click");
  const staleEffort = panel.all("button").find((node) => node.textContent === "high (not offered)");
  await button("Default", staleEffort.parent).fire("click");
  const rootInputs = () => panel.all("input").filter((input) => /^Allowed root \d+$/.test(input.getAttribute("aria-label") || ""));
  assert.deepEqual(rootInputs().map((input) => input.value), ["/workspace"]);
  await button("Add root", panel).fire("click");
  rootInputs()[1].value = "  /other  ";
  await button("Add root", panel).fire("click");
  assert.equal(rootInputs().length, 3, "an empty row is dropped when saving");
  for (const label of ["Prompts", "Skills", "MCP servers", "Hands work to", "Allowed roots"]) assert.ok(text.includes(label), label);
  await flush();
  await panel.all("form")[0].fire("submit", { preventDefault() {} });
  assert.deepEqual(writes.at(-1), ["sample", { ...config.aliases.sample, skills_mode: "index", reasoning_effort: null, cwd_allowed_roots: ["/workspace", "/other"] }]);
  destroyPeek();
  main.replaceChildren();
  await renderAliases(main, { config, rest: ["sample"], refresh: async () => {} });
  assert.match(main.textContent, /New alias/);
  const aliasRow = main.all("a").find((link) => link.getAttribute("href") === "#/aliases/sample");
  assert.match(aliasRow.textContent, /model/);
  assert.equal(aliasRow.getAttribute("title"), "example");
  assert.doesNotMatch(main.textContent, /New Aliases|Native v2/);
  destroyPeek();
}
// Alias references keep their saved order (prompts are concatenated in it) and can be reordered.
{
  const writes = [];
  api.putAlias = async (...args) => writes.push(args);
  const { renderAliases } = await load("pages/aliases/index.js");
  const ordered = {
    ...config,
    prompts: { "a-override": {}, "m-mid": {}, "z-base": {} },
    aliases: { ordered: { connection: "host", model: "m", prompts: ["z-base", "a-override"], skills: [], mcps: [], delegates: [] } },
  };
  destroyPeek();
  main.replaceChildren();
  await renderAliases(main, { config: ordered, rest: ["ordered"], refresh: async () => {} });
  const panel = document.body.all("aside")[0];
  const form = panel.all("form")[0];
  await editDescription(form, "Ordered prompts");
  await form.fire("submit", { preventDefault() {} });
  assert.deepEqual(writes.at(-1)[1].prompts, ["z-base", "a-override"], "editing the description keeps the prompt order");
  await button("+ Add prompt", panel).fire("click");
  const menu = document.body.all("div").find((node) => node.className.split(" ").includes("search-menu"));
  const middle = menu.all("button").find((node) => node.querySelector("span")?.textContent === "m-mid");
  assert.ok(middle);
  await middle.fire("click");
  await panel.all("button").find((node) => node.attributes["aria-label"] === "Move a-override up").fire("click");
  await flush();
  await form.fire("submit", { preventDefault() {} });
  assert.deepEqual(writes.at(-1)[1].prompts, ["a-override", "z-base", "m-mid"], "ticked last, then moved");
  destroyPeek();
}
console.log("Console v2 native CRUD tests passed");
// Native connection auth must preserve env/base_url, with no legacy top-level form keys.
destroyPeek();
main.replaceChildren();
const { renderProviders } = await load("pages/providers/index.js");
const { connectionProviderId } = await load("components/provider-connections.js");
const connection = { id: "key", driver: "openai", profile: "openai", on: "child:win", data_policy: "trains", show_quota: true, auth: { kind: "api_key", secret: null, env: "OPENAI_API_KEY", base_url: "https://endpoint.invalid/v1" } };
const connectionWrites = [];
api.putConnection = async (...args) => connectionWrites.push(args);
api.machine = api.tools = api.secrets = api.providerDeclarations = async () => ({});
const byLabel = (root, tag, label) => root.all(tag).find((node) => node.getAttribute("aria-label") === label);
const setControl = async (node, value, type = "change") => {
  node.value = value;
  await node.fire(type, new Event(type, { bubbles: true }));
};
async function renderConnectionEditor(existing = null, provider = existing ? connectionProviderId(existing) : "claude") {
  destroyPeek();
  main.replaceChildren();
  const id = existing?.id || "new";
  const rest = [provider, "connection", id];
  location.hash = `#/providers/${rest.join("/")}`;
  api.connections = async () => ({ connections: existing ? [existing] : [] });
  await renderProviders(main, { config, rest, refresh: async () => {} });
  const detail = main.all("section").find((node) => node.className === "entity-detail-pane");
  const submit = button(existing ? "Save" : "Create", detail);
  const form = detail.all("form").find((node) => node.getAttribute("id") === submit.getAttribute("form"));
  assert.ok(form);
  return form;
}
const submit = async (form) => form.fire("submit", { preventDefault() {} });
const setQuota = async (form) => {
  const quota = form.all("input").find((node) => node.getAttribute("type") === "checkbox");
  quota.checked = true;
  await quota.fire("change", new Event("change", { bubbles: true }));
};

const connectionNode = await renderConnectionEditor({ ...connection, show_quota: false });
await setQuota(connectionNode);
await submit(connectionNode);
assert.deepEqual(connectionWrites, [["key", { driver: "openai", provider: "openai", on: "child:win", data_policy: "training_allowed", show_quota: true, auth: connection.auth }]]);

for (const provider of ["custom-provider", ""]) {
  // A raw connection has provider and no Console profile projection.
  const raw = { ...connection, provider, show_quota: false };
  delete raw.profile;
  const form = await renderConnectionEditor(raw);
  await setQuota(form);
  await submit(form);
  assert.equal(connectionWrites.at(-1)[1].provider, provider || null);
}

for (const provider of ["local", "openai"]) {
  const form = await renderConnectionEditor(null, "openai_compat");
  await setControl(byLabel(form, "input", "Provider declaration"), provider, "input");
  await setControl(byLabel(form, "input", "Connection ID"), `new-${provider}`, "input");
  await setControl(byLabel(form, "select", "Authentication"), "api_key");
  await setControl(byLabel(form, "input", "Environment variable"), connection.auth.env, "input");
  await submit(form);
  assert.equal(connectionWrites.at(-1)[1].provider, provider);
  assert.equal(location.hash, `#/providers/openai_compat/connection/new-${provider}`);
}

for (const driver of ["claude", "codex", "acp"]) {
  const form = await renderConnectionEditor();
  await setControl(byLabel(form, "select", "Driver"), driver);
  await setControl(byLabel(form, "select", "Machine"), "isolated");
  const configDir = form.all("input").find((node) => node.value === "~/.local/share/kotoyose/auth/claude-sub");
  assert.ok(configDir, driver);
  await submit(form);
  assert.equal(connectionWrites.at(-1)[1].auth.config_dir, "~/.local/share/kotoyose/auth/claude-sub");
  await setControl(configDir, "", "input");
  await submit(form);
  assert.equal(connectionWrites.at(-1)[1].auth.config_dir, null);
}

{
  const form = await renderConnectionEditor();
  await setControl(byLabel(form, "select", "Machine"), "isolated");
  await setControl(byLabel(form, "input", "Connection ID"), "my-cli", "input");
  await submit(form);
  assert.equal(connectionWrites.at(-1)[1].auth.config_dir, "~/.local/share/kotoyose/auth/my-cli");
}

for (const [isNew, home] of [[false, null], [false, "~/existing"], [true, "~/existing"]]) {
  const form = await renderConnectionEditor(isNew ? null : {
    id: "isolated-cli", driver: "claude", on: "isolated", show_quota: false, auth: { kind: "subscription", home },
  });
  if (isNew) {
    await setControl(byLabel(form, "input", "Home directory"), home, "input");
    await setControl(byLabel(form, "select", "Machine"), "isolated");
  } else {
    await setQuota(form);
  }
  await submit(form);
  assert.deepEqual(connectionWrites.at(-1)[1].auth, { kind: "subscription", config_dir: null, home });
}
destroyPeek();

{
  // The machine of a connection is chosen from this machine and the enrolled Children.
  const { loadMachineChoices } = await load("pages/providers/connection-form.js");
  const { selectInput } = await load("components/form.js");
  const select = selectInput("child:gone", [{ value: "local", label: "This machine" }]);
  await loadMachineChoices(select, async () => ({ children: [
    { name: "win", connected: true }, { name: "mac", connected: false }, { name: "old", revoked: true },
  ] }));
  const options = select.all("option").map((node) => [node.value, node.textContent]);
  assert.deepEqual(options, [
    ["child:gone", "gone (not enrolled)"], ["local", "This machine"], ["isolated", "This machine · isolated login"],
    ["child:win", "win"], ["child:mac", "mac · offline"],
  ]);
  const fallback = selectInput("local", []);
  await loadMachineChoices(fallback, async () => { throw new Error("down"); });
  assert.equal(fallback.value, "local");
}

// Running execution polling must advance the sequence and stop on teardown.
main.replaceChildren();
const { renderExecutions } = await load("pages/executions/index.js");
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

const { connectionLogin } = await load("pages/providers/login-ui.js");
globalThis.setTimeout = (callback, delay) => { assert.equal(delay, 1500); const id = ++timerId; timers.set(id, callback); return id; };
globalThis.clearTimeout = (id) => timers.delete(id);
try {
  const calls = [];
  let successes = 0;
  const conn = { id: "child/login", kind: "subscription", provider: "codex", on: "child:win", state: { child_state: "online" } };
  const device = { session_id: "session/name", flow: "device_code", status: "awaiting_user", url: "https://login.invalid", user_code: "ABCD-1234" };
  api.startConnectionLogin = async (id) => { calls.push(["start", id]); return device; };
  api.pollConnectionLogin = async (...args) => { calls.push(["poll", ...args]); return { ...device, status: "succeeded" }; };
  let widget = connectionLogin(conn, () => { successes++; });
  main.replaceChildren(widget.node);
  await button("Log in").fire("click");
  assert.match(main.textContent, /ABCD-1234/);
  const link = main.all("a")[0];
  assert.equal(link.getAttribute("href"), device.url);
  assert.equal(link.getAttribute("target"), "_blank");
  assert.equal(link.getAttribute("rel"), "noopener noreferrer");
  const tick = async () => { const [id, callback] = timers.entries().next().value; timers.delete(id); await callback(); };
  await tick();
  assert.match(main.textContent, /Signed in/);
  assert.equal(successes, 1);
  assert.equal(timers.size, 0);
  assert.deepEqual(calls, [["start", conn.id], ["poll", conn.id, device.session_id]]);
  widget.teardown();

  api.startConnectionLogin = async () => ({ ...device, flow: "paste_code", status: "awaiting_code", url: "javascript:alert(1)", user_code: null });
  api.pollConnectionLogin = async () => ({ ...device, flow: "paste_code", status: "awaiting_code" });
  const submitted = [];
  api.submitConnectionLoginCode = async (...args) => {
    submitted.push(args);
    if (submitted.length === 1) throw Object.assign(new Error("bad code"), { status: 422 });
    return { ...device, status: "succeeded" };
  };
  widget = connectionLogin({ ...conn, on: "local" });
  main.replaceChildren(widget.node);
  await button("Log in").fire("click");
  assert.equal(main.all("a").length, 0);
  const persistentInput = main.all("input")[0];
  persistentInput.focus();
  persistentInput.value = " invalid ";
  await tick();
  assert.equal(main.all("input")[0], persistentInput);
  assert.equal(document.activeElement, persistentInput);
  assert.equal(persistentInput.value, " invalid ");
  await main.all("form")[0].fire("submit", { preventDefault() {} });
  assert.match(main.textContent, /Invalid code.*bad code/);
  assert.equal(main.all("input")[0].value, "");
  main.all("input")[0].value = " valid ";
  await main.all("form")[0].fire("submit", { preventDefault() {} });
  assert.deepEqual(submitted, [[conn.id, device.session_id, "invalid"], [conn.id, device.session_id, "valid"]]);
  assert.equal(timers.size, 0);
  widget.teardown();

  api.cancelConnectionLogin = async (...args) => { calls.push(["DELETE", ...args]); return { status: "cancelled" }; };
  widget = connectionLogin(conn);
  main.replaceChildren(widget.node);
  await button("Log in").fire("click");
  await button("Cancel").fire("click");
  assert.deepEqual(calls.at(-1), ["DELETE", conn.id, device.session_id]);
  assert.match(main.textContent, /Cancelled/);
  assert.equal(timers.size, 0);
  widget.teardown();

  for (const blocked of [{ ...conn, state: { child_state: "disconnected" } }, { ...conn, on: "isolated" }]) {
    widget = connectionLogin(blocked);
    main.replaceChildren(widget.node);
    assert.equal(button("Log in").disabled, true);
    assert.match(main.textContent, /offline|isolated/);
    widget.teardown();
  }
  widget = connectionLogin(conn);
  main.replaceChildren(widget.node);
  await button("Log in").fire("click");
  widget.teardown();
  assert.equal(timers.size, 0);
  widget = connectionLogin(conn);
  main.replaceChildren(widget.node);
  await button("Log in").fire("click");
  main.replaceChildren();
  await tick();
  assert.equal(timers.size, 0);
  widget.teardown();

  api.startConnectionLogin = async () => { throw Object.assign(new Error("login already in progress"), { status: 409, data: { session: { ...device, flow: "paste_code" } } }); };
  api.pollConnectionLogin = async () => ({ ...device, status: "succeeded" });
  widget = connectionLogin(conn);
  main.replaceChildren(widget.node);
  await button("Log in").fire("click");
  assert.equal(main.all("input").length, 0);
  assert.match(main.textContent, /ABCD-1234/);
  await tick();
  assert.match(main.textContent, /Signed in/);
  widget.teardown();

  api.startConnectionLogin = async () => { throw new Error("start failed"); };
  widget = connectionLogin(conn);
  main.replaceChildren(widget.node);
  await button("Log in").fire("click");
  assert.match(main.textContent, /Failed.*start failed/);
  assert.equal(button("Log in").disabled, false);
  assert.equal(timers.size, 0);
  widget.teardown();

  let resolveStart;
  api.startConnectionLogin = () => new Promise((resolve) => { resolveStart = resolve; });
  widget = connectionLogin(conn, () => { successes++; });
  main.replaceChildren(widget.node);
  const pending = button("Log in").fire("click");
  widget.teardown();
  resolveStart({ ...device, status: "succeeded" });
  await pending;
  assert.equal(successes, 1, "Unmounted widgets must ignore in-flight responses");
  assert.equal(timers.size, 0);
} finally {
  globalThis.setTimeout = realSetTimeout;
  globalThis.clearTimeout = realClearTimeout;
}
console.log("Console v2 interactive login tests passed");

// Cached connection reads render at once and poll until the background checks finish.
const requested = [];
globalThis.fetch = async (path, init) => {
  requested.push(`${init.method} ${path}`);
  return { ok: true, status: 200, text: async () => "{}" };
};
const { api: network } = await import(`${pathToFileURL(join(process.argv[2] || join(process.cwd(), "assets/console"), "js", "core", "api.js"))}?urls`);
try {
  await network.connections();
  await network.connections({ cached: true });
  await network.refreshAllConnections();
  await network.refreshAllConnections({ async: true });
} finally {
  globalThis.fetch = originalFetch;
}
assert.deepEqual(requested, [
  "GET /admin/connections", "GET /admin/connections?cached=1",
  "POST /admin/connections/refresh", "POST /admin/connections/refresh?async=1",
]);

const { connectionAuthBadge, connectionAttention } = await load("components/provider-connections.js");
const checking = { auth: "unknown", checking: true, quota: [] };
for (const conn of [
  { kind: "subscription", provider: "codex", state: checking },
  { kind: "subscription", provider: "claude", state: checking },
  { kind: "api_key", provider: "openai", state: checking },
  { kind: "subscription", provider: "codex", on: "child:win", state: { ...checking, child_state: "online" } },
]) {
  assert.deepEqual(connectionAuthBadge(conn, new Set()), { tone: "ring-positive", label: "Checking…" });
  assert.equal(connectionAttention(conn).needsAttention, false);
}
const rechecking = { kind: "subscription", provider: "codex", state: { auth: "ok", checking: true, quota: [] } };
assert.deepEqual(connectionAuthBadge(rechecking, new Set()), { tone: "positive", label: "ok", detail: "Checking…" });
assert.equal(connectionAttention(rechecking).needsAttention, false);
assert.equal(connectionAuthBadge({ ...rechecking, on: "child:win", state: { child_state: "disconnected", checking: false } }, new Set()).label, "Disconnected");

const { renderDashboard } = await load("pages/dashboard/index.js");
const { CHECK_INTERVAL_MS } = await load("core/connection-poll.js");
const row = (state) => ({ id: "sub", kind: "subscription", provider: "codex", on: "local", auth: { kind: "subscription" }, state });
const pending = row(checking);
const done = row({ auth: "logged_out", checking: false, quota: [] });
const pollConfig = { connections: { sub: { driver: "codex" } }, aliases: {} };
api.machine = api.tools = api.secrets = api.providerDeclarations = api.children = async () => ({});
api.poolState = async () => ({ pools: {} });
api.interactions = async () => ({ items: [] });
let responses = [];
const reads = [];
api.connections = async (options) => {
  reads.push(options);
  const next = responses.length > 1 ? responses.shift() : responses[0];
  if (next instanceof Error) throw next;
  return { connections: [next] };
};
timers.clear();
globalThis.setTimeout = (callback, delay) => { const id = ++timerId; timers.set(id, { callback, delay }); return id; };
globalThis.clearTimeout = (id) => timers.delete(id);
const poll = async () => {
  assert.equal(timers.size, 1, "Exactly one poll must be scheduled");
  const [id, { callback, delay }] = timers.entries().next().value;
  assert.equal(delay, CHECK_INTERVAL_MS);
  assert.equal(CHECK_INTERVAL_MS, 1000);
  timers.delete(id);
  await callback();
};
const context = { config: pollConfig, rest: [], query: new URLSearchParams(), refresh: async () => assert.fail("polling must not re-render the page"), counts: {} };
const providerRow = () => main.all("a").find((item) => item.className === "connection-row");
const chip = () => providerRow().all("span").find((item) => item.className?.includes("state-chip")).textContent;
try {
  // Providers: the inline editor and its unsaved input survive live checks.
  destroyPeek();
  main.replaceChildren();
  responses = [pending, pending, done];
  globalThis.location = { hash: "#/providers/codex/connection/sub" };
  let teardown = await renderProviders(main, { ...context, rest: ["codex", "connection", "sub"] });
  assert.deepEqual(reads, [{ cached: true }]);
  const panel = main.all("aside")[0];
  assert.equal(panel.getAttribute("role"), "region");
  const status = panel.all("div").find((item) => item.className === "peek-status");
  assert.match(status.textContent, /Checking…/);
  const input = byLabel(panel, "input", "Provider declaration");
  await setControl(input, "unsaved", "input");
  input.focus();
  const initialDetails = status.children[0];
  await poll();
  assert.equal(status.children[0], initialDetails, "Unchanged responses must not redraw");
  await poll();
  assert.equal(timers.size, 0, "Polling must stop when every check is done");
  assert.match(status.textContent, /logged out/);
  assert.equal(document.activeElement, input);
  assert.equal(main.all("aside")[0], panel);
  assert.equal(byLabel(panel, "input", "Provider declaration"), input);
  assert.equal(input.value, "unsaved");
  assert.match(panel.textContent, /logged out/);
  assert.doesNotMatch(panel.textContent, /Checking…/);
  teardown();
  destroyPeek();

  // Check all asks for a background refresh and shows progress until it finishes.
  main.replaceChildren();
  reads.length = 0;
  responses = [done];
  globalThis.location = { hash: "#/providers/codex" };
  const providerContext = { ...context, rest: ["codex"] };
  teardown = await renderProviders(main, providerContext);
  assert.equal(timers.size, 0, "Settled connections must not be polled");
  const refreshes = [];
  let finishRefresh;
  api.refreshAllConnections = (options) => { refreshes.push(options); return new Promise((resolve) => { finishRefresh = resolve; }); };
  const refreshButton = button("Check all");
  providerRow().focus();
  const clicked = refreshButton.fire("click");
  assert.equal(refreshButton.textContent, "Checking…");
  assert.equal(refreshButton.disabled, true);
  finishRefresh({ connections: [row({ auth: "logged_out", checking: true, quota: [] })] });
  await clicked;
  assert.deepEqual(refreshes, [{ async: true }]);
  assert.match(chip(), /logged out.*Checking…/);
  const rowBeforePoll = providerRow();
  responses = [row({ auth: "logged_out", checking: true, quota: [] }), new Error("offline"), row({ auth: "ok", checking: false, quota: [] })];
  await poll();
  assert.equal(providerRow(), rowBeforePoll, "Unchanged polling responses keep the provider row");
  await poll();
  assert.equal(refreshButton.textContent, "Checking…", "A failed read is retried");
  await poll();
  assert.equal(chip(), "ok");
  assert.notEqual(providerRow(), rowBeforePoll, "The changed state redraws the provider row");
  assert.equal(refreshButton.textContent, "Check all");
  assert.equal(document.activeElement, providerRow(), "Redrawing must keep focus");
  assert.equal(refreshButton.disabled, false);
  assert.equal(timers.size, 0);
  teardown();

  // Teardown and removal from the page both stop polling.
  for (const leave of [(stop) => stop(), () => main.remove()]) {
    main.replaceChildren();
    responses = [pending];
    teardown = await renderProviders(main, providerContext);
    reads.length = 0;
    const [[id, { callback }]] = timers;
    leave(teardown);
    timers.delete(id); // The callback may already be queued when the page goes away.
    await callback();
    assert.equal(reads.length, 0);
    teardown();
    assert.equal(timers.size, 0);
    if (!main.isConnected) document.body.append(main);
  }

  // A response that arrives after teardown is ignored.
  main.replaceChildren();
  responses = [pending];
  teardown = await renderProviders(main, providerContext);
  let answer;
  const settled = api.connections;
  api.connections = () => new Promise((resolve) => { answer = resolve; });
  const inFlight = poll();
  teardown();
  answer({ connections: [done] });
  await inFlight;
  assert.equal(chip(), "Checking…");
  assert.equal(timers.size, 0);
  api.connections = settled;

  // Dashboard: quota and attention update when the background check completes.
  main.replaceChildren();
  reads.length = 0;
  responses = [pending, row({ auth: "logged_out", checking: false, quota: [] })];
  teardown = await renderDashboard(main, context);
  assert.deepEqual(reads, [{ cached: true }]);
  assert.match(main.textContent, /Checking quota…/);
  assert.match(main.textContent, /Checking connections…/);
  assert.doesNotMatch(main.textContent, /No quota telemetry yet|Nothing needs attention|Connection sub:/);
  await poll();
  assert.match(main.textContent, /Connection sub: logged out/);
  assert.match(main.textContent, /No quota telemetry yet/);
  assert.doesNotMatch(main.textContent, /Checking/);
  assert.equal(timers.size, 0);
  teardown();

  main.replaceChildren();
  responses = [pending];
  teardown = await renderDashboard(main, context);
  teardown();
  assert.equal(timers.size, 0);
} finally {
  globalThis.setTimeout = realSetTimeout;
  globalThis.clearTimeout = realClearTimeout;
  destroyPeek();
}
console.log("Console v2 background status polling tests passed");

{
  const form = await renderConnectionEditor();
  const field = (tag, label) => byLabel(form, tag, label);
  const machine = field("select", "Machine");
  const configDir = field("input", "Config directory");
  configDir.value = "/typed/config";
  const requests = [];
  api.browse = async (path) => {
    requests.push(["host", path]);
    return { current: path, entries: [] };
  };
  api.childHomeFolders = async (name, path) => {
    requests.push([name, path]);
    return { path: "/users/desktop", directories: [{ name: ".claude", path: "/users/desktop/.claude" }], truncated: true };
  };
  const dialog = () => document.body.querySelector("dialog");
  const cancelBrowse = () => dialog().all("button").find((node) => node.textContent === "Cancel").fire("click");
  await field("button", "Browse server paths for Config directory").fire("click");
  assert.equal(requests[0][0], "host");
  await cancelBrowse();
  machine.value = "child:win";
  await machine.fire("change");
  assert.equal(field("input", "Config directory"), configDir);
  assert.equal(configDir.value, "/typed/config");
  for (const label of ["Config directory", "Home directory"]) {
    await field("button", `Browse folders on win for ${label}`).fire("click");
    await flush();
    assert.match(dialog().textContent, /\.claude/);
    await cancelBrowse();
  }
  assert.deepEqual(requests.slice(1), [["win", null], ["win", null]]);
  machine.value = "isolated";
  await machine.fire("change");
  assert.ok(field("button", "Browse server paths for Home directory"));
}

{
  const { childHomeFolderLoader } = await load("components/place-folder-loader.js");
  api.childHomeFolders = async (name, path) => {
    assert.equal(name, "win");
    assert.equal(path, "/users/desktop/work");
    return {
      path, parent: "/users/desktop", truncated: true,
      directories: [{ name: "docs", path: `${path}/docs` }],
    };
  };
  assert.deepEqual(await childHomeFolderLoader("win")("/users/desktop/work"), {
    current: "/users/desktop/work", parent: "/users/desktop", truncated: true,
    entries: [{ name: "docs", path: "/users/desktop/work/docs", is_dir: true }],
  });
}
