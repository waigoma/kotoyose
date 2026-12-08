import assert from "node:assert/strict";
import { test } from "node:test";
import { api } from "../assets/console/js/core/api.js";
import { el } from "../assets/console/js/core/dom.js";
import { parseHash } from "../assets/console/js/core/router.js";
import { destroyPeek } from "../assets/console/js/components/peek.js";
import { renderProviders } from "../assets/console/js/pages/providers/index.js";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
const main = el("main");
document.body.append(main);
const sub = (id, provider, auth, on = "local") => ({
  id, provider, kind: "subscription", auth: { kind: "subscription", config_dir: "/login" }, config_dir: "/login",
  on, state: { auth },
});
const providerOrder = ["claude", "codex", "openai_compat", "antigravity", "cursor", "grok", "fixture"];
const config = { settings: { provider_order: providerOrder }, catalog: { drivers: {
  "claude.agent-sdk": { provider: "claude", places: { local: {} } },
} } };
const declarationCatalog = {
  declarations: [{ id: "fixture", display_name: "Fixture CLI", platforms: [], document: "{}" }],
  bundled: [{ id: "grok-build", display_name: "Old Grok name", platforms: [] }],
};
const fixture = [sub("claude-sub", "claude", "logged_out"), sub("codex-sub", "codex", "ok")];
const moreConnections = [
  ...fixture,
  { id: "claude-key", provider: "claude", kind: "api_key", auth: { kind: "api_key", secret: "team-key" }, state: { auth: "ok" } },
  { id: "claude-env", provider: "claude", kind: "api_key", auth: { kind: "api_key", env: "CLAUDE_KEY" }, state: { auth: "ok" } },
  { id: "endpoint", provider: "openai_compat", kind: "endpoint", auth: { kind: "local_llm" }, state: { auth: "ok" } },
  sub("claude-win", "claude", "ok", "child:win"),
];
api.machine = async () => ({ drivers: { "claude.agent-sdk": {
  installed: true, available: true, cli_binary: "/usr/bin/claude", cli_version: "claude 2.1.44",
} } });
api.tools = api.children = api.secrets = async () => ({});
api.providerDeclarations = async () => declarationCatalog;
let rows = fixture;
api.connections = async () => ({ connections: rows });

let teardown;
async function show(hash, { wide = false, refresh = async () => {} } = {}) {
  teardown?.();
  destroyPeek();
  main.replaceChildren();
  globalThis.location = { hash, replace(next) { this.hash = next; } };
  globalThis.matchMedia = (query) => {
    assert.equal(query, "(min-width: 960px)");
    return { matches: wide };
  };
  teardown = await renderProviders(main, { ...parseHash(hash, new Set(["providers"])), config, refresh });
}
const classes = (name, tag, root = main) => root.all(tag).filter((node) => node.className.split(" ").includes(name));
const detail = () => classes("entity-detail-pane", "section")[0];
const list = () => classes("entity-list-pane", "nav")[0];
const listLinks = () => classes("compact", "a", list());
const row = (name) => classes("connection-row", "a").find((item) => item.getAttribute("href").endsWith(`/${name}`));
const button = (label, root = main) => {
  const node = root.all("button").find((item) => item.textContent === label);
  assert.ok(node, `Missing button: ${label}`);
  return node;
};

test("groups, naming, search, and wide default selection", async () => {
  await show("#/providers");
  assert.ok(main.classList.contains("main--split"));
  assert.equal(location.hash, "#/providers");
  assert.deepEqual(list().all("h3").map((h) => h.textContent), ["Needs attention", "Ready", "Not set up"]);
  const [claude, codex] = listLinks();
  assert.match(claude.textContent, /Claude Code.*Anthropic.*1$/);
  assert.match(codex.textContent, /Codex.*OpenAI.*1$/);
  assert.match(list().textContent, /Grok Build.*xAI.*0/);
  assert.match(list().textContent, /Fixture CLI.*Custom.*0/);
  assert.equal(list().all("a").at(-1).getAttribute("href"), "#/providers/custom/new");

  const search = list().all("input")[0];
  for (const value of ["Claude Code", "anthropic", "claude-sub"]) {
    search.value = value;
    await search.fire("input");
    assert.deepEqual(listLinks().map((link) => link.getAttribute("href")), ["#/providers/claude"]);
  }
  search.value = "";
  await search.fire("input");
  await show("#/providers", { wide: true });
  assert.equal(location.hash, "#/providers/claude");
});

test("provider pane shows connection facts, host information and declarations", async () => {
  rows = moreConnections;
  await show("#/providers/claude");
  assert.equal(detail().all("h2")[0].textContent, "Claude Code");
  assert.match(detail().textContent, /Anthropic.*Runs turns with claude/);
  assert.match(row("claude-sub").textContent, /claude-sub.*Login.*local.*logged out/);
  assert.equal(row("claude-sub").getAttribute("href"), "#/providers/claude/connection/claude-sub");
  assert.match(row("claude-key").textContent, /API key.*team-key/);
  assert.match(row("claude-env").textContent, /API key.*CLAUDE_KEY/);
  assert.match(row("claude-win").textContent, /child:win/);
  const add = detail().all("a").find((link) => link.textContent === "+ New connection");
  assert.equal(add.getAttribute("href"), "#/providers/claude/connection/new");
  assert.match(detail().textContent, /On this host.*claude\.agent-sdk.*CLI 2\.1\.44.*\/usr\/bin\/claude/);

  await show("#/providers/openai_compat");
  assert.match(detail().textContent, /OpenAI-compatible API.*Any endpoint.*Calls the HTTP API directly/);
  assert.match(row("endpoint").textContent, /Local LLM/);
  assert.doesNotMatch(detail().textContent, /On this host/);
  await show("#/providers/grok");
  assert.match(detail().textContent, /No connections yet.*Offered to children.*Grok Build/);
  assert.ok(button("Offer to children"));
  await show("#/providers/fixture");
  assert.ok(button("Edit"));
  await show("#/providers/custom/new");
  assert.match(detail().textContent, /Create custom provider/);
  const builder = detail().all("div").find((node) => node.getAttribute("id") === "declaration-builder");
  assert.equal(builder.hidden, false);
});

test("check now checks only this provider and provider order saves a swap", async () => {
  rows = moreConnections;
  const probes = [];
  api.probeConnection = async (id) => { probes.push(id); };
  await show("#/providers/claude");
  await button("Check now").fire("click");
  assert.deepEqual(probes.sort(), ["claude-env", "claude-key", "claude-sub", "claude-win"]);

  const saves = [];
  api.saveProviderOrder = async (ids) => { saves.push(ids); };
  rows = [sub("claude-sub", "claude", "ok"), fixture[1]];
  await show("#/providers/codex");
  const menu = button("⋯");
  await menu.fire("click");
  await button("Move up", document.body).fire("click");
  assert.deepEqual(saves, [["codex", "claude", ...providerOrder.slice(2)]]);
  assert.deepEqual(listLinks().slice(0, 2).map((link) => link.getAttribute("href")), ["#/providers/codex", "#/providers/claude"]);
  assert.equal(document.activeElement, menu);
  await menu.fire("click");
  assert.equal(button("Move up", document.body).disabled, true);
  const moveDown = button("Move down", document.body);
  await moveDown.parentNode.fire("keydown", { key: "Escape", preventDefault() {}, stopPropagation() {} });
  assert.equal(menu.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, menu);
});

test("redirects legacy hashes and opens connection forms inline", async () => {
  rows = moreConnections;
  const redirects = [
    ["#/providers/connection/claude-sub", "#/providers/claude/connection/claude-sub"],
    ["#/providers/connection/new?provider=codex", "#/providers/codex/connection/new"],
    ["#/providers/claude.agent-sdk", "#/providers/claude"],
    ["#/providers?family=openai&attention=1", "#/providers"],
  ];
  for (const [old, expected] of redirects) {
    await show(old);
    assert.equal(location.hash, expected);
  }
  await show("#/providers/codex/connection/new");
  const profile = detail().all("input").find((input) => input.getAttribute("aria-label") === "Provider declaration");
  assert.equal(profile.value, "codex");
  assert.equal(classes("detail-back", "a", detail())[0].textContent, "← Codex");
  assert.equal(detail().all("aside")[0].getAttribute("role"), "region");
  assert.equal(classes("peek-backdrop", "div", document.body).length, 0);
});

test("existing login and cancel work in the connection pane", async () => {
  rows = moreConnections;
  const requests = [];
  api.startConnectionLogin = async (id) => {
    requests.push(["start", id]);
    return { session_id: "session", status: "awaiting_user", flow: "device_code", url: "https://login.invalid" };
  };
  api.cancelConnectionLogin = async (id, session) => {
    requests.push(["cancel", id, session]);
    return { status: "cancelled" };
  };
  await show("#/providers/claude/connection/claude-sub");
  await button("Log in", detail()).fire("click");
  assert.match(detail().textContent, /Open sign-in link/);
  await button("Cancel", detail()).fire("click");
  assert.match(detail().textContent, /Cancelled/);
  assert.deepEqual(requests, [["start", "claude-sub"], ["cancel", "claude-sub", "session"]]);
  destroyPeek();
});
