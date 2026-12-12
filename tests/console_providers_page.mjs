import assert from "node:assert/strict";
import { test } from "node:test";
import { api } from "../assets/console/js/core/api.js";
import { el } from "../assets/console/js/core/dom.js";
import { parseHash } from "../assets/console/js/core/router.js";
import { confirmDiscardChanges, destroyPeek, isPeekDirty } from "../assets/console/js/components/peek.js";
import { isConfirmDialogOpen } from "../assets/console/js/components/confirm.js";
import { renderDashboard } from "../assets/console/js/pages/dashboard/index.js";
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
const config = { aliases: { "claude/review": { connection: "claude-sub" } }, settings: { provider_order: providerOrder }, catalog: { drivers: {
  "claude.agent-sdk": { provider: "claude", places: { local: {} } },
} } };
const declarationCatalog = {
  declarations: [{ id: "fixture", display_name: "Fixture CLI", platforms: [], document: "{}" }],
  bundled: [
    { id: "claude-cli", profile_id: "claude", display_name: "Old Claude name" },
    { id: "codex-cli", profile_id: "codex", display_name: "Old Codex name" },
    { id: "grok-build", display_name: "Old Grok name", platforms: [] },
    { id: "agent-offer", display_name: "Old Cursor name", document: JSON.stringify({ identity: { aliases: ["cursor-cli"] } }) },
    { id: "agy-offer", profile_id: "antigravity", display_name: "Old Antigravity name" },
  ],
  startup_warnings: ["A declaration was skipped."],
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
  assert.equal(classes("page-sub", "p")[0].textContent, "What runs turns, how it signs in, and what children may install.");
  assert.deepEqual(list().all("h3").map((h) => h.textContent), ["Needs attention", "Ready", "Not set up"]);
  const [claude, codex] = listLinks();
  assert.match(claude.textContent, /Claude Code.*Anthropic.*1$/);
  assert.match(codex.textContent, /Codex.*OpenAI.*1$/);
  for (const name of ["Claude Code", "Codex", "Cursor", "Antigravity"]) {
    assert.equal(listLinks().filter((link) => classes("provider-title", "span", link)[0].textContent.startsWith(name)).length, 1);
  }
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
  assert.match(detail().textContent, /Anthropic.*Runs turns through the Claude Code CLI\./);
  assert.match(row("claude-sub").textContent, /claude-sub.*Login.*local.*logged out/);
  assert.equal(row("claude-sub").getAttribute("href"), "#/providers/claude/connection/claude-sub");
  assert.match(row("claude-key").textContent, /API key.*team-key/);
  assert.match(row("claude-env").textContent, /API key.*env: CLAUDE_KEY/);
  assert.match(row("claude-win").textContent, /child:win/);
  const add = detail().all("a").find((link) => link.textContent === "+ New connection");
  assert.equal(add.getAttribute("href"), "#/providers/claude/connection/new");
  assert.match(detail().textContent, /Offered to children.*Claude Code/);
  assert.ok(button("Offer to children", detail()));
  assert.equal(detail().all("button").some((item) => item.textContent === "+ Custom provider"), false);
  assert.match(detail().textContent, /On this host.*claude\.agent-sdk.*CLI 2\.1\.44.*\/usr\/bin\/claude/);

  await show("#/providers/openai_compat");
  assert.match(detail().textContent, /OpenAI-compatible API.*Any endpoint.*Calls the HTTP API directly\./);
  assert.match(row("endpoint").textContent, /Local LLM/);
  assert.doesNotMatch(detail().textContent, /On this host|Offered to children|Configuration warnings/);
  assert.equal(main.all("h3").filter((heading) => heading.textContent === "Configuration warnings").length, 1);
  assert.match(main.textContent, /A declaration was skipped/);
  await show("#/providers/grok");
  assert.match(detail().textContent, /No connections yet.*Offered to children.*Grok Build/);
  assert.ok(button("Offer to children"));
  await show("#/providers/fixture");
  assert.match(detail().textContent, /Offered to children.*Offered.*Custom.*Technical details/);
  const edit = detail().all("a").find((link) => link.textContent === "Edit");
  assert.equal(edit.getAttribute("href"), "#/providers/custom/fixture");
  assert.ok(button("Stop offering", detail()));
  assert.doesNotMatch(main.textContent, /Optional CLI providers for children/);
  await show(edit.getAttribute("href"));
  assert.equal(detail().all("h2")[0].textContent, "Fixture CLI");
  assert.ok(button("Save", classes("editor-header", "div", detail())[0]));

  const create = list().all("a").find((link) => link.textContent === "+ Custom provider");
  await show(create.getAttribute("href"));
  assert.equal(detail().all("h2")[0].textContent, "New custom provider");
  assert.ok(button("Create", classes("editor-header", "div", detail())[0]));
  assert.equal(classes("decl-builder", "div", detail())[0].hidden, false);
});

test("custom declarations keep their own route and follow their provider's connection state", async () => {
  const document = JSON.stringify({
    schema: "kotoyose.provider-data/1",
    identity: { id: "example-decl", profile_id: "example-cli", display_name: "Example CLI", publisher: "Example" },
  }, null, 2);
  const saved = { id: "example-decl", profile_id: "example-cli", display_name: "Example CLI", publisher: "Example",
    platforms: [{ platform: "linux-x64", max_capability: "mcp", has_pinned: true }], filename: "example-decl.json", document };
  let catalog = declarationCatalog;
  const uploads = [];
  const removals = [];
  const bumps = [];
  const preview = document.replace("Example CLI", "Preview CLI");
  api.providerDeclarations = async () => catalog;
  api.uploadProviderDeclaration = async (bytes) => {
    uploads.push(new TextDecoder().decode(bytes));
    catalog = { ...catalog, declarations: [saved] };
    return catalog;
  };
  api.deleteProviderDeclaration = async (filename) => {
    removals.push(filename);
    catalog = { ...catalog, declarations: [] };
    return catalog;
  };
  api.bumpProviderDeclarationVersion = async (id, body) => {
    bumps.push({ id, body });
    return { document: preview };
  };
  const editor = () => detail().all("textarea").find((node) => node.getAttribute("aria-label") === "Declaration JSON");
  const group = (name) => list().all("section").find((node) => node.getAttribute("aria-label") === name);
  try {
    rows = fixture;
    await show("#/providers/custom/new");
    await button("JSON editor").fire("click");
    editor().value = document;
    await button("Create").fire("click");
    assert.equal(location.hash, "#/providers/example-cli");

    await show(location.hash);
    assert.match(group("Not set up").textContent, /Example CLI.*Custom.*0/);
    assert.match(detail().textContent, /Offered to children.*Example · Custom.*linux-x64 · mcp/);
    const edit = detail().all("a").find((link) => link.textContent === "Edit");
    assert.equal(edit.getAttribute("href"), "#/providers/custom/example-decl");

    rows = [...fixture, sub("example-sub", "example-cli", "ok")];
    await show(edit.getAttribute("href"));
    assert.match(group("Ready").textContent, /Example CLI.*Custom.*1/);
    assert.deepEqual(uploads, [document], "opening the edit route does not write");
    assert.equal(detail().all("h2")[0].textContent, "Example CLI");
    await button("Save").fire("click");
    assert.deepEqual(uploads, [document, document], "saving an untouched edit preserves the original bytes");
    assert.equal(location.hash, "#/providers/example-cli");

    await show(location.hash);
    await button("Bump version").fire("click");
    detail().all("input").find((input) => input.getAttribute("name") === "bump_version").value = "2.0.0";
    await button("Fetch & preview JSON").fire("click");
    assert.deepEqual(bumps, [{ id: "example-decl", body: { version: "2.0.0", apply: false } }]);
    assert.equal(location.hash, edit.getAttribute("href"));
    await show(location.hash);
    assert.equal(editor().value, preview);
    assert.equal(button("JSON editor").getAttribute("aria-pressed"), "true");
    assert.equal(uploads.length, 2);

    await show("#/providers/example-cli");
    await button("Stop offering").fire("click");
    assert.deepEqual(removals, []);
    await button("Confirm stop offering").fire("click");
    assert.deepEqual(removals, ["example-decl.json"]);
    assert.equal(location.hash, "#/providers/example-cli");
    assert.doesNotMatch(detail().textContent, /Offered to children/);
    assert.equal(detail().all("h2")[0].textContent, "example-cli");
    assert.match(group("Ready").textContent, /example-cli.*Custom.*1/i);
  } finally {
    rows = fixture;
    api.providerDeclarations = async () => declarationCatalog;
  }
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
  rows = [sub("claude-sub", "claude", "ok"), sub("codex-sub", "codex", "logged_out"), moreConnections.find(({ id }) => id === "endpoint")];
  await show("#/providers/openai_compat");
  const menu = button("⋯");
  await menu.fire("click");
  assert.equal(button("Move down", document.body).disabled, true);
  await button("Move up", document.body).fire("click");
  assert.deepEqual(saves, [["openai_compat", "codex", "claude", ...providerOrder.slice(3)]]);
  assert.deepEqual(listLinks().slice(0, 3).map((link) => link.getAttribute("href")),
    ["#/providers/codex", "#/providers/openai_compat", "#/providers/claude"]);
  assert.equal(document.activeElement, menu);
  await menu.fire("click");
  assert.equal(button("Move up", document.body).disabled, true);
  const moveDown = button("Move down", document.body);
  await moveDown.parentNode.fire("keydown", { key: "Escape", preventDefault() {}, stopPropagation() {} });
  assert.equal(menu.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, menu);

  await show("#/providers/codex");
  const onlyItemMenu = button("⋯");
  await onlyItemMenu.fire("click");
  assert.equal(button("Move up", document.body).disabled, true);
  assert.equal(button("Move down", document.body).disabled, true);
  await onlyItemMenu.fire("click");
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

test("connection deep links redirect from wrong and alias provider routes to the editor", async () => {
  rows = moreConnections;
  const canonical = "#/providers/claude/connection/claude-sub";
  for (const provider of ["codex", "anthropic"]) {
    await show(`#/providers/${provider}/connection/claude-sub`);
    assert.equal(location.hash, canonical);
    await show(location.hash);
    assert.equal(location.hash, canonical);
    assert.equal(control("input", "Provider declaration").value, "claude");
  }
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
  const header = classes("editor-header", "div", detail())[0];
  assert.equal(header.all("h2")[0].textContent, "claude-sub");
  assert.equal(button("Save", header).disabled, true);
  assert.equal(classes("detail-back", "a", detail())[0].textContent, "← Claude Code");
  assert.equal(classes("peek-backdrop", "div", document.body).length, 0);
  assert.match(detail().textContent, /Used by/);
  assert.ok(detail().all("a").some((link) => link.getAttribute("href") === "#/aliases/claude%2Freview"));
  await button("Log in", detail()).fire("click");
  assert.match(detail().textContent, /Open sign-in link/);
  await button("Cancel", detail()).fire("click");
  assert.match(detail().textContent, /Cancelled/);
  assert.deepEqual(requests, [["start", "claude-sub"], ["cancel", "claude-sub", "session"]]);
  await show("#/providers/codex/connection/codex-sub");
  await button("Re-authenticate", detail()).fire("click");
  await button("Cancel", detail()).fire("click");
  assert.deepEqual(requests.slice(-2), [["start", "codex-sub"], ["cancel", "codex-sub", "session"]]);
  api.probeConnection = async (id) => requests.push(["probe", id]);
  await button("Check now", detail()).fire("click");
  assert.deepEqual(requests.at(-1), ["probe", "codex-sub"]);
  api.deleteConnection = async (id) => requests.push(["delete", id]);
  await change(control("input", "Provider declaration"), "draft");
  assert.equal(isPeekDirty(), true);
  await button("⋯", detail()).fire("click");
  await button("Delete", document.body).fire("click");
  await button("Confirm delete", document.body).fire("click");
  assert.deepEqual(requests.at(-1), ["delete", "codex-sub"]);
  assert.equal(location.hash, "#/providers/codex");
  assert.equal(isPeekDirty(), false);
  destroyPeek();
});

const control = (tag, label) => {
  const node = detail().all(tag).find((item) => item.getAttribute("aria-label") === label);
  assert.ok(node, `Missing control: ${label}`);
  return node;
};
const change = async (node, value) => {
  node.value = value;
  await node.fire("change", new Event("change", { bubbles: true }));
};
const submit = async (label = "Save") => {
  const save = button(label, detail());
  assert.equal(save.disabled, false);
  const form = detail().all("form").find((node) => node.getAttribute("id") === save.getAttribute("form"));
  assert.ok(form);
  await form.fire("submit", { preventDefault() {} });
};

test("saving a changed provider or driver redirects to the updated connection editor", async () => {
  const hash = "#/providers/claude/connection/claude-key";
  const connection = moreConnections.find(({ id }) => id === "claude-key");
  const changes = [
    { tag: "input", label: "Provider declaration", field: "provider", value: "codex", owner: "codex" },
    { tag: "select", label: "Driver", field: "driver", value: "openai", owner: "openai_compat" },
  ];
  for (const { tag, label, field, value, owner } of changes) {
    rows = moreConnections;
    const writes = [];
    api.putConnection = async (id, body) => {
      writes.push([id, body[field]]);
      rows = rows.map((row) => row.id === id ? { ...connection, ...body } : row);
    };
    await show(hash, { refresh: () => show(location.hash) });
    await change(control(tag, label), value);
    await submit();
    assert.deepEqual(writes, [[connection.id, value]]);
    assert.equal(location.hash, `#/providers/${owner}/connection/${connection.id}`);
    await show(location.hash);
    assert.equal(control(tag, label).value, value);
  }
});

test("creating a connection in the OpenAI-compatible API pane stores the OpenAI provider", async () => {
  rows = moreConnections;
  api.secrets = async () => ({ secrets: [{ name: "http-key", set: true }] });
  const writes = [];
  api.putConnection = async (...args) => writes.push(args);
  await show("#/providers/openai_compat/connection/new");
  assert.equal(control("input", "Provider declaration").value, "openai");
  assert.equal(control("select", "Authentication").value, "api_key");
  await submit("Create");
  assert.deepEqual(writes, [["openai-apikey", {
    driver: "openai", provider: "openai", on: "local",
    auth: { kind: "api_key", secret: "http-key", base_url: null },
    data_policy: "no_training", show_quota: true,
  }]]);
  assert.equal(location.hash, "#/providers/openai_compat/connection/openai-apikey");
});

test("connection editor lays its fields out as property rows", async () => {
  rows = moreConnections;
  await show("#/providers/claude/connection/claude-sub");
  const grid = classes("prop-rows", "div", detail())[0];
  assert.ok(grid);
  const labels = classes("prop-label", "div", grid);
  const values = classes("prop-value", "div", grid);
  for (const label of ["Driver", "Authentication"]) assert.ok(labels.some((node) => node.textContent === label));
  for (const [kind, secretHidden, pathsHidden] of [["subscription", true, false], ["api_key", false, true]]) {
    await change(control("select", "Authentication"), kind);
    for (const [label, hidden] of [["Secret name", secretHidden], ["Config directory", pathsHidden], ["Home directory", pathsHidden]]) {
      const index = labels.findIndex((node) => node.textContent === label);
      assert.equal(labels[index].hidden, hidden);
      assert.equal(values[index].hidden, hidden);
    }
  }
});

test("the quota checkbox sits in a label so its text toggles it", async () => {
  rows = moreConnections;
  await show("#/providers/claude/connection/claude-sub");
  const label = control("input", "Show quota on Dashboard").closest("label");
  assert.ok(label);
  assert.equal(label.className, "check");
  assert.match(label.textContent, /Show quota on Dashboard/);
});

test("the inline API key editor selects shared Secrets or an environment variable", async () => {
  rows = moreConnections;
  api.secrets = async () => ({ secrets: [{ name: "team-key", set: true }, { name: "backup", set: false }] });
  const writes = [];
  api.putConnection = async (...args) => writes.push(args);
  await show("#/providers/claude/connection/claude-env");
  const secret = control("select", "Secret name");
  const env = control("input", "Environment variable");
  assert.deepEqual(secret.all("option").map((node) => node.textContent), [
    "team-key", "backup (not set)", "Environment variable…",
  ]);
  assert.equal(env.parentNode.hidden, false);
  await change(secret, "team-key");
  assert.equal(env.parentNode.hidden, true);
  assert.equal(detail().all("a").find((node) => node.textContent === "Manage Secrets").getAttribute("href"), "#/settings/secrets");
  await submit();
  assert.deepEqual(writes.at(-1)[1].auth, { kind: "api_key", secret: "team-key", base_url: null });

  await change(secret, secret.all("option").at(-1).value);
  assert.equal(env.parentNode.hidden, false);
  await change(env, "REPLACEMENT_KEY");
  await submit();
  assert.deepEqual(writes.at(-1)[1].auth, { kind: "api_key", secret: null, env: "REPLACEMENT_KEY", base_url: null });
});

test("a missing Secret stays selected and untouched editors leave without PUT or discard", async () => {
  rows = moreConnections;
  api.secrets = async () => ({ secrets: [] });
  const writes = [];
  api.putConnection = async (...args) => writes.push(args);
  const hash = "#/providers/claude/connection/claude-key";
  await show(hash);
  assert.equal(control("select", "Secret name").value, "team-key");
  assert.equal(control("select", "Secret name").all("option")[0].textContent, "team-key (not set)");
  assert.equal(isPeekDirty(), false);
  assert.equal(await confirmDiscardChanges(), true);
  await show(classes("detail-back", "a", detail())[0].getAttribute("href"));
  assert.deepEqual(writes, []);

  await show(hash);
  await change(control("input", "Provider declaration"), "claude-cli");
  await submit();
  assert.deepEqual(writes.at(-1)[1].auth, { kind: "api_key", secret: "team-key", base_url: null });

  await show("#/providers/claude/connection/new");
  await change(control("select", "Authentication"), "api_key");
  const select = control("select", "Secret name");
  assert.equal(select.value, select.all("option")[0].value);
  assert.equal(select.all("option")[0].textContent, "Environment variable…");
  assert.equal(control("input", "Environment variable").parentNode.hidden, false);
  assert.ok(detail().all("a").some((node) => node.textContent === "Manage Secrets"));
});

test("the new connection ID follows the route provider and authentication until edited", async () => {
  rows = moreConnections.filter(({ id }) => id !== "claude-sub");
  await show("#/providers/claude/connection/new");
  const id = control("input", "Connection ID");
  const auth = control("select", "Authentication");
  assert.deepEqual(auth.all("option").map((option) => [option.value, option.textContent]), [
    ["subscription", "Login"], ["api_key", "API key"], ["local_llm", "Local LLM"],
  ]);
  assert.equal(id.value, "claude-sub");
  await change(control("input", "Provider declaration"), "claude-cli");
  await change(auth, "api_key");
  assert.equal(id.value, "claude-apikey");
  await change(auth, "local_llm");
  assert.equal(id.value, "claude-endpoint");
  await change(id, "my-connection");
  await change(auth, "subscription");
  assert.equal(id.value, "my-connection");

  rows = moreConnections;
  await show("#/providers/claude/connection/new");
  assert.equal(control("input", "Connection ID").value, "claude-sub-2");
});

test("an unchanged Secret keeps its env fallback and a reverted choice leaves no changes", async () => {
  const original = { kind: "api_key", secret: "team-key", env: "TEAM_KEY", base_url: null };
  rows = [{ ...moreConnections.find(({ id }) => id === "claude-key"), auth: original }];
  api.secrets = async () => ({ secrets: [{ name: "team-key", set: true }, { name: "backup", set: true }] });
  const writes = [];
  api.putConnection = async (...args) => writes.push(args);
  const hash = "#/providers/claude/connection/claude-key";
  await show(hash);
  const secret = control("select", "Secret name");
  await change(secret, "backup");
  assert.equal(isPeekDirty(), true);
  await change(secret, "team-key");
  assert.equal(isPeekDirty(), false);
  assert.equal(button("Save", detail()).disabled, true);
  assert.equal(await confirmDiscardChanges(), true);
  await show(classes("detail-back", "a", detail())[0].getAttribute("href"));
  assert.deepEqual(writes, []);

  await show(hash);
  await change(control("select", "Data policy"), "training_allowed");
  await submit();
  assert.equal(writes.at(-1)[1].data_policy, "training_allowed");
  assert.deepEqual(writes.at(-1)[1].auth, original);
  await change(control("select", "Secret name"), "backup");
  await submit();
  assert.deepEqual(writes.at(-1)[1].auth, { kind: "api_key", secret: "backup", base_url: null });
});

test("prefixed key references show their source and save the original reference", async () => {
  api.secrets = async () => ({ secrets: [{ name: "team-key", set: true }] });
  const writes = [];
  api.putConnection = async (...args) => writes.push(args);
  for (const [reference, label] of [["secret:team-key", "team-key"], ["env:TEAM_KEY", "env: TEAM_KEY"]]) {
    rows = [{ ...moreConnections.find(({ id }) => id === "claude-key"), auth: { kind: "api_key", secret: reference } }];
    await show("#/providers/claude");
    assert.ok(row("claude-key").all("span").some((node) => node.textContent === label));
    await show("#/providers/claude/connection/claude-key");
    const secret = control("select", "Secret name");
    assert.equal(secret.all("option").find((option) => option.value === secret.value).textContent, label);
    assert.equal(secret.all("option").filter((option) => option.textContent === "team-key").length, 1);
    await change(control("select", "Data policy"), "training_allowed");
    await submit();
    assert.deepEqual(writes.at(-1)[1].auth, { kind: "api_key", secret: reference, base_url: null });
  }
});

test("a new API key selects the first set Secret or the environment option", async () => {
  rows = moreConnections;
  const missing = { name: "missing", set: false };
  for (const [secrets, expected] of [
    [[missing, { name: "first", set: true }, { name: "second", set: true }], "first"],
    [[missing], "Environment variable…"],
  ]) {
    api.secrets = async () => ({ secrets });
    await show("#/providers/claude/connection/new");
    await change(control("select", "Authentication"), "api_key");
    const secret = control("select", "Secret name");
    assert.equal(secret.all("option").find((option) => option.value === secret.value).textContent, expected);
  }
});

test("direct HTTP connections share a provider and the dashboard links open its editor", async () => {
  rows = ["local", "openai"].map((provider) => ({
    id: `key-${provider}`, driver: "openai", provider, kind: "api_key", auth: { kind: "api_key" },
    state: { auth: "logged_out" },
  }));
  const hashes = ["local", "openai"].map((provider) => `#/providers/openai_compat/connection/key-${provider}`);

  await show("#/providers/openai_compat");
  assert.equal(listLinks().some((link) => link.getAttribute("href") === "#/providers/openai"), false);
  assert.equal(listLinks().some((link) => link.getAttribute("href") === "#/providers/local"), false);
  assert.match(listLinks()[0].textContent, /OpenAI-compatible API.*2$/);
  assert.deepEqual(classes("connection-row", "a").map((link) => link.getAttribute("href")), hashes);

  api.poolState = async () => ({ pools: {} });
  api.interactions = api.componentsCatalog = async () => ({});
  const dashboard = el("main");
  document.body.append(dashboard);
  const stop = await renderDashboard(dashboard, { config, counts: {} });
  const links = dashboard.all("a").filter((link) => link.textContent === "Open connection");
  assert.deepEqual(links.map((link) => link.getAttribute("href")), hashes);
  stop();
  dashboard.remove();
  for (const hash of hashes) {
    await show(hash);
    assert.equal(detail().all("aside")[0].getAttribute("role"), "region");
    assert.doesNotMatch(detail().textContent, /was not found/);
  }
});

test("provider dots follow the worst connection badge", async () => {
  rows = [
    sub("codex-unknown", "codex", "unknown"),
    sub("cursor-ok", "cursor", "ok"),
    sub("cursor-warning", "cursor", "expiring"),
    sub("grok-warning", "grok", "expiring"),
    sub("grok-error", "grok", "logged_out"),
  ];
  await show("#/providers");
  const tone = (id) => classes("dot", "span", listLinks().find((link) => link.getAttribute("href") === `#/providers/${id}`))[0].className.trim();
  assert.equal(tone("codex"), "dot");
  assert.equal(tone("cursor"), "dot warning");
  assert.equal(tone("grok"), "dot negative");
});

test("shared driver install facts only appear under their own provider", async () => {
  rows = ["cursor", "antigravity", "grok"].map((id) => ({ ...sub(`${id}-sub`, id, "ok"), driver: "acp" }));
  api.machine = async () => ({ drivers: {
    "cli.acp": { installed: true, available: true, cli_binary: "C:\\bin\\agy.exe", cli_version: "agy 1.1.11" },
  } });
  api.tools = async () => ({ tools: [{
    provider: "grok", profile: "grok-build", installed: true, path: "/usr/bin/grok", binary_version: "grok 2.2.22",
  }] });
  await show("#/providers/cursor");
  assert.match(detail().textContent, /On this host.*cli\.acp/);
  assert.doesNotMatch(detail().textContent, /CLI 1\.1\.11|CLI 2\.2\.22|agy\.exe|usr\/bin\/grok/);
  await show("#/providers/antigravity");
  assert.match(detail().textContent, /CLI 1\.1\.11.*agy\.exe/);
  assert.doesNotMatch(detail().textContent, /CLI 2\.2\.22/);
  await show("#/providers/grok");
  assert.match(detail().textContent, /CLI 2\.2\.22.*usr\/bin\/grok/);
  assert.doesNotMatch(detail().textContent, /CLI 1\.1\.11|agy\.exe/);

  api.machine = async () => ({ drivers: {
    "cli.acp": { installed: true, available: true, cli_version: "9.9.99" },
  } });
  await show("#/providers/antigravity");
  assert.match(detail().textContent, /On this host.*cli\.acp/);
  assert.doesNotMatch(detail().textContent, /9\.9\.99/);
});

test("the routed declaration editor reports a failed load and asks before leaving edits", async () => {
  rows = fixture;
  try {
    api.providerDeclarations = async () => { throw new Error("catalog unavailable"); };
    await show("#/providers/custom/fixture");
    assert.match(detail().textContent, /Declarations could not be loaded\./);
    assert.doesNotMatch(detail().textContent, /No declaration named/);

    api.providerDeclarations = async () => declarationCatalog;
    await show("#/providers/custom/missing");
    assert.match(detail().textContent, /No declaration named "missing"\./);

    await show("#/providers/custom/fixture");
    assert.equal(isPeekDirty(), false);
    assert.equal(await confirmDiscardChanges(), true);
    assert.equal(isConfirmDialogOpen(), false);
    const name = detail().all("input").find((node) => node.getAttribute("name") === "display_name");
    name.value = "Edited name";
    assert.equal(isPeekDirty(), true);
    const pending = confirmDiscardChanges();
    assert.equal(isConfirmDialogOpen(), true, "leaving with edits asks first");
    await button("Discard changes", document.body).fire("click");
    assert.equal(await pending, true);
  } finally {
    api.providerDeclarations = async () => declarationCatalog;
    destroyPeek();
  }
});

test("the provider list keeps its scroll position when another provider is opened", async () => {
  rows = fixture;
  await show("#/providers/claude");
  list().scrollTop = 90;
  await list().fire("scroll");
  await show("#/providers/codex");
  assert.equal(list().scrollTop, 90);
  teardown?.();
  teardown = undefined;
});
