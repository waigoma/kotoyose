// Library pages (Prompts, Skills, MCPs): API paths, the managed / linked detail panel, the skill file list, and the
// MCP editor (masked values and secret references round trip, Check results, moving plain values to Secrets).
import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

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
    this.className = "";
    this.classList = { add() {}, remove() {}, contains: () => false };
  }

  get parentNode() { return this.parent; }
  get isConnected() { return this === document.body || Boolean(this.parent?.isConnected); }
  get textContent() { return this.text + this.children.map((child) => child.textContent).join(""); }
  set textContent(text) { this.text = text ?? ""; this.replaceChildren(); }

  append(...children) {
    const nodes = children.map((child) => child instanceof Element ? child : Object.assign(new Element("#text"), { text: String(child) }));
    for (const child of nodes) {
      child.parent?.children && (child.parent.children = child.parent.children.filter((node) => node !== child));
      child.parent = this;
    }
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
  removeEventListener() {}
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
  createTextNode: (text) => Object.assign(new Element("#text"), { text: String(text) }),
  addEventListener() {},
  removeEventListener() {},
  querySelector: () => null,
};
globalThis.window = { confirm: () => { throw new Error("window.confirm must not be used"); } };
globalThis.requestAnimationFrame = (callback) => callback();
globalThis.location = { hash: "" };

const root = process.argv[2] || join(process.cwd(), "assets/console");
const load = (module) => import(pathToFileURL(join(root, "js", module)));
const { api } = await load("core/api.js");
const { el } = await load("core/dom.js");
const { destroyPeek } = await load("components/peek.js");
const { renderPrompts } = await load("pages/prompts/index.js");
const { renderSkills, validateSkillPath, sortSkillFiles } = await load("pages/skills/index.js");
const { renderMcps, checkResult, directKeys } = await load("pages/mcps/index.js");

const original = { ...api };
const flush = () => new Promise((resolve) => setImmediate(resolve));
const panel = () => document.body.querySelectorAll("aside")[0];
const buttons = (rootNode) => rootNode.querySelectorAll("button");
const button = (label, rootNode = panel()) => {
  const found = buttons(rootNode).find((node) => node.textContent === label);
  assert.ok(found, `Missing button: ${label}`);
  return found;
};
const input = (label, rootNode = panel()) => {
  const found = [...rootNode.querySelectorAll("input"), ...rootNode.querySelectorAll("textarea")]
    .find((node) => node.attributes["aria-label"] === label);
  assert.ok(found, `Missing input: ${label}`);
  return found;
};
const type = async (node, value) => {
  node.value = value;
  await node.fire("input", { bubbles: true });
};
const submit = () => panel().querySelectorAll("form")[0].fire("submit", { preventDefault() {} });

async function mount(render, config, rest, { refresh = async () => {}, notice = null } = {}) {
  destroyPeek();
  const main = el("main");
  document.body.replaceChildren(main);
  await render(main, { config, rest, refresh, notice });
  return main;
}

function reset() {
  Object.assign(api, original);
  location.hash = "";
}

test("library and MCP endpoints keep path separators and send JSON bodies", async () => {
  const calls = [];
  const fetchBefore = globalThis.fetch;
  globalThis.fetch = async (path, init) => {
    calls.push([init.method, path, init.body && JSON.parse(init.body)]);
    return { ok: true, status: 200, text: async () => "{}" };
  };
  try {
    await api.libraryEntry("skills", "a b");
    await api.putLibraryContent("prompts", "p", "text");
    await api.importLibraryEntry("skills", "s");
    await api.renameLibraryEntry("prompts", "old", "new");
    await api.skillFile("s", "references/a b.md");
    await api.putSkillFile("s", "references/x.md", "body");
    await api.deleteSkillFile("s", "scripts/run.sh");
    await api.checkMcp("m/1");
    await api.moveMcpSecrets("m");
  } finally {
    globalThis.fetch = fetchBefore;
  }
  assert.deepEqual(calls, [
    ["GET", "/admin/library/skills/a%20b", undefined],
    ["PUT", "/admin/library/prompts/p/content", { content: "text" }],
    ["POST", "/admin/library/skills/s/import", {}],
    ["POST", "/admin/library/prompts/old/rename", { name: "new" }],
    ["GET", "/admin/library/skills/s/files/references/a%20b.md", undefined],
    ["PUT", "/admin/library/skills/s/files/references/x.md", { content: "body" }],
    ["DELETE", "/admin/library/skills/s/files/scripts/run.sh", undefined],
    ["POST", "/admin/mcps/m%2F1/check", {}],
    ["POST", "/admin/mcps/m/move-secrets", {}],
  ]);
});

const promptConfig = {
  aliases: { writer: { prompts: ["notes"] }, reviewer: { prompts: ["notes", "linked"] } },
  prompts: { notes: { description: "House notes" }, linked: { path: "/srv/linked.md", description: "From disk" } },
};

test("prompt list shows the mode of each entry", async () => {
  reset();
  const main = await mount(renderPrompts, promptConfig, []);
  const text = main.textContent;
  assert.match(text, /linked.*From disk.*Linked/);
  assert.match(text, /notes.*House notes.*Managed/);
});

test("managed prompt: memory warning, content save with dirty tracking, used-by links", async () => {
  reset();
  const saved = [];
  const puts = [];
  api.libraryEntry = async (kind, name) => ({
    kind, name, mode: "managed", description: "House notes", storage: "memory", exists: true, content: "Be brief.",
  });
  api.putLibraryContent = async (...args) => { saved.push(args); return { status: "ok" }; };
  api.putPrompt = async (...args) => puts.push(args);
  await mount(renderPrompts, promptConfig, ["notes"]);
  const view = panel();
  assert.match(view.textContent, /Content is kept in memory only — configure PostgreSQL to persist it\./);
  assert.deepEqual(view.querySelectorAll("a").map((link) => link.attributes.href), ["#/aliases/reviewer", "#/aliases/writer"]);
  const save = button("Save changes");
  assert.equal(save.disabled, true, "nothing to save yet");
  const content = input("Content");
  assert.equal(content.value, "Be brief.");
  await type(content, "Be very brief.");
  assert.equal(save.disabled, false);
  await submit();
  assert.deepEqual(saved, [["prompts", "notes", "Be very brief."]]);
  assert.deepEqual(puts, [], "the definition is untouched when only the content changed");
  assert.match(view.textContent, /Saved\./);
  assert.equal(save.disabled, true);
});

test("prompt description and rename go through the CRUD and rename APIs", async () => {
  reset();
  const puts = [];
  const renames = [];
  const refreshes = [];
  api.libraryEntry = async (kind, name) => (name === "linked"
    ? { kind, name, mode: "linked", path: "/srv/linked.md", target: "file", exists: true, description: "From disk", storage: "memory", content: "x" }
    : { kind, name, mode: "managed", description: "House notes", storage: "postgres", exists: true, content: "x" });
  api.putPrompt = async (...args) => puts.push(args);
  api.renameLibraryEntry = async (...args) => renames.push(args);
  await mount(renderPrompts, promptConfig, ["linked"], { refresh: async (options) => refreshes.push(options) });
  assert.doesNotMatch(panel().textContent, /memory only/, "linked content lives in the file");
  await type(input("Description"), "Edited");
  await submit();
  assert.deepEqual(puts, [["linked", { path: "/srv/linked.md", description: "Edited" }]], "a linked prompt keeps its path");
  assert.deepEqual(refreshes, [{ notice: "Saved." }]);

  await mount(renderPrompts, promptConfig, ["notes"]);
  await type(input("Name"), "house-notes");
  await type(input("Description"), "");
  await submit();
  assert.deepEqual(puts.at(-1), ["notes", { description: null }], "a managed prompt is written without a path");
  assert.deepEqual(renames, [["prompts", "notes", "house-notes"]]);
  assert.equal(location.hash, "#/prompts/house-notes");
});

test("linked prompt: missing file warning disables import; import asks first", async () => {
  reset();
  const imports = [];
  const refreshes = [];
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "linked", path: "/srv/linked.md", target: "missing", exists: false, storage: "memory", content: null });
  await mount(renderPrompts, promptConfig, ["linked"]);
  assert.match(panel().textContent, /The linked file does not exist: \/srv\/linked\.md/);
  assert.equal(button("Import into Kotoyose").disabled, true);

  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "linked", path: "/srv/linked.md", target: "file", exists: true, storage: "memory", content: "on disk" });
  api.importLibraryEntry = async (...args) => { imports.push(args); return { status: "ok", mode: "managed", files: 1 }; };
  await mount(renderPrompts, promptConfig, ["linked"], { refresh: async (options) => refreshes.push(options) });
  const importButton = button("Import into Kotoyose");
  assert.equal(importButton.disabled, false);
  await importButton.fire("click");
  assert.deepEqual(imports, [], "the first click only arms the button");
  await button("Confirm import").fire("click");
  assert.deepEqual(imports, [["prompts", "linked"]]);
  assert.deepEqual(refreshes, [{ notice: "Imported into Kotoyose." }]);
});

test("unreadable linked content is reported instead of offering an empty editor", async () => {
  reset();
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "linked", path: "/srv/linked.md", target: "file", exists: true, storage: "memory", content: null, error: "file is not UTF-8 text" });
  await mount(renderPrompts, promptConfig, ["linked"]);
  assert.match(panel().textContent, /Cannot edit the content here: file is not UTF-8 text/);
  assert.equal(input("Content").hidden, true);
});

test("new prompt is managed by default, or linked when a path is given", async () => {
  reset();
  const puts = [];
  api.putPrompt = async (...args) => puts.push(args);
  await mount(renderPrompts, promptConfig, ["new"]);
  await type(input("Name"), "fresh");
  await type(input("Content"), "# Fresh");
  await submit();
  assert.deepEqual(puts.at(-1), ["fresh", { description: null, content: "# Fresh" }]);
  assert.equal(location.hash, "#/prompts/fresh");

  await mount(renderPrompts, promptConfig, ["new"]);
  await type(input("Name"), "on-disk");
  await type(input("Linked file"), "/srv/on-disk.md");
  await submit();
  assert.deepEqual(puts.at(-1), ["on-disk", { path: "/srv/on-disk.md", description: null }]);

  await mount(renderPrompts, promptConfig, ["new"]);
  await type(input("Name"), "new");
  await submit();
  assert.equal(puts.length, 2, "the reserved name is rejected");
});

test("skill paths are checked like the server does", () => {
  for (const bad of ["", "/abs.md", "a/../b.md", "a//b.md", "./a.md", "a\\b.md", "c:x.md", " a.md", "a/b/c/d/e/f/g/h/i.md", "x".repeat(513), "SKILL.md", "notes.md"]) {
    assert.ok(validateSkillPath(bad, ["notes.md"]).error, `${JSON.stringify(bad)} must be rejected`);
  }
  assert.deepEqual(validateSkillPath("references/deep/notes.md"), { path: "references/deep/notes.md" });
  assert.deepEqual(sortSkillFiles([{ path: "b.md" }, { path: "SKILL.md" }, { path: "a.md" }]).map((file) => file.path), ["SKILL.md", "a.md", "b.md"]);
});

test("skill files: select, add (validated) and delete (not SKILL.md)", async () => {
  reset();
  const skillConfig = { aliases: {}, skills: { kit: { description: "Kit" } } };
  let files = [{ path: "references/a.md", size: 5 }, { path: "SKILL.md", size: 9 }];
  const requests = [];
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "managed", storage: "postgres", exists: true, content: "# Kit", files, files_truncated: true });
  api.skillFile = async (name, path) => { requests.push(["get", name, path]); return { path, content: `body of ${path}` }; };
  api.putSkillFile = async (name, path, content) => {
    requests.push(["put", name, path, content]);
    files = [...files, { path, size: content.length }];
    return { status: "ok" };
  };
  api.deleteSkillFile = async (name, path) => {
    requests.push(["delete", name, path]);
    files = files.filter((file) => file.path !== path);
    return { status: "ok" };
  };
  await mount(renderSkills, skillConfig, ["kit"]);
  let view = panel();
  assert.match(view.textContent, /Only the first 256 files are listed/);
  assert.match(view.textContent, /Aliases offer skills by index by default/);
  const rows = view.querySelectorAll("div").filter((node) => node.attributes.role === "button");
  assert.deepEqual(rows.map((row) => row.textContent.split(/\d/)[0]), ["SKILL.md", "references/a.md"], "SKILL.md is listed first");
  assert.equal(button("Delete file").disabled, true, "SKILL.md cannot be deleted");

  await rows[1].fire("click");
  assert.deepEqual(requests, [["get", "kit", "references/a.md"]]);
  assert.equal(input("Content").value, "body of references/a.md");
  assert.equal(button("Delete file").disabled, false);

  await type(input("Content"), "edited");
  await rows[0].fire("click");
  assert.match(view.textContent, /Save or revert your changes first\./, "switching files keeps unsaved edits");
  await button("Revert").fire("click");

  const newPath = input("New file path");
  await type(newPath, "../escape.md");
  await button("Add file").fire("click");
  assert.match(view.textContent, /Each part of the path must be a name/);
  assert.equal(requests.length, 1, "an invalid path is not sent");
  await type(newPath, "references/b.md");
  await button("Add file").fire("click");
  await flush();
  assert.deepEqual(requests.slice(1), [["put", "kit", "references/b.md", ""], ["get", "kit", "references/b.md"]]);
  view = panel();
  assert.equal(input("Content").value, "body of references/b.md", "the new file opens after it is created");

  const remove = button("Delete file");
  await remove.fire("click");
  await button("Confirm delete").fire("click");
  await flush();
  assert.deepEqual(requests.at(-1), ["delete", "kit", "references/b.md"]);
  assert.equal(input("Content").value, "# Kit", "SKILL.md opens after a delete");
});

test("a linked single-file skill has no file operations", async () => {
  reset();
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "linked", path: "/srv/kit/SKILL.md", target: "file", exists: true, storage: "memory", content: "# Kit", files: [], files_truncated: false });
  await mount(renderSkills, { aliases: {}, skills: { kit: { path: "/srv/kit/SKILL.md" } } }, ["kit"]);
  assert.match(panel().textContent, /links a single SKILL\.md/);
  assert.ok(!buttons(panel()).some((node) => node.textContent === "Add file"));
  assert.ok(!buttons(panel()).some((node) => node.textContent === "Delete file"));
});

const mcpConfig = {
  aliases: { agent: { mcps: ["remote"] } },
  mcps: {
    remote: { type: "http", url: "https://mcp.example/mcp", headers: { Authorization: "***", "X-Team": "secret:team-token" } },
    local: { type: "stdio", command: "npx", args: ["-y", "server"], env: { API_TOKEN: "secret:api", MODE: "fast" } },
  },
  mcp_values: {
    remote: { headers: { Authorization: { kind: "direct", set: true, masked: true }, "X-Team": { kind: "secret", secret: "team-token", set: true, masked: false } } },
    local: { env: { API_TOKEN: { kind: "secret", secret: "api", set: true, masked: false }, MODE: { kind: "direct", set: true, masked: false } } },
  },
};

test("MCP list shows transport, target and whether credentials are plain or in Secrets", async () => {
  reset();
  assert.deepEqual(directKeys(mcpConfig.mcp_values.remote.headers), { direct: ["Authorization"], sensitive: ["Authorization"], allSecret: false });
  const main = await mount(renderMcps, { ...mcpConfig, mcp_values: { ...mcpConfig.mcp_values, local: { env: { API_TOKEN: { kind: "secret", secret: "api", set: true } } } } }, []);
  assert.match(main.textContent, /localnpx -y server.*stdio.*Secrets/);
  assert.match(main.textContent, /remotehttps:\/\/mcp\.example\/mcp.*http.*Plain values/);
});

test("MCP editor round-trips masked values and secret references", async () => {
  reset();
  const puts = [];
  const refreshes = [];
  api.secrets = async () => ({ secrets: [{ name: "team-token" }, { name: "api" }] });
  api.putMcp = async (...args) => puts.push(args);
  await mount(renderMcps, mcpConfig, ["remote"], { refresh: async (options) => refreshes.push(options) });
  const save = button("Save changes");
  assert.equal(save.disabled, true);
  await type(input("URL"), "https://mcp.example/v2");
  assert.equal(save.disabled, false);
  await submit();
  assert.deepEqual(puts, [["remote", { type: "http", url: "https://mcp.example/v2", headers: { Authorization: "***", "X-Team": "secret:team-token" } }]]);
  assert.deepEqual(refreshes, [{ notice: "Saved." }]);

  await mount(renderMcps, mcpConfig, ["local"]);
  await type(input("Command"), "uvx");
  await button("Add argument").fire("click");
  await type(input("Argument 3"), "--verbose");
  await submit();
  assert.deepEqual(puts.at(-1), ["local", { type: "stdio", command: "uvx", args: ["-y", "server", "--verbose"], env: { API_TOKEN: "secret:api", MODE: "fast" } }]);
});

test("MCP check result: tools when connected, the error otherwise", async () => {
  reset();
  api.secrets = async () => ({ secrets: [] });
  const tools = Array.from({ length: 50 }, (_, index) => `tool_${index}`);
  api.checkMcp = async () => ({ ok: true, transport: "http", tool_count: 57, tools, server_info: { name: "demo", version: "1.0" }, protocol_version: "2025-06-18" });
  await mount(renderMcps, mcpConfig, ["remote"]);
  await button("Check").fire("click");
  let text = panel().textContent;
  assert.match(text, /Connected57 tools/);
  assert.match(text, /demo 1\.0 · protocol 2025-06-18/);
  assert.match(text, /Show the first 50 tools/);
  assert.match(text, /tool_49/);

  api.checkMcp = async () => ({ ok: false, transport: "http", tool_count: 0, tools: [], error: "connection refused" });
  await button("Check").fire("click");
  text = panel().textContent;
  assert.match(text, /Check failed/);
  assert.match(text, /connection refused/);
  assert.doesNotMatch(text, /Connected/);

  assert.match(checkResult({ ok: true, tool_count: 1, tools: ["only"] }).textContent, /1 tool.*Show the tool/);
});

test("moving plain values to Secrets asks first, reports moved keys, and explains 503", async () => {
  reset();
  const moves = [];
  let config = mcpConfig;
  const refresh = async () => {
    config = { ...mcpConfig, mcps: { ...mcpConfig.mcps, remote: { ...mcpConfig.mcps.remote, headers: { Authorization: "secret:mcp-remote-authorization", "X-Team": "secret:team-token" } } } };
    await mount(renderMcps, config, ["remote"], { refresh });
  };
  api.secrets = async () => ({ secrets: [{ name: "team-token" }] });
  api.moveMcpSecrets = async (name) => { moves.push(name); return { status: "ok", moved: [{ key: "Authorization", secret: "mcp-remote-authorization" }] }; };
  await mount(renderMcps, config, ["remote"], { refresh });
  assert.match(panel().textContent, /Stores Authorization in Secrets/);
  await button("Move plain values to Secrets").fire("click");
  assert.deepEqual(moves, []);
  await button("Confirm move").fire("click");
  assert.deepEqual(moves, ["remote"]);
  assert.match(panel().textContent, /Moved to Secrets: Authorization → mcp-remote-authorization\./);

  const { ApiError } = await load("core/api.js");
  api.secrets = async () => { throw new ApiError(503, "secret store not configured"); };
  await mount(renderMcps, mcpConfig, ["remote"]);
  const move = button("Move plain values to Secrets");
  assert.equal(move.disabled, true);
  assert.match(panel().textContent, /Secrets are not available on this server \(secret store not configured\)/);
  const secretSelect = panel().querySelectorAll("select").find((node) => node.attributes["aria-label"] === "Secret" && node.value === "team-token");
  assert.ok(secretSelect, "the reference is kept");
  assert.doesNotMatch(panel().textContent, /\(missing\)/, "references are not marked missing when Secrets cannot be listed");
});

test("new MCP server requires a command or URL", async () => {
  reset();
  const puts = [];
  api.secrets = async () => ({ secrets: [] });
  api.putMcp = async (...args) => puts.push(args);
  await mount(renderMcps, mcpConfig, ["new"]);
  await type(input("Name"), "fresh");
  await submit();
  assert.match(panel().textContent, /Command is required\./);
  assert.deepEqual(puts, []);
  await type(input("Command"), "fresh-mcp");
  await submit();
  assert.deepEqual(puts, [["fresh", { type: "stdio", command: "fresh-mcp", args: [], env: {} }]]);
  assert.equal(location.hash, "#/mcps/fresh");
  destroyPeek();
});
