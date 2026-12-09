// Library pages (Prompts, Skills, MCPs): API paths, the managed / linked detail panel, the skill file list, and the
// MCP editor (masked values and secret references round trip, Check results, moving plain values to Secrets).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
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
const { renderMcps, checkResult, directKeys, movableKeys, mcpFields } = await load("pages/mcps/index.js");
const { resetMcpStatusStore, relativeTime, staleNames, AUTO_CHECK_AFTER_MS } = await load("pages/mcps/status.js");
const { renderToolsets } = await load("pages/toolsets/index.js");
const { renderAliases } = await load("pages/aliases/index.js");
const { aliasForm } = await load("pages/aliases/form.js");

const original = { ...api };
const flush = () => new Promise((resolve) => setImmediate(resolve));
const panel = () => document.body.all("aside")[0];
const buttons = (rootNode) => rootNode.all("button");
const button = (label, rootNode = panel()) => {
  const found = buttons(rootNode).find((node) => node.textContent === label || node.getAttribute("aria-label") === label);
  assert.ok(found, `Missing button: ${label}`);
  return found;
};
const input = (label, rootNode = panel()) => {
  const found = [...rootNode.all("input"), ...rootNode.all("textarea")]
    .find((node) => node.attributes["aria-label"] === label);
  assert.ok(found, `Missing input: ${label}`);
  return found;
};
const type = async (node, value) => {
  node.value = value;
  await node.fire("input", bubbling());
};
const submit = () => panel().all("form")[0].fire("submit", { preventDefault() {} });
// A bubbling event whose listeners may stop it, like the DOM's.
const bubbling = () => ({ bubbles: true, stopPropagation() { this.stopped = true; } });

async function mount(render, config, rest, { refresh = async () => {}, notice = null } = {}) {
  destroyPeek();
  const main = el("main");
  document.body.replaceChildren(main);
  await render(main, { config, rest, refresh, notice });
  return main;
}

function reset() {
  Object.assign(api, original);
  resetMcpStatusStore();
  api.libraryList = async () => ({ storage: "postgres", items: {} });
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
    await api.libraryList("skills");
    await api.checkMcpDraft(null, { type: "stdio", command: "x" });
    await api.checkMcpDraft("m/1", { type: "http", url: "https://x" });
    await api.renameMcp("m/1", "m2");
    await api.moveMcpSecrets("m", [{ section: "env", key: "API_KEY" }]);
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
    ["GET", "/admin/library/skills", undefined],
    ["POST", "/admin/mcps/check", { name: null, server: { type: "stdio", command: "x" } }],
    ["POST", "/admin/mcps/check", { name: "m/1", server: { type: "http", url: "https://x" } }],
    ["POST", "/admin/mcps/m%2F1/rename", { name: "m2" }],
    ["POST", "/admin/mcps/m/move-secrets", { keys: [{ section: "env", key: "API_KEY" }] }],
  ]);
});

const promptConfig = {
  aliases: { writer: { prompts: ["notes"] }, reviewer: { prompts: ["notes", "linked"] } },
  prompts: { notes: { description: "House notes" }, linked: { path: "/srv/linked.md", description: "From disk" } },
};

const compactListText = (main) => main.all("a")
  .filter((link) => link.className === "list-row compact")
  .map((link) => `${link.getAttribute("href")} ${link.getAttribute("title") || ""} ${link.textContent}`)
  .join(" ");

test("prompt list shows the mode of each entry", async () => {
  reset();
  const main = await mount(renderPrompts, promptConfig, []);
  const text = compactListText(main);
  assert.match(text, /linked.*From disk.*Linked/);
  assert.match(text, /notes.*House notes.*Managed/);
});

test("library list: managed / linked, missing file, no content, file counts, and the memory notice", async () => {
  reset();
  api.libraryList = async (kind) => (kind === "prompts"
    ? { storage: "memory", items: {
      notes: { mode: "managed", exists: null, file_count: null, missing_content: true },
      linked: { mode: "linked", exists: false, file_count: null, missing_content: false },
    } }
    : { storage: "postgres", items: { kit: { mode: "managed", exists: null, file_count: 3, missing_content: false }, one: { mode: "linked", exists: true, file_count: 1, missing_content: false } } });
  let main = await mount(renderPrompts, promptConfig, []);
  let text = compactListText(main);
  assert.match(main.textContent, /Managed content is kept in memory only and is lost when the server restarts/);
  assert.match(text, /linked.*From disk.*Missing file.*Linked/);
  assert.match(text, /notes.*House notes.*No content.*Managed/);
  assert.doesNotMatch(text, /\d+ files?/, "prompts have no file count");

  await mount(renderPrompts, promptConfig, ["new"]);
  assert.match(panel().textContent, /Managed content is kept in memory only/, "the new form warns too");

  main = await mount(renderSkills, { aliases: {}, skills: { kit: { description: "Kit" }, one: { path: "/srv/one/SKILL.md" } } }, []);
  text = compactListText(main);
  assert.doesNotMatch(text, /memory only/);
  assert.match(text, /kit.*Kit.*3 files.*Managed/);
  assert.match(text, /one.*1 file.*Linked/);
  assert.doesNotMatch(text, /Missing file|No content/);
});

test("library list falls back to the configuration when the server has no list endpoint", async () => {
  reset();
  const { ApiError } = await load("core/api.js");
  api.libraryList = async () => { throw new ApiError(404, "Not Found"); };
  const main = await mount(renderPrompts, promptConfig, []);
  assert.match(compactListText(main), /linked.*From disk.*Linked/);
  assert.match(compactListText(main), /notes.*House notes.*Managed/);
  assert.doesNotMatch(main.textContent, /Missing file|No content|memory only/);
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
  assert.deepEqual(view.all("a").map((link) => link.attributes.href), ["#/aliases/reviewer", "#/aliases/writer"]);
  const header = view.all("form")[0].children[0];
  assert.equal(header.className, "editor-header");
  assert.match(header.textContent, /notesManaged/);
  const save = button("Save", header);
  assert.ok(!view.all("div").some((node) => node.className === "form-actions"));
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
  await button("⋯").click();
  await button("Rename", document.body).click();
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

test("an unreadable skill file is read-only on its own; the other files stay editable", async () => {
  reset();
  const files = [{ path: "SKILL.md", size: 9 }, { path: "references/a.md", size: 5 }, { path: "bin/blob.dat", size: 4 }];
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "linked", path: "/srv/kit", target: "directory", exists: true,
    storage: "memory", content: null, error: "file is not UTF-8 text", files });
  api.skillFile = async (_name, path) => {
    if (path === "bin/blob.dat") throw new Error("file is not UTF-8 text");
    return { path, content: `body of ${path}` };
  };
  await mount(renderSkills, { aliases: {}, skills: { kit: { path: "/srv/kit" } } }, ["kit"]);
  const view = panel();
  assert.match(view.textContent, /Cannot edit the content here: file is not UTF-8 text/);
  assert.equal(input("Content").hidden, true, "SKILL.md cannot be edited");
  const rows = view.all("div").filter((node) => node.attributes.role === "button");
  await rows.find((row) => row.textContent.startsWith("references/a.md")).fire("click");
  assert.equal(input("Content").hidden, false, "another file of the same skill opens for editing");
  assert.equal(input("Content").value, "body of references/a.md");
  assert.doesNotMatch(view.textContent, /Cannot edit/);
  await rows.find((row) => row.textContent.startsWith("bin/blob.dat")).fire("click");
  assert.equal(input("Content").hidden, true);
  assert.match(view.textContent, /Cannot edit bin\/blob\.dat here: file is not UTF-8 text/);
  assert.equal(button("Save").disabled, true, "an unreadable file is never dirty");
});

test("a binary skill file is listed as binary, shown as information, not editable, but deletable", async () => {
  reset();
  const files = [
    { path: "SKILL.md", size: 9, binary: false },
    { path: "assets/logo.png", size: 28 * 1024, binary: true },
  ];
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "managed", storage: "postgres", exists: true, content: "# Kit", files, files_truncated: false });
  api.skillFile = async (_name, path) => ({ path, content: null, binary: true, size: 28 * 1024, updated_at: null });
  const deleted = [];
  api.deleteSkillFile = async (name, path) => { deleted.push([name, path]); };
  await mount(renderSkills, { aliases: {}, skills: { kit: {} } }, ["kit"]);
  const view = panel();
  const rows = () => view.all("div").filter((node) => node.attributes.role === "button");
  assert.match(rows().find((row) => row.textContent.startsWith("assets/logo.png")).textContent, /binary · 28 KiB/);
  await rows().find((row) => row.textContent.startsWith("assets/logo.png")).fire("click");
  assert.equal(input("Content").hidden, true, "a binary file has no editor");
  assert.match(view.textContent, /Binary file · 28 KiB/);
  assert.doesNotMatch(view.textContent, /Cannot edit/, "binary is information, not an error");
  assert.equal(button("Save").disabled, true, "a binary file is never dirty");
  const remove = button("Delete file");
  assert.equal(remove.disabled, false, "a binary file can be deleted");
  await remove.fire("click");
  await button("Confirm delete").fire("click");
  await flush();
  assert.deepEqual(deleted, [["kit", "assets/logo.png"]]);
});

test("a dirty prompt panel asks before closing; Keep editing keeps the edits", async () => {
  reset();
  api.libraryEntry = async (kind, name) => ({ kind, name, mode: "managed", description: "House notes", storage: "postgres", exists: true, content: "Be brief." });
  await mount(renderPrompts, promptConfig, ["notes"]);
  await type(input("Content"), "Edited");
  const { closePeek } = await load("components/peek.js");
  closePeek();
  const dialog = () => document.body.all("div").find((node) => node.attributes.role === "alertdialog");
  assert.match(dialog().textContent, /Discard unsaved changes\?.*Keep editing.*Discard changes/);
  await dialog().all("button").find((node) => node.textContent === "Keep editing").fire("click");
  await flush();
  assert.equal(input("Content").value, "Edited");
  assert.equal(location.hash, "", "the panel stayed");
  closePeek();
  await dialog().all("button").find((node) => node.textContent === "Discard changes").fire("click");
  await flush();
  assert.equal(location.hash, "#/prompts");
  destroyPeek();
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

test("new Prompts and Skills suggest the tags already in use", async () => {
  reset();
  api.tags = async () => ({ tags: { prompt: { "old-prompt": ["docs", "ops"] }, skill: { "old-skill": ["review"] } } });
  for (const [render, label] of [[renderSkills, "review"], [renderPrompts, "docs"]]) {
    await mount(render, {}, ["new"]);
    const header = panel().all("form")[0].children[0];
    await button("+ Tags", header).click();
    const options = header.all("option").map((node) => node.attributes.value);
    assert.ok(options.includes(label), `${label} is suggested`);
  }
});

test("new Skills and Prompts save header tags after the entity", async () => {
  reset();
  const writes = [];
  api.putSkill = async (...args) => writes.push(["skill", ...args]);
  api.putPrompt = async (...args) => writes.push(["prompt", ...args]);
  api.tags = async () => ({ tags: {} });
  api.putTags = async (...args) => { writes.push(["tags", ...args]); return { tags: args[2] }; };
  for (const [kind, render] of [["skill", renderSkills], ["prompt", renderPrompts]]) {
    await mount(render, {}, ["new"]);
    const header = panel().all("form")[0].children[0];
    button("Create", header);
    await type(input("Name", header), "fresh");
    await type(input("Content"), "# Fresh");
    const add = button("+ Tags", header);
    assert.match(add.className, /tag-add--empty/);
    await add.click();
    await type(input("New tag", header), "docs");
    await input("New tag", header).fire("keydown", { key: "Enter", preventDefault() {}, stopPropagation() {} });
    await submit();
    assert.deepEqual(writes.splice(0), [
      [kind, "fresh", { description: null, content: "# Fresh" }],
      ["tags", kind, "fresh", ["docs"]],
    ]);
  }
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
  const rows = view.all("div").filter((node) => node.attributes.role === "button");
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
  assert.match(rowOf(main, "local").getAttribute("title"), /npx -y server.*stdio.*Secrets/);
  assert.match(rowOf(main, "remote").getAttribute("title"), /https:\/\/mcp\.example\/mcp.*http.*Plain values/);
});

test("MCP editor round-trips masked values and secret references", async () => {
  reset();
  const puts = [];
  const refreshes = [];
  api.secrets = async () => ({ secrets: [{ name: "team-token" }, { name: "api" }] });
  api.putMcp = async (...args) => puts.push(args);
  await mount(renderMcps, mcpConfig, ["remote"], { refresh: async (options) => refreshes.push(options) });
  const save = button("Save");
  assert.equal(save.disabled, true);
  const referenceRow = panel().all("div").find((node) =>
    node.className === "kv-row kv-row--secret" && node.textContent.includes("team-token"));
  await button("Text", referenceRow).fire("click");
  await button("Secret", referenceRow).fire("click");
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
  const checks = [];
  api.checkMcpDraft = async (...args) => {
    checks.push(args);
    return { ok: true, transport: "http", tool_count: 57, tools, server_info: { name: "demo", version: "1.0" }, protocol_version: "2025-06-18" };
  };
  await mount(renderMcps, mcpConfig, ["remote"]);
  assert.doesNotMatch(panel().textContent, /save first|save your changes/i, "the check uses the form, so it does not ask to save");
  await type(input("URL"), "https://mcp.example/unsaved");
  await button("Check").fire("click");
  assert.deepEqual(checks, [["remote", { type: "http", url: "https://mcp.example/unsaved", headers: { Authorization: "***", "X-Team": "secret:team-token" } }]],
    "the unsaved form values are checked under the saved name, masked values included");
  let text = panel().textContent;
  assert.match(text, /Connected57 tools/);
  assert.match(text, /demo 1\.0 · protocol 2025-06-18/);
  assert.match(text, /Show the first 50 tools/);
  assert.match(text, /tool_49/);

  api.checkMcpDraft = async () => ({ ok: false, transport: "http", tool_count: 0, tools: [], error: "connection refused" });
  await button("Check").fire("click");
  text = panel().textContent;
  assert.match(text, /Check failed/);
  assert.match(text, /connection refused/);
  assert.doesNotMatch(text, /Connected/);

  assert.match(checkResult({ ok: true, tool_count: 1, tools: ["only"] }).textContent, /1 tool.*Show the tool/);
});

test("moving values to Secrets: pick keys (credentials pre-ticked), confirm, report moved keys; 503 explained", async () => {
  reset();
  const moves = [];
  const config = {
    ...mcpConfig,
    mcps: { ...mcpConfig.mcps, local: { ...mcpConfig.mcps.local, env: { API_TOKEN: "***", LOG_LEVEL: "debug", MODE: "secret:mode" } } },
    mcp_values: {
      ...mcpConfig.mcp_values,
      local: { env: {
        API_TOKEN: { kind: "direct", set: true, masked: true },
        LOG_LEVEL: { kind: "direct", set: true, masked: false },
        MODE: { kind: "secret", secret: "mode", set: true, masked: false },
      } },
    },
  };
  assert.deepEqual(movableKeys(config, "local"), [
    { section: "env", key: "API_TOKEN", suggested: true },
    { section: "env", key: "LOG_LEVEL", suggested: false },
  ]);
  const refresh = async () => { await mount(renderMcps, config, ["local"], { refresh }); };
  api.secrets = async () => ({ secrets: [{ name: "mode" }] });
  api.moveMcpSecrets = async (name, keys) => {
    moves.push([name, keys]);
    return { status: "ok", moved: keys.map(({ section, key }) => ({ section, key, secret: `mcp-${name}-${key.toLowerCase()}` })) };
  };
  await mount(renderMcps, config, ["local"], { refresh });
  await button("⋯").fire("click");
  await button("Move values to Secrets…", document.body).fire("click");
  assert.equal(panel().all("details").find((node) => node.all("summary")[0]?.textContent === "Secrets").open, true);
  const box = (key) => panel().all("input").find((node) => node.attributes.type === "checkbox" && node.attributes.value === JSON.stringify(["env", key]));
  assert.equal(box("API_TOKEN").checked, true, "a credential-looking key starts ticked");
  assert.ok(!box("LOG_LEVEL").checked, "other direct values start unticked");
  assert.equal(box("MODE"), undefined, "references are not offered");
  const save = button("Save");
  box("LOG_LEVEL").checked = true;
  await box("LOG_LEVEL").fire("change", bubbling());
  assert.equal(save.disabled, true, "ticking a value is not an edit of the definition");
  await button("Move selected to Secrets").fire("click");
  assert.deepEqual(moves, [], "the first click only arms the button");
  await button("Confirm move").fire("click");
  assert.deepEqual(moves, [["local", [{ section: "env", key: "API_TOKEN" }, { section: "env", key: "LOG_LEVEL" }]]]);
  assert.match(panel().textContent, /Moved to Secrets: env API_TOKEN → mcp-local-api_token, env LOG_LEVEL → mcp-local-log_level\./);

  await mount(renderMcps, config, ["local"], { refresh });
  box("API_TOKEN").checked = false;
  await box("API_TOKEN").fire("change", bubbling());
  assert.equal(button("Move selected to Secrets").disabled, true, "nothing ticked, nothing to move");

  const { ApiError } = await load("core/api.js");
  api.secrets = async () => { throw new ApiError(503, "secret store not configured"); };
  await mount(renderMcps, mcpConfig, ["remote"]);
  const move = button("Move selected to Secrets");
  assert.equal(move.disabled, true);
  assert.match(panel().textContent, /Secrets are not available on this server \(secret store not configured\)/);
  const secretSelect = panel().all("button").find((node) => node.attributes["aria-label"] === "Secret" && node.value === "team-token");
  assert.ok(secretSelect, "the reference is kept");
  assert.doesNotMatch(panel().textContent, /\(missing\)/, "references are not marked missing when Secrets cannot be listed");
});

test("mcp editor keeps masked values and shows the 422 alert", async () => {
  reset();
  const { ApiError } = await load("core/api.js");
  const refusal = "masked values can only be reused with the same destination; re-enter them";
  api.secrets = async () => ({ secrets: [{ name: "team-token" }] });
  api.putMcp = async () => { throw new ApiError(422, refusal); };
  api.checkMcpDraft = async () => { throw new ApiError(422, refusal); };
  await mount(renderMcps, mcpConfig, ["remote"]);
  const alerts = () => panel().all("div").filter((node) => node.className === "value-alert");
  const [headersAlert, envAlert] = alerts();
  await type(input("URL"), "https://elsewhere.example/mcp");
  await submit();
  assert.match(headersAlert.textContent, /masked values can only be reused with the same destination; re-enter them\. Type the hidden values again/);
  assert.equal(envAlert.textContent, "");
  assert.match(panel().all("p").find((node) => node.attributes.role === "alert" && node.textContent).textContent, /re-enter them/);
  await button("Check").fire("click");
  assert.match(headersAlert.textContent, /re-enter them/, "the draft check reports it in the same place");

  api.putMcp = async () => { throw new ApiError(500, "disk full"); };
  await submit();
  assert.equal(headersAlert.textContent, "", "other failures stay in the status line only");

  await mount(renderMcps, mcpConfig, ["local"]);
  api.checkMcpDraft = async () => { throw new ApiError(422, "masked value has no saved original"); };
  await type(input("Command"), "uvx");
  await button("Check").fire("click");
  const [, localEnv] = alerts();
  assert.match(localEnv.textContent, /masked value has no saved original/);
});

test("mcp rename from the menu", async () => {
  reset();
  const calls = [];
  api.secrets = async () => ({ secrets: [{ name: "team-token" }] });
  api.renameMcp = async (name, next) => { calls.push(["rename", name, next]); return { status: "ok", name: next, updated_aliases: ["agent"] }; };
  api.putMcp = async (...args) => { calls.push(["put", ...args]); };
  await mount(renderMcps, mcpConfig, ["remote"]);
  await button("⋯").fire("click");
  await button("Rename", document.body).fire("click");
  assert.equal(input("Name").hidden, false);
  await type(input("Name"), "remote-v2");
  await submit();
  assert.deepEqual(calls, [["rename", "remote", "remote-v2"]], "an unchanged definition is not written again");
  assert.equal(location.hash, "#/mcps/remote-v2");
  const renamed = { ...mcpConfig, mcps: { "remote-v2": mcpConfig.mcps.remote }, mcp_values: { "remote-v2": mcpConfig.mcp_values.remote } };
  await mount(renderMcps, renamed, ["remote-v2"]);
  assert.match(panel().textContent, /Renamed to remote-v2\. Updated alias: agent\./);

  calls.length = 0;
  await mount(renderMcps, mcpConfig, ["remote"]);
  await button("⋯").fire("click");
  await button("Rename", document.body).fire("click");
  assert.equal(input("Name").hidden, false);
  await type(input("Name"), "edge");
  await type(input("URL"), "https://edge.example/mcp");
  await submit();
  assert.deepEqual(calls, [
    ["rename", "remote", "edge"],
    ["put", "edge", { type: "http", url: "https://edge.example/mcp", headers: { Authorization: "***", "X-Team": "secret:team-token" } }],
  ]);

  calls.length = 0;
  await mount(renderMcps, mcpConfig, ["remote"]);
  await button("⋯").fire("click");
  await button("Rename", document.body).fire("click");
  assert.equal(input("Name").hidden, false);
  await type(input("Name"), "new");
  await submit();
  assert.deepEqual(calls, [], "the reserved route name is rejected");
  assert.match(panel().textContent, /"new" is reserved/);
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
  const checks = [];
  api.checkMcpDraft = async (...args) => { checks.push(args); return { ok: true, tool_count: 0, tools: [] }; };
  await button("Check").fire("click");
  assert.deepEqual(checks, [[null, { type: "stdio", command: "fresh-mcp", args: [], env: {} }]], "a new server is checked without a saved name");
  await submit();
  assert.deepEqual(puts, [["fresh", { type: "stdio", command: "fresh-mcp", args: [], env: {} }]]);
  assert.equal(location.hash, "#/mcps/fresh");
  destroyPeek();
});

const statusPayload = (items, checkedAt = new Date().toISOString()) => ({ checked_at: checkedAt, items });
const rowOf = (main, name) => main.all("a").find((node) => node.attributes.href === `#/mcps/${name}`);
const click = (node) => node.fire("click", { preventDefault() {}, stopPropagation() { this.stopped = true; } });

test("MCP list shows a state dot and short aside per row from the cached status, with errors in the status tooltip", async () => {
  reset();
  api.mcpStatus = async () => statusPayload({
    remote: { state: "auth_error", tool_count: null, checked_at: new Date().toISOString(), error: "401 Unauthorized", transport: "http" },
    local: { state: "connected", tool_count: 3, checked_at: new Date().toISOString(), error: null, transport: "stdio" },
  });
  const main = await mount(renderMcps, mcpConfig, []);
  await flush();
  const local = rowOf(main, "local");
  assert.equal(local.all("span").find((node) => node.className === "compact-aside").textContent, "3 tools");
  assert.ok(local.all("span").some((node) => node.className === "dot positive"));
  const remote = rowOf(main, "remote");
  assert.match(remote.textContent, /Auth error/);
  assert.ok(remote.all("span").some((node) => node.className === "dot negative"));
  assert.equal(remote.all("span").find((node) => node.className === "sr-only").textContent, "Auth error");
  assert.ok(remote.all("span").some((node) => node.getAttribute("title") === "401 Unauthorized"));
  assert.equal(remote.all("span").find((node) => node.className === "compact-aside").textContent, "failed");
  assert.match(main.textContent, /Last checked just now/);

  const now = new Date().toISOString();
  api.mcpStatus = async () => statusPayload({ remote: { state: "error", error: "boom", checked_at: now }, local: { state: "unreachable", error: "refused", checked_at: now } });
  const again = await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.match(rowOf(again, "remote").textContent, /Error/);
  assert.match(rowOf(again, "local").textContent, /Unreachable/);
  api.mcpStatus = async () => statusPayload({}, null);
  api.refreshMcpStatus = async () => statusPayload({}, null);
  const none = await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.match(rowOf(none, "local").textContent, /Not checked/);
  assert.match(none.textContent, /Not checked yet/);
  assert.equal(relativeTime("2026-01-01T00:00:00Z", Date.parse("2026-01-01T00:05:00Z")), "5 min ago");
});

test("the list search sticks to the top of the pane", async () => {
  reset();
  const fresh = { state: "connected", checked_at: new Date().toISOString() };
  api.mcpStatus = async () => statusPayload({ local: fresh, remote: fresh });
  const main = await mount(renderMcps, mcpConfig, []);
  await flush();
  const pane = main.all("nav").find((node) => node.className === "entity-list-pane");
  const search = pane.all("input").find((node) => node.getAttribute("type") === "search");
  const checked = pane.all("span").find((node) => node.textContent.startsWith("Last checked"));
  assert.ok(checked);
  const header = search.parentNode;
  assert.equal(header.parentNode, pane);
  assert.ok(header.contains(checked));
  const css = readFileSync(join(root, "css/base.css"), "utf8");
  const rule = css.split("}").find((block) => block.includes(`.entity-list-pane > .${header.className}`));
  assert.match(rule, /position:\s*sticky/);
  assert.match(rule, /top:\s*0\s*;/);
  assert.match(rule, /z-index:\s*1\s*;/);
  assert.match(rule, /background:\s*var\(--bg\)/);
});

test("Check all and the selected server refresh call the API, show Checking while running, and update the chips", async () => {
  reset();
  const fresh = { state: "unreachable", checked_at: new Date().toISOString() };
  api.mcpStatus = async () => statusPayload({ remote: fresh, local: fresh });
  const calls = [];
  let release;
  api.refreshMcpStatus = (names) => {
    calls.push(names);
    return new Promise((resolve) => {
      release = () => resolve(statusPayload(Object.fromEntries((names || ["remote", "local"]).map((name) => [name, { state: "connected", tool_count: 2, error: null, checked_at: new Date().toISOString() }]))));
    });
  };
  const main = await mount(renderMcps, mcpConfig, ["local"]);
  await flush();
  const checkAll = () => buttons(main).find((node) => node.textContent === "Check all" || node.textContent === "Checking…");
  checkAll().fire("click");
  await flush();
  assert.deepEqual(calls, [null]);
  assert.match(rowOf(main, "remote").textContent, /Checking…/);
  assert.equal(checkAll().disabled, true);
  release();
  await flush();
  assert.match(rowOf(main, "remote").textContent, /2 tools/);
  assert.equal(checkAll().textContent, "Check all");

  api.checkMcpDraft = async (name, server) => {
    assert.equal(name, "local");
    assert.equal(server.command, mcpConfig.mcps.local.command);
    return { ok: true, category: "connected", tool_count: 2, tool_details: [] };
  };
  const hash = location.hash;
  button("Check again").fire("click");
  await flush();
  assert.deepEqual(calls.at(-1), ["local"]);
  assert.equal(location.hash, hash);
  assert.match(rowOf(main, "local").textContent, /Checking…/);
  assert.doesNotMatch(rowOf(main, "remote").textContent, /Checking…/);
  release();
  await flush();
  assert.match(rowOf(main, "local").textContent, /Connected/);

  api.refreshMcpStatus = async () => { throw new Error("check timed out"); };
  checkAll().fire("click");
  await flush();
  assert.match(main.textContent, /check timed out/);
  assert.match(rowOf(main, "local").textContent, /Connected/, "a failed refresh keeps the cached chips");
});

test("opening the MCP page checks again only the servers whose cached result is missing or stale", async () => {
  reset();
  const now = Date.now();
  const old = new Date(now - AUTO_CHECK_AFTER_MS - 1000).toISOString();
  assert.deepEqual(staleNames(["a", "b", "c"], { a: { checked_at: new Date(now).toISOString() }, b: { checked_at: old } }, now), ["b", "c"]);
  assert.deepEqual(staleNames(["a"], { a: { checked_at: "not a date" } }, now), ["a"]);

  api.mcpStatus = async () => statusPayload({ remote: { state: "unreachable", checked_at: old }, local: { state: "connected", tool_count: 1, checked_at: new Date().toISOString() } });
  const calls = [];
  api.refreshMcpStatus = async (names) => { calls.push(names); return statusPayload({ remote: { state: "connected", tool_count: 4, checked_at: new Date().toISOString() } }); };
  const main = await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.deepEqual(calls, [["remote"]]);
  assert.match(rowOf(main, "remote").textContent, /4 tools/);
  await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.equal(calls.length, 1, "a server checked automatically a moment ago is not checked again on the next render");
  api.mcpStatus = async () => statusPayload({ remote: { state: "connected", tool_count: 4, checked_at: new Date().toISOString() }, local: { state: "connected", tool_count: 1, checked_at: new Date().toISOString() } });
  await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.equal(calls.length, 1, "a fresh cache is shown without checking again");

  api.mcpStatus = async () => { throw new Error("offline"); };
  await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.equal(calls.length, 1, "a failed load checks nothing");

  resetMcpStatusStore();
  const { ApiError } = await load("core/api.js");
  api.mcpStatus = async () => statusPayload({ remote: { state: "unreachable", checked_at: old } });
  api.refreshMcpStatus = async () => { throw new ApiError(404, "entry not found"); };
  const gone = await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.match(gone.textContent, /no longer configured/);
  assert.ok(buttons(gone).some((node) => node.textContent === "Check all"), "a 404 from a re-check keeps the status controls");
  api.mcpStatus = async () => statusPayload({ remote: { state: "unreachable", checked_at: new Date().toISOString() } });
  const later = await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.doesNotMatch(later.textContent, /no longer configured/, "a successful load clears the old failure");
});

test("a 404 from the status endpoint hides the status controls", async () => {
  reset();
  const { ApiError } = await load("core/api.js");
  api.mcpStatus = async () => { throw new ApiError(404, "Not found"); };
  const main = await mount(renderMcps, mcpConfig, []);
  await flush();
  assert.ok(!buttons(main).some((node) => node.textContent === "Check all"));
  assert.ok(!buttons(main).some((node) => node.attributes["aria-label"]?.startsWith("Check ")));
  assert.doesNotMatch(main.textContent, /Not checked|Last checked/);
  assert.match(rowOf(main, "remote").textContent, /remote/);
});

test("the MCP panel shows the state chip and re-checks the saved server after Check and Save", async () => {
  reset();
  api.secrets = async () => ({ secrets: [] });
  const now = new Date().toISOString();
  api.mcpStatus = async () => statusPayload({ remote: { state: "unreachable", error: "refused", checked_at: now }, local: { state: "connected", checked_at: now } });
  const refreshes = [];
  api.refreshMcpStatus = async (names) => { refreshes.push(names); return statusPayload({ remote: { state: "connected", tool_count: 4, checked_at: new Date().toISOString() } }); };
  api.checkMcpDraft = async () => ({ ok: true, tool_count: 4, tools: [] });
  api.putMcp = async () => {};
  await mount(renderMcps, mcpConfig, ["remote"]);
  await flush();
  assert.match(panel().all("span").find((node) => node.className === "row-status").textContent, /Unreachable/);
  await button("Check").fire("click");
  await flush();
  assert.deepEqual(refreshes, [["remote"]]);
  assert.match(panel().all("span").find((node) => node.className === "row-status").textContent, /Connected/);
  await type(input("URL"), "https://mcp.example/v3");
  await submit();
  await flush();
  assert.deepEqual(refreshes, [["remote"], ["remote"]]);
});

test("MCP header editor shows the Sends preview and saves Bearer references", async () => {
  reset();
  api.secrets = async () => ({ secrets: [{ name: "team-token" }] });
  api.mcpStatus = async () => { throw new Error("offline"); };
  const puts = [];
  api.putMcp = async (...args) => puts.push(args);
  const config = { ...mcpConfig, mcps: { ...mcpConfig.mcps, remote: { type: "http", url: "https://mcp.example/mcp", headers: { Authorization: "Bearer secret:team-token" } } }, mcp_values: { remote: { headers: { Authorization: { kind: "secret", secret: "team-token", prefix: "Bearer", set: true } } } } };
  await mount(renderMcps, config, ["remote"]);
  assert.match(panel().textContent, /Sends: Authorization: Bearer ••••••••/);
  await type(input("URL"), "https://mcp.example/v2");
  await submit();
  assert.deepEqual(puts, [["remote", { type: "http", url: "https://mcp.example/v2", headers: { Authorization: "Bearer secret:team-token" } }]]);
});

test("MCP tags field saves after the server; a rename whose tag save fails keeps the rename notice, and the retry moves to the new name", async () => {
  reset();
  const { ApiError } = await load("core/api.js");
  const calls = [];
  let failTags = true;
  api.secrets = async () => ({ secrets: [] });
  api.tags = async () => ({ tags: { mcp: { remote: ["a"], local: [] } } });
  api.renameMcp = async (from, to) => { calls.push(["rename", from, to]); return { name: to, aliases: [] }; };
  api.putMcp = async (name) => { calls.push(["put", name]); };
  api.putTags = async (kind, name, tags) => {
    calls.push(["tags", kind, name, tags]);
    if (failTags) throw new ApiError(422, "tag 'x' is not allowed");
    return { tags };
  };
  await mount(renderMcps, mcpConfig, ["remote"]);
  assert.match(panel().textContent, /# a/);
  await button("⋯").fire("click");
  await button("Rename", document.body).fire("click");
  assert.equal(input("Name").hidden, false);
  await type(input("Name"), "remote2");
  await button("Add tag").fire("click");
  await type(input("New tag"), "x");
  await input("New tag").fire("keydown", { key: "Enter", preventDefault() {}, stopPropagation() {} });
  await submit();
  assert.match(panel().textContent, /Renamed to remote2/, "the rename notice stays when the tags fail");
  assert.match(panel().textContent, /tag 'x' is not allowed/);
  failTags = false;
  await submit();
  assert.deepEqual(calls, [
    ["rename", "remote", "remote2"],
    ["tags", "mcp", "remote2", ["a", "x"]],
    ["tags", "mcp", "remote2", ["a", "x"]],
  ]);
  assert.equal(location.hash, "#/mcps/remote2", "the retry moves to the new name");
});

test("mcp connect by switches fields", async () => {
  const fields = mcpFields({ type: "http", url: "https://example.com/mcp", command: "runner", args: ["list"] }, []);
  const node = el("div", {}, fields.groups);
  await button("Command", node).fire("click");
  assert.equal(fields.groups[1].hidden, true);
  assert.equal(fields.groups[2].hidden, false);
  assert.equal(input("Command", fields.groups[2]).value, "runner");
  assert.match(fields.groups[2].textContent, /Arguments/);
  assert.deepEqual(fields.read(), { type: "stdio", command: "runner", args: ["list"], env: {} });
  await button("SSE", node).fire("click");
  assert.equal(fields.groups[1].hidden, false);
  assert.equal(fields.groups[2].hidden, true);
  assert.equal(fields.read().type, "sse");
});

test("mcp tools card lists cached tools", async () => {
  reset();
  api.mcpStatus = async () => statusPayload({ remote: {
    state: "connected", tool_count: 1, tools: [{ name: "get_file", description: "Read a file" }],
  } });
  await mount(renderMcps, mcpConfig, ["remote"]);
  assert.match(panel().textContent, /1 tool.*get_file.*Read a file/s);
  await mount(renderMcps, mcpConfig, ["local"]);
  assert.match(panel().textContent, /Check to load tools/);
});

test("mcp tools card offers Check for an unchecked server", async () => {
  reset();
  api.mcpStatus = async () => statusPayload({ remote: { state: "unknown", tools: null } });
  await mount(renderMcps, mcpConfig, ["remote"]);
  const card = panel().all("section").find((node) => node.getAttribute("aria-label") === "Tools for remote");
  button("Check", card);
  assert.match(card.textContent, /Check to load tools/);
  assert.doesNotMatch(card.textContent, /Check failed|Try again/);
});

test("invalid MCP draft check keeps the saved status and tools", async () => {
  reset();
  const calls = [];
  api.checkMcpDraft = async (...args) => calls.push(args);
  api.mcpStatus = async () => statusPayload({ remote: {
    state: "connected", tool_count: 1, tools: [{ name: "get_file" }],
  } });
  await mount(renderMcps, mcpConfig, ["remote"]);
  await type(input("URL"), "");
  await button("Check again").fire("click");
  const header = panel().all("div").find((node) => node.className === "editor-header");
  const card = panel().all("section").find((node) => node.getAttribute("aria-label") === "Tools for remote");
  const check = panel().all("section").find((node) => node.textContent.startsWith("Connection check"));
  assert.deepEqual(calls, []);
  assert.match(header.textContent, /Connected/);
  assert.match(card.textContent, /get_file/);
  assert.doesNotMatch(card.textContent, /URL is required|Try again/);
  assert.match(check.textContent, /URL is required/);
});

test("mcp check fills the tools card for a new server", async () => {
  reset();
  api.checkMcpDraft = async () => ({
    ok: true, category: "connected", tool_count: 1, tool_details: [{ name: "get_file", description: "Read a file" }],
  });
  await mount(renderMcps, mcpConfig, ["new"]);
  await type(input("Command"), "runner");
  await button("Check").fire("click");
  assert.match(panel().textContent, /get_file.*Read a file/s);
});

test("a new MCP server shows Unsaved from typed fields before Command is filled", async () => {
  reset();
  api.secrets = async () => ({ secrets: [] });
  await mount(renderMcps, mcpConfig, ["new"]);
  const unsaved = panel().all("span").find((node) => node.className === "unsaved");
  assert.equal(unsaved.hidden, true);
  await type(input("Name"), "fresh");
  assert.equal(unsaved.hidden, false, "typing a name marks the draft as unsaved");
});

test("mcp header status line shows state text", async () => {
  reset();
  api.mcpStatus = async () => statusPayload({ remote: { state: "connected", tool_count: 1 } });
  await mount(renderMcps, mcpConfig, ["remote"]);
  assert.match(panel().textContent, /Connected/);
  button("Check again");
});

test("mcp tools card shows ten tools, toggles to all, and a search shows every match without the toggle", async () => {
  reset();
  const tools = Array.from({ length: 48 }, (_, index) => ({ name: `tool_${index}`, description: index === 30 ? "Needle" : "" }));
  api.mcpStatus = async () => statusPayload({ remote: { state: "connected", tool_count: 48, tools } });
  await mount(renderMcps, mcpConfig, ["remote"]);
  const card = () => panel().all("section").find((node) => node.getAttribute("aria-label") === "Tools for remote");
  const rowCount = () => card().all("div").filter((node) => node.className === "settings-item-row").length;
  const toggle = () => card().all("button").find((node) => /^Show (all|fewer)/.test(node.textContent));
  assert.equal(rowCount(), 10);
  assert.equal(button("Show all 48 tools", card()).hidden, false);
  assert.doesNotMatch(card().textContent, /not available yet/);
  await button("Show all 48 tools", card()).fire("click");
  assert.equal(rowCount(), 48);
  await button("Show fewer", card()).fire("click");
  assert.equal(rowCount(), 10);
  await type(input("Search tools", card()), "needle");
  assert.equal(rowCount(), 1);
  assert.equal(toggle().hidden, true);
  await type(input("Search tools", card()), "");
  assert.equal(rowCount(), 10);
  assert.equal(toggle().hidden, false);
});

async function mountLibraryPage(render, config, rest, catalog = {}) {
  destroyPeek();
  api.componentsCatalog = async () => catalog;
  api.children = async () => ({ children: [] });
  api.models = async () => ({ models: config.models || {} });
  const main = el("main");
  document.body.replaceChildren(main);
  await render(main, { config, rest, refresh: async () => {}, notice: null });
  return main;
}

test("toolset: the handoff fields sit inside Advanced after Skills reach it as", async () => {
  reset();
  await mountLibraryPage(renderToolsets, {
    prompts: {}, mcps: {}, skills: {}, aliases: {},
    toolsets: { dev: { description: "Dev tools", prompts: [], mcps: [], skills: [], delegates: [], approval: "ask-all", skills_mode: "inline" } },
  }, ["dev"]);
  const advanced = panel().all("details").find((node) => node.all("summary")[0]?.textContent === "Advanced");
  assert.ok(advanced, "Advanced is a details element");
  const handoff = advanced.all("section").find((node) => node.getAttribute("aria-label") === "When it hands work off");
  assert.ok(handoff, "the handoff section is inside Advanced");
  assert.ok(advanced.all("h3").some((node) => node.textContent === "When it hands work off"));
  assert.equal(panel().all("h3").filter((node) => node.textContent === "When it hands work off").length, 1);
  assert.ok(advanced.textContent.indexOf("Skills reach it as") < advanced.textContent.indexOf("When it hands work off"));
});

test("alias: Skills mode sits in Advanced; Model and Runs on are one line each; Browse opens a folder dialog", async () => {
  reset();
  api.browse = async (path) => ({ current: path || "/work", parent: null, directories: [{ name: "api", path: "/work/api", is_dir: true }], files: [] });
  const config = {
    connections: { "claude-cli": { driver: "claude", provider: "claude" } },
    models: {}, toolsets: {}, places: { home: { on: "host", cwd: "/work", roots: ["/work"] } },
    prompts: {}, skills: {}, mcps: {}, pools: {},
    aliases: { plain: { connection: "claude-cli", model: "m", place: "local", cwd: "" } },
  };
  await mountLibraryPage(renderAliases, config, ["plain"], {
    places: [{ name: "home", on: "host" }], toolsets: [], surfaces: [], approval_modes: [], effort_steps: {},
  });
  const advanced = panel().all("details").find((node) => node.all("summary")[0]?.textContent === "Advanced");
  assert.match(advanced.textContent, /Skills mode/);
  const whatItUses = panel().all("section").find((node) => node.all("h3")[0]?.textContent === "What it can use");
  assert.doesNotMatch(whatItUses.textContent, /Skills mode/);

  const rows = panel().all("div").filter((node) => node.className.split(" ").includes("inline-row"));
  assert.equal(rows.length, 2, "Model and Runs on are one row each");
  const [model, runsOn] = rows;
  assert.ok(model.all("button").find((node) => node.getAttribute("aria-label") === "Connection"), "connection picker");
  assert.ok(model.all("input").find((node) => node.getAttribute("aria-label") === "Model"), "model input");
  assert.ok(runsOn.all("button").find((node) => node.getAttribute("aria-label") === "Place"), "place picker");
  const folder = runsOn.all("input").find((node) => node.getAttribute("aria-label") === "Working directory");
  assert.ok(folder, "the folder input keeps its accessible name");
  assert.equal(folder.getAttribute("placeholder"), "Working directory");
  assert.equal(panel().all("span").some((node) => node.className === "field-label" && node.textContent === "Working directory"), false);

  const browse = button("Browse server paths for Working directory", runsOn);
  await browse.fire("click");
  await flush();
  const dialog = document.body.querySelector("dialog");
  assert.ok(dialog, "the folder browser is a dialog");
  assert.equal(dialog.getAttribute("aria-label"), "Choose a folder");
  assert.equal(browse.getAttribute("aria-expanded"), "true");

  let outerKeydowns = 0;
  const onKeydown = () => { outerKeydowns++; };
  document.body.addEventListener("keydown", onKeydown);
  const escape = {
    key: "Escape", bubbles: true, preventDefault() {}, stopPropagation() { this.stopped = true; },
  };
  await dialog.querySelector("input").fire("keydown", { ...escape, isComposing: true });
  assert.equal(dialog.isConnected, true, "IME Escape keeps the dialog open");
  await dialog.querySelector("input").fire("keydown", escape);
  document.body.removeEventListener("keydown", onKeydown);
  assert.equal(dialog.isConnected, false);
  assert.equal(browse.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, browse);
  assert.equal(outerKeydowns, 0, "Escape does not reach the editor");
  assert.equal(folder.value, "");

  await browse.fire("click");
  await flush();
  const reopened = document.body.querySelector("dialog");
  await button("Choose this folder", reopened).fire("click");
  assert.equal(folder.value, "/work");
  assert.equal(reopened.isConnected, false);
  assert.equal(document.activeElement, browse);
});


function mountAliasForm(value, options) {
  const { sections, body } = aliasForm(value, options);
  const form = el("form", {}, sections);
  document.body.replaceChildren(form);
  const model = form.all("div").find((node) => node.className.split(" ").includes("alias-model-row"));
  const runsOn = form.all("div").find((node) => node.className === "inline-row");
  return { body, model, runsOn };
}

const aliasCatalog = { models: [
  { model_ref: "claude/claude-opus-5-5", model: "claude-opus-5-5", driver: "claude",
    connection_options: ["claude", "another"], connections: [{ name: "claude", places: [] }] },
  { model_ref: "codex/gpt-6.2-sol", model: "gpt-6.2-sol", driver: "codex", connections: [{ name: "codex", places: [] }] },
] };
const aliasConnections = { connections: {
  claude: { driver: "claude" }, another: { driver: "claude" }, codex: { driver: "codex" },
} };
const menuChoices = () => document.body.all("button").filter((node) => node.className === "btn search-option");
const menuHeadings = () => document.body.all("div")
  .filter((node) => node.className === "search-menu-group").map((node) => node.textContent);
const menuLabels = () => menuChoices().map((node) => node.all("span")[0].textContent);
const pickOption = async (label) => {
  const option = menuChoices().find((node) => node.all("span")[0].textContent === label);
  assert.ok(option, `Missing picker option: ${label}`);
  await option.fire("click");
};

test("alias form puts Tools from first, above Model, since it decides which rows follow", () => {
  mountAliasForm({ connection: "claude" }, { config: aliasConnections, catalog: aliasCatalog });
  const labels = document.body.all("div").filter((node) => node.className === "prop-label").map((node) => node.textContent);
  assert.equal(labels[0], "Tools from");
  assert.ok(labels.indexOf("Tools from") < labels.indexOf("Model"), `order: ${labels.join(", ")}`);
});

test("Runs on child:<name> browses that child's home", async (t) => {
  reset();
  const childBrowse = t.mock.method(api, "childHomeFolders", async () => ({ path: "C:\\work", directories: [] }));
  const hostBrowse = t.mock.method(api, "browse", async () => ({ current: "/work", directories: [] }));
  const { body, runsOn } = mountAliasForm({ place: "child:win" }, { children: [{ name: "win" }] });
  const browse = async (where) => {
    await button("Browse…", runsOn).fire("click");
    await flush();
    const dialog = document.body.querySelector("dialog");
    assert.ok(dialog.querySelector("header").textContent.includes(where));
    await button("Cancel", dialog).fire("click");
  };

  await browse("on win (child)");
  assert.deepEqual(childBrowse.mock.calls.map(({ arguments: args }) => args), [["win", null]]);
  assert.equal(hostBrowse.mock.callCount(), 0);
  await button("Place", runsOn).fire("click");
  await pickOption("local");
  await browse("on this machine");
  assert.equal(hostBrowse.mock.callCount(), 1);
  await button("Place", runsOn).fire("click");
  await pickOption("child:win");
  await browse("on win (child)");
  assert.equal(childBrowse.mock.callCount(), 2);
  assert.equal(hostBrowse.mock.callCount(), 1);
  assert.equal(body().cwd, null, "Cancel leaves the working directory unchanged");
});

test("flat model selection uses the preferred connection and keeps via choices in catalog order", async () => {
  const catalog = { models: [
    { ...aliasCatalog.models[0], connections: [{ name: "another" }, { name: "claude" }] },
    aliasCatalog.models[1],
  ] };
  const { body, model } = mountAliasForm({ connection: "codex", model: "gpt-6.2-sol" }, {
    config: aliasConnections, catalog,
  });
  const connection = button("Connection", model);
  const picker = button("Model", model);
  assert.equal(connection.hidden, true);
  await picker.fire("click");
  assert.deepEqual(menuHeadings(), ["Claude Code", "Codex"]);
  assert.deepEqual(menuLabels(), ["Opus 5.5", "gpt-6.2-sol", "Other…"]);
  await pickOption("Opus 5.5");
  assert.equal(body().connection, "another");
  assert.equal(body().model, "claude-opus-5-5");
  assert.equal(input("Model", model).hidden, true);
  assert.equal(input("Model", model).getAttribute("required"), null);
  assert.equal(connection.hidden, false);
  assert.match(connection.textContent, /via another/);
  await connection.fire("click");
  assert.deepEqual(menuLabels(), ["claude", "another"]);
  await pickOption("claude");
  assert.equal(body().connection, "claude");
  assert.equal(body().model, "claude-opus-5-5");
  await picker.fire("click");
  await pickOption("gpt-6.2-sol");
  assert.equal(body().connection, "codex");
  assert.equal(body().model, "gpt-6.2-sol");
  assert.equal(connection.hidden, true);
});

const acpConfig = { connections: {
  "antigravity-cli": { driver: "acp", provider: "agy" },
  "cursor-cli": { driver: "acp", provider: "cursor" },
} };
const acpCatalog = { effort_steps: { acp: [] }, models: [
  { model_ref: "antigravity/gemini/pro", model: "gemini/pro", label: "Gemini Pro", driver: "acp",
    connection_options: ["antigravity-cli"], efforts: ["low", "high"] },
  { model_ref: "antigravity/flash", model: "flash", label: "Gemini Flash", driver: "acp",
    connection_options: ["antigravity-cli"], efforts: [] },
  ...[["grok", "Grok 4.7"], ["composer", "Composer 2.5"], ["auto", "Auto"]].map(([model, label]) => ({
    model_ref: `cursor/${model}`, model, label, driver: "acp", connection_options: ["cursor-cli"], efforts: ["medium"],
  })),
] };

test("the flat model menu groups Antigravity and Cursor and filters by provider", async () => {
  const { body, model } = mountAliasForm({ connection: "antigravity-cli" }, {
    config: acpConfig, catalog: { ...acpCatalog, combos: [{ name: "fallback" }] }, isNew: true,
  });
  await button("Model", model).fire("click");
  assert.deepEqual(menuHeadings(), ["Antigravity", "Cursor"]);
  assert.deepEqual(menuLabels(), ["Gemini Pro", "Gemini Flash", "Grok 4.7", "Composer 2.5", "Auto", "Other…"]);
  await type(input("Search options", document.body), "cursor");
  assert.deepEqual(menuHeadings(), ["Cursor"]);
  assert.deepEqual(menuLabels(), ["Grok 4.7", "Composer 2.5", "Auto"]);
  await pickOption("Composer 2.5");
  assert.equal(body().connection, "cursor-cli");
  assert.equal(body().model, "composer");
});

test("flat Thinking follows the selected ACP model and writes reasoning_effort", async () => {
  const { body, model } = mountAliasForm({ connection: "antigravity-cli", model: "gemini/pro" },
    { config: acpConfig, catalog: acpCatalog });
  const thinking = () => document.body.all("div").find((node) => {
    if (node.getAttribute("aria-label") !== "Thinking") return false;
    for (let parent = node; parent; parent = parent.parent) if (parent.hidden) return false;
    return true;
  });
  assert.deepEqual(thinking().all("button").map((node) => node.textContent), ["Default", "Low", "High"]);
  await button("High", thinking()).fire("click");
  assert.equal(body().model, "gemini/pro");
  assert.equal(body().reasoning_effort, "high");
  await button("Default", thinking()).fire("click");
  await button("Model", model).fire("click");
  await pickOption("Gemini Flash");
  assert.equal(thinking(), undefined);
  await button("Model", model).fire("click");
  await pickOption("Gemini Pro");
  assert.ok(thinking());
  await button("Model", model).fire("click");
  await pickOption("Other…");
  await type(input("Model", model), "unknown-model");
  assert.equal(thinking(), undefined);
  assert.equal(body().reasoning_effort, null);
});

test("a new alias opens on the first offered model and lists each model once", async () => {
  const firstModel = { ...aliasCatalog.models[0], connections: [{ name: "another" }, { name: "claude" }] };
  const catalog = { models: [firstModel, aliasCatalog.models[1], firstModel] };
  const { body, model } = mountAliasForm({ connection: "claude" }, { config: aliasConnections, catalog, isNew: true });
  assert.equal(button("Model", model).getAttribute("title"), "Opus 5.5 · Claude Code");
  const connection = button("Connection", model);
  assert.match(connection.textContent, /^via another/);
  assert.equal(body().connection, "another");
  assert.equal(body().model, "claude-opus-5-5");
  await button("Model", model).fire("click");
  assert.deepEqual(menuLabels(), ["Opus 5.5", "gpt-6.2-sol", "Other…"]);
  await pickOption("Other…");
  assert.equal(input("Model", model).hidden, false);
  assert.match(connection.textContent, /^another/);
  assert.equal(body().connection, "another");
});

test("flat defaults fall back to the first connection option without preference data", async () => {
  const catalog = { models: [
    { ...aliasCatalog.models[0], connections: [] },
    { ...aliasCatalog.models[1], connections: undefined, connection_options: ["codex"] },
  ] };
  const { body, model } = mountAliasForm({ connection: "another" }, {
    config: aliasConnections, catalog, isNew: true,
  });
  assert.equal(body().connection, "claude");
  await button("Model", model).fire("click");
  await pickOption("gpt-6.2-sol");
  assert.equal(body().connection, "codex");
});

test("Other… exposes the typed model and all connections even when the catalog offers models", async () => {
  const { body, model } = mountAliasForm({ connection: "claude" }, { config: aliasConnections, catalog: aliasCatalog, isNew: true });
  await button("Model", model).fire("click");
  await pickOption("Other…");
  const custom = input("Model", model);
  assert.equal(custom.hidden, false);
  assert.equal(custom.getAttribute("required"), "");
  await type(custom, "custom-id");
  await button("Connection", model).fire("click");
  assert.deepEqual(menuLabels(), ["claude", "another", "codex"]);
  await pickOption("codex");
  assert.equal(button("Model", model).getAttribute("title"), "Other…");
  assert.equal(body().connection, "codex");
  assert.equal(body().model, "custom-id");
});

test("a saved model outside the catalog opens as Other… and saves unchanged", async () => {
  const { body, model } = mountAliasForm({ connection: "claude", model: "my-model" }, {
    config: aliasConnections, catalog: aliasCatalog,
  });
  assert.equal(button("Model", model).getAttribute("title"), "Other…");
  const custom = input("Model", model);
  assert.equal(custom.hidden, false);
  assert.equal(custom.value, "my-model");
  assert.equal(body().model, "my-model");
  await type(custom, "  my-edited-model  ");
  await button("Connection", model).fire("click");
  await pickOption("codex");
  assert.equal(button("Model", model).getAttribute("title"), "Other…");
  assert.equal(custom.value, "  my-edited-model  ");
  assert.equal(body().model, "my-edited-model");
});

test("a saved non-default serving connection stays selected", () => {
  const { body, model } = mountAliasForm({ connection: "another", model: "claude-opus-5-5" }, {
    config: aliasConnections, catalog: aliasCatalog,
  });
  assert.equal(button("Model", model).getAttribute("title"), "Opus 5.5 · Claude Code");
  assert.match(button("Connection", model).textContent, /via another/);
  assert.equal(body().connection, "another");
});

test("entityPage puts split extras after notices and before the panes", async () => {
  const { entityPage } = await load("components/entity-page.js");
  const notice = el("p", {}, "Notice");
  const otherNotice = el("p", {}, "Another notice");
  const extra = el("p", {}, "Extra");
  const main = await mount((node, context) => entityPage(node, context, {
    route: "test", title: "Test", newLabel: "New", notices: [notice, null, otherNotice], extra,
  }), {}, []);
  assert.equal(main.classList.contains("main--split"), true);
  assert.equal(main.children[1].className, "entity-split-notices");
  assert.deepEqual(main.children[1].children, [notice, otherNotice]);
  assert.equal(main.children[2], extra);
  assert.equal(main.children[3].className, "entity-split");
});
