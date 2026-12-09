// Skills / MCPs ページ連携 (11c): ソースチップ、詳細の Installed from (読み取り専用・宣言フォーム)、
// MCP 下書き行 (A1: detail.js と同一の有効化フローを共有)、/admin/sources 不在時のフォールバック。
import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { installFakeDom, flush } from "./support/fake-dom.mjs";

installFakeDom();
globalThis.window = { confirm: () => { throw new Error("window.confirm must not be used"); } };
globalThis.requestAnimationFrame = (callback) => callback();
globalThis.location = { hash: "" };

const root = process.argv[2] || join(process.cwd(), "assets/console");
const load = (module) => import(pathToFileURL(join(root, "js", module)));
const { api, ApiError } = await load("core/api.js");
const { el } = await load("core/dom.js");
const { destroyPeek, isPeekOpen } = await load("components/peek.js");
const { renderSkills } = await load("pages/skills/index.js");
const { renderMcps } = await load("pages/mcps/index.js");
const { resetMcpStatusStore } = await load("pages/mcps/status.js");
const { loadSourceIndex, sourceChip, installedFromSection } = await load("pages/sources/badges.js");
const { draftCard } = await load("pages/sources/detail.js");

const original = { ...api };
const panel = () => document.body.all("aside")[0];
const buttons = (rootNode) => rootNode.all("button");
const button = (label, rootNode = panel()) => {
  const found = buttons(rootNode).find((node) => node.textContent === label);
  assert.ok(found, `Missing button: ${label}`);
  return found;
};
const input = (label, rootNode = panel()) => {
  const found = [...rootNode.all("input"), ...rootNode.all("textarea"), ...rootNode.all("select")]
    .find((node) => node.attributes["aria-label"] === label);
  assert.ok(found, `Missing input: ${label}`);
  return found;
};
const type = async (node, value) => {
  node.value = value;
  await node.fire("input", { bubbles: true, stopPropagation() { this.stopped = true; } });
};
const chooseSelect = async (node, value) => {
  node.value = value;
  await node.fire("change", { bubbles: true, stopPropagation() { this.stopped = true; } });
};

async function mount(render, config, rest = [], { refresh = async () => {}, notice = null } = {}) {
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
  api.mcpStatus = async () => ({ checked_at: null, items: {} });
  api.secrets = async () => ({ secrets: [{ name: "gh-token" }, { name: "api-key" }] });
  location.hash = "";
}

const sampleSourcesPayload = () => ({
  storage: "postgres",
  sources: [
    {
      id: "src-gh",
      origin: { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2" },
      label: "github:acme/toolkit/skills@v1.2",
      kind: "imported",
      version: "v1.2 @ abc1234",
      installed_at: "2026-12-03T01:00:00Z",
      items: [
        { kind: "skill", name: "pdf", present: true, modified: false },
        { kind: "mcp", name: "imported-mcp", present: true, modified: false },
      ],
      drafts: [
        { name: "fs", server: { type: "stdio", command: "npx", args: ["-y", "@mcp/fs"] }, warnings: ["Needs secret API_KEY", "Requires npx at runtime"] },
        { name: "remote-draft", server: { type: "http", url: "https://draft.example/mcp" }, warnings: [] },
      ],
      check: { checked_at: "2026-12-03T02:15:00Z", state: "available", latest: "v1.3" },
    },
    {
      id: "src-local",
      origin: { kind: "local", path: "/opt/local-skills" },
      label: "local:/opt/local-skills",
      kind: "imported",
      version: "sha256:1234abcd",
      installed_at: "2026-12-03T01:30:00Z",
      items: [{ kind: "skill", name: "local-kit", present: true, modified: false }],
      drafts: [],
      check: { checked_at: "2026-12-03T02:20:00Z", state: "up_to_date" },
    },
    {
      id: "src-decl",
      origin: { kind: "npm", package: "@mcp/declared", version: "1.0.0" },
      label: "npm:@mcp/declared@1.0.0",
      kind: "declared",
      version: "1.0.0",
      installed_at: null,
      items: [{ kind: "mcp", name: "declared-mcp", present: true, modified: false }],
      drafts: [],
      check: { checked_at: "2026-12-03T02:25:00Z", state: "available", latest: "2.0.0" },
    },
  ],
  items: {
    skills: {
      pdf: { source_id: "src-gh", label: "github:acme/toolkit/skills@v1.2", version: "v1.2 @ abc1234", update: "available" },
      "local-kit": { source_id: "src-local", label: "local:/opt/local-skills", version: "sha256:1234abcd", update: "up_to_date" },
    },
    mcps: {
      "imported-mcp": { source_id: "src-gh", label: "github:acme/toolkit/skills@v1.2", version: "v1.2 @ abc1234", update: "available" },
      "declared-mcp": { source_id: "src-decl", label: "npm:@mcp/declared@1.0.0", version: "1.0.0", update: "available" },
    },
  },
});

const skillsConfig = {
  aliases: {},
  skills: {
    pdf: { description: "PDF skill" },
    "local-kit": { description: "Local skill" },
    manual: { description: "Hand-made skill" },
  },
};

const mcpsConfig = {
  aliases: {},
  mcps: {
    "imported-mcp": { type: "stdio", command: "node", args: ["server.js"], env: {} },
    "declared-mcp": { type: "stdio", command: "npx", args: ["-y", "@mcp/declared"], env: {} },
    "plain-mcp": { type: "http", url: "https://plain.example/mcp", headers: {} },
  },
  mcp_values: {},
};

test("skills_list_shows_source_chip", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.libraryList = async () => ({
    storage: "postgres",
    items: {
      pdf: { mode: "managed", exists: true, file_count: 2, missing_content: false },
      "local-kit": { mode: "managed", exists: true, file_count: 1, missing_content: false },
      manual: { mode: "managed", exists: true, file_count: 1, missing_content: false },
    },
  });
  api.libraryEntry = async (kind, name) => ({
    kind, name, mode: "managed", description: skillsConfig.skills[name].description,
    storage: "postgres", exists: true, content: "# Skill", files: [{ path: "SKILL.md", size: 7 }],
  });

  const main = await mount(renderSkills, skillsConfig, []);
  const rowOf = (name) => main.all("a").find((node) => node.attributes.href === `#/skills/${name}`);

  const pdfRow = rowOf("pdf");
  assert.match(pdfRow.getAttribute("title") || "", /GitHub · v1\.2 @ abc1234/);
  assert.match(pdfRow.getAttribute("title") || "", /abc1234 · Update available/);
  assert.match(pdfRow.textContent, /Managed/);


  const localRow = rowOf("local-kit");
  assert.match(localRow.getAttribute("title") || "", /Local · sha256:1234abcd/);
  assert.doesNotMatch(localRow.getAttribute("title") || "", /Update available/);
  assert.match(localRow.textContent, /Managed/);

  const manualRow = rowOf("manual");
  assert.doesNotMatch(manualRow.getAttribute("title") || "", /GitHub|Local|npm|Marketplace|Update available/);
  assert.match(manualRow.textContent, /Managed/);

  // Skill detail shows read-only "Installed from" with link to Sources; untracked skill does not.
  await mount(renderSkills, skillsConfig, ["pdf"]);
  const pdfDetail = panel();
  assert.match(pdfDetail.textContent, /Installed from/);
  assert.match(pdfDetail.textContent, /github:acme\/toolkit\/skills@v1\.2/);
  assert.match(pdfDetail.textContent, /v1\.2 @ abc1234/);
  assert.match(pdfDetail.textContent, /Update available/);
  const sourceLink = pdfDetail.all("a").find((node) => node.attributes.href === "#/sources/src-gh");
  assert.ok(sourceLink, "skill detail links to its source in #/sources");

  await mount(renderSkills, skillsConfig, ["manual"]);
  assert.doesNotMatch(panel().textContent, /Installed from/);

  // Direct badges helpers contract.
  assert.equal(sourceChip(null), null);
  const lookup = await loadSourceIndex();
  assert.equal(lookup("skills", "pdf").source_id, "src-gh");
});

test("mcp_page_installed_from_saves_origin", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  const writes = [];
  const refreshes = [];
  let failBody = false;
  let failOrigin = false;
  api.putMcp = async (name, body) => {
    writes.push(["mcp", name, body]);
    if (failBody) throw new ApiError(422, "definition rejected");
  };
  api.putMcpOrigin = async (name, origin) => {
    writes.push(["origin", name, origin]);
    if (failOrigin) throw new ApiError(422, "origin rejected");
  };
  api.deleteMcpOrigin = async (name) => { writes.push(["clear", name]); };

  const main = await mount(renderMcps, mcpsConfig, []);
  const rowOf = (name) => main.all("a").find((node) => node.attributes.href === `#/mcps/${name}`);
  await flush();
  const imported = rowOf("imported-mcp");
  assert.equal(imported.all("span").find((node) => node.className === "row-title").textContent, "imported-mcp");
  assert.doesNotMatch(imported.textContent, /GitHub|Update available/);
  assert.ok(!imported.all("span").some((node) => node.className.includes("source-chip")));
  assert.match(imported.getAttribute("title"), /GitHub · v1\.2 @ abc1234 · Update available/);
  assert.match(rowOf("declared-mcp").getAttribute("title"), /npm · 1\.0\.0 · Update available/);
  assert.doesNotMatch(rowOf("plain-mcp").getAttribute("title"), /GitHub|npm|Update available/);

  await mount(renderMcps, mcpsConfig, ["plain-mcp"], { refresh: async () => { refreshes.push(true); } });
  const form = panel().all("form")[0];
  const header = form.children[0];
  assert.equal(header.className, "editor-header");
  const outerSave = button("Save", header);
  const unsaved = header.all("span").find((node) => node.className === "unsaved");
  const submit = () => form.fire("submit", { preventDefault() {} });
  assert.deepEqual(buttons(form).filter((node) => node.textContent === "Save"), [outerSave]);
  assert.equal(outerSave.disabled, true);
  assert.equal(button("Clear").hidden, true, "Clear is hidden before an origin exists");

  await type(input("Package"), "@modelcontextprotocol/server-filesystem");
  await type(input("Version"), "1.0.0");
  assert.equal(outerSave.disabled, false);
  assert.equal(unsaved.hidden, false);
  // The definition changes too, so the first save writes it before the origin.
  await type(input("URL"), "https://plain.example/v2/mcp");
  const body = { ...mcpsConfig.mcps["plain-mcp"], url: "https://plain.example/v2/mcp" };
  const mcpWrite = ["mcp", "plain-mcp", body];
  const npmWrite = ["origin", "plain-mcp",
    { kind: "npm", package: "@modelcontextprotocol/server-filesystem", version: "1.0.0" }];

  failBody = true;
  await submit();
  assert.match(header.textContent, /definition rejected/);
  assert.deepEqual(writes.splice(0), [mcpWrite], "a failed definition write stops the origin write");
  failBody = false;
  failOrigin = true;
  await submit();
  assert.match(header.textContent, /origin rejected/);
  assert.equal(outerSave.disabled, false);
  assert.equal(unsaved.hidden, false);
  assert.deepEqual(writes.splice(0), [mcpWrite, npmWrite]);
  assert.equal(refreshes.length, 0);
  failOrigin = false;
  await submit();
  assert.deepEqual(writes.splice(0), [npmWrite], "the retry completes the origin save");
  assert.equal(refreshes.length, 1);
  assert.equal(unsaved.hidden, true);
  assert.equal(button("Clear").hidden, false);

  await button("Clear").click();
  await flush();
  assert.equal(unsaved.hidden, false);
  assert.deepEqual(writes, [], "Clear is staged until the header Save");
  await button("Undo clear").click();
  await flush();
  assert.equal(unsaved.hidden, true);
  await button("Clear").click();
  await flush();
  await submit();
  assert.deepEqual(writes.splice(0), [["clear", "plain-mcp"]], "the definition is already saved, so only the origin is cleared");
  assert.equal(refreshes.length, 2);
  assert.equal(button("Clear").hidden, true);

  await chooseSelect(input("Kind"), "github");
  await type(input("Repository"), "not-a-repo");
  await submit();
  assert.deepEqual(writes.splice(0), [], "invalid repo is rejected before any write");
  assert.match(header.textContent, /owner\/repo/i);

  await type(input("Repository"), "acme/mcp-server");
  await type(input("Version"), "v2.1.0");
  await chooseSelect(input("Token secret"), "gh-token");
  await submit();
  assert.deepEqual(writes, [[
    "origin", "plain-mcp",
    { kind: "github", repo: "acme/mcp-server", reference: "v2.1.0", token_secret: "gh-token" },
  ]]);

  // Existing declared MCP pre-fills the form and offers Clear.
  await mount(renderMcps, mcpsConfig, ["declared-mcp"]);
  assert.equal(input("Kind").value, "npm");
  assert.equal(input("Package").value, "@mcp/declared");
  assert.equal(input("Version").value, "1.0.0");
  assert.equal(button("Clear").hidden, false);
  assert.ok(panel().all("a").some((node) => node.attributes.href === "#/sources/src-decl"));

  // Imported MCP shows read-only origin + link to #/sources (no Save/Clear form).
  await mount(renderMcps, mcpsConfig, ["imported-mcp"]);
  const importedView = panel();
  assert.match(importedView.textContent, /Installed from/);
  assert.match(importedView.textContent, /github:acme\/toolkit\/skills@v1\.2/);
  assert.ok(importedView.all("a").some((node) => node.attributes.href === "#/sources/src-gh"));
  assert.deepEqual(buttons(importedView).filter((node) => node.textContent === "Save"), [button("Save", importedView)]);
  assert.ok(!buttons(importedView).some((node) => node.textContent === "Clear"));

  // Direct call to installedFromSection takes explicit source (no WeakMap side channel).
  const directImported = installedFromSection({
    view: { source_id: "src-gh", label: "github:acme/toolkit", version: "v1.0", update: null },
    source: { id: "src-gh", kind: "imported", label: "github:acme/toolkit", version: "v1.0" },
    secrets: ["gh-token"],
  }).node;
  assert.match(directImported.textContent, /github:acme\/toolkit/);
  assert.ok(directImported.all("a").some((node) => node.attributes.href === "#/sources/src-gh"));
  assert.ok(!buttons(directImported).some((node) => node.textContent === "Save"));

  const directDeclared = installedFromSection({
    view: { source_id: "src-decl", label: "npm:@mcp/direct@2.0.0", version: "2.0.0", update: null },
    source: {
      id: "src-decl",
      kind: "declared",
      origin: { kind: "npm", package: "@mcp/direct", version: "2.0.0" },
    },
    secrets: ["gh-token"],
  }).node;
  assert.equal(input("Package", directDeclared).value, "@mcp/direct");
  assert.equal(input("Version", directDeclared).value, "2.0.0");
  assert.equal(button("Clear", directDeclared).hidden, false);
});

test("mcp_page_shows_draft_rows_and_enables_via_shared_flow", async () => {
  reset();
  const payload = sampleSourcesPayload();
  payload.sources[0].drafts[0].warnings.push("<img src=x onerror=alert(1)>");
  api.sources = async () => payload;

  const enabled = [];
  const discarded = [];
  const refreshes = [];
  api.enableMcpDraft = async (id, draft, name) => { enabled.push([id, draft, name]); return { name }; };
  api.discardMcpDraft = async (id, draft) => { discarded.push([id, draft]); return { status: "ok" }; };

  // Drafts appear even when config.mcps is empty; they never live in config.mcps.
  const main = await mount(renderMcps, { aliases: {}, mcps: {}, mcp_values: {} }, [], {
    refresh: async (opts) => { refreshes.push(opts); },
  });
  assert.match(main.textContent, /Draft MCP servers/);
  assert.match(main.textContent, /fs/);
  assert.match(main.textContent, /npx -y @mcp\/fs/);
  assert.match(main.textContent, /Draft/);
  assert.match(main.textContent, /remote-draft/);
  assert.match(main.textContent, /https:\/\/draft\.example\/mcp/);

  const enableButtons = buttons(main).filter((node) => node.textContent === "Enable…");
  assert.equal(enableButtons.length, 2, "each draft row has an Enable… action");

  // Open the shared enable flow for "fs".
  await enableButtons[0].fire("click");
  const draftPeek = panel();
  assert.ok(isPeekOpen(), "draft enable flow opens in side peek");
  assert.match(draftPeek.textContent, /npx -y @mcp\/fs/);
  assert.match(draftPeek.textContent, /Needs secret API_KEY/);
  assert.match(draftPeek.textContent, /<img src=x onerror=alert\(1\)>/);
  assert.equal(draftPeek.all("img").length, 0, "hostile warning text renders as plain text");
  assert.ok(draftPeek.all("a").some((node) => node.attributes.href === "#/sources/src-gh"));

  const enableAs = input("Enable fs as");
  assert.equal(enableAs.value, "fs");
  await type(enableAs, "my-fs");
  await button("Enable").fire("click");
  await flush();

  assert.deepEqual(enabled, [["src-gh", "fs", "my-fs"]]);
  assert.deepEqual(refreshes, [{ notice: 'Enabled MCP server "my-fs".' }]);
  assert.equal(isPeekOpen(), false, "peek closes after enabling draft");
  assert.equal(buttons(main).filter((node) => node.textContent === "Enable…").length, 1, "enabled draft row removed");

  // Discard the second draft via the same flow's two-step Discard button.
  await buttons(main).find((node) => node.textContent === "Enable…").fire("click");
  await button("Discard").fire("click");
  assert.deepEqual(discarded, [], "first click only arms Discard");
  await button("Confirm discard").fire("click");
  await flush();

  assert.deepEqual(discarded, [["src-gh", "remote-draft"]]);
  assert.equal(isPeekOpen(), false);
  assert.doesNotMatch(main.textContent, /Draft MCP servers/, "drafts card disappears when none remain");
});

test("pages_render_without_sources_endpoint", async () => {
  reset();
  api.sources = async () => { throw new ApiError(404, "Not Found"); };
  api.libraryEntry = async (kind, name) => ({
    kind, name, mode: "managed", description: "PDF skill",
    storage: "postgres", exists: true, content: "# PDF", files: [{ path: "SKILL.md", size: 5 }],
  });

  assert.equal(await loadSourceIndex(), null);

  const skillsMain = await mount(renderSkills, skillsConfig, []);
  assert.match(skillsMain.textContent, /pdf/);
  assert.equal(skillsMain.all("span").filter((node) => node.className.includes("source-chip")).length, 0);
  assert.doesNotMatch(skillsMain.textContent, /GitHub|Local ·|npm ·|Update available/);

  await mount(renderSkills, skillsConfig, ["pdf"]);
  assert.doesNotMatch(panel().textContent, /Installed from/);

  const mcpsMain = await mount(renderMcps, mcpsConfig, []);
  assert.match(mcpsMain.textContent, /plain-mcp/);
  assert.equal(mcpsMain.all("span").filter((node) => node.className.includes("source-chip")).length, 0);
  assert.doesNotMatch(mcpsMain.textContent, /Draft MCP servers|Enable…|GitHub|npm ·|Update available/);

  await mount(renderMcps, mcpsConfig, ["plain-mcp"]);
  assert.doesNotMatch(panel().textContent, /Installed from/);
  assert.equal(button("Save").disabled, true);
  assert.ok(!buttons(panel()).some((node) => node.textContent === "Clear"));
});

test("mcp_page_loads_sources_in_parallel_without_delaying_list", async () => {
  reset();
  let resolveSources;
  api.sources = () => new Promise((resolve) => { resolveSources = resolve; });

  // MCP list renders immediately even while /admin/sources is still pending.
  const main = await mount(renderMcps, mcpsConfig, []);
  const rowOf = (name) => main.all("a").find((node) => node.attributes.href === `#/mcps/${name}`);
  assert.ok(rowOf("imported-mcp"), "MCP rows render before /admin/sources resolves");
  assert.ok(rowOf("plain-mcp"));
  assert.doesNotMatch(main.textContent, /Draft MCP servers|GitHub ·|npm ·/);

  // Once /admin/sources arrives, row source tooltips and drafts appear.
  resolveSources(sampleSourcesPayload());
  await flush();
  assert.match(rowOf("imported-mcp").getAttribute("title"), /GitHub · v1\.2 @ abc1234/);
  assert.match(rowOf("declared-mcp").getAttribute("title"), /npm · 1\.0\.0/);
  assert.match(main.textContent, /Draft MCP servers/);
  assert.match(main.textContent, /fs/);

  // Opening an MCP detail peek is also not blocked by a slow /admin/sources.
  let resolveDetailSources;
  api.sources = () => new Promise((resolve) => { resolveDetailSources = resolve; });
  await mount(renderMcps, mcpsConfig, ["imported-mcp"]);
  assert.ok(isPeekOpen(), "MCP editor peek opens before /admin/sources resolves");
  assert.doesNotMatch(panel().textContent, /Installed from/);

  resolveDetailSources(sampleSourcesPayload());
  await flush();
  assert.match(panel().textContent, /Installed from/);
  assert.match(panel().textContent, /github:acme\/toolkit\/skills@v1\.2/);
  assert.ok(panel().all("a").some((node) => node.attributes.href === "#/sources/src-gh"));
});

test("draft_card_awaits_callbacks_and_surfaces_rejections", async () => {
  reset();
  api.enableMcpDraft = async (_id, _draft, name) => ({ name });
  api.discardMcpDraft = async () => ({ status: "ok" });

  const source = sampleSourcesPayload().sources[0];
  const draft = source.drafts[0];

  // Rejecting onDraftDiscarded is awaited and shown in the card's error area.
  const card = draftCard(source, draft, {
    onDraftEnabled: async () => { throw new Error("enable refresh failed"); },
    onDraftDiscarded: async () => { throw new Error("discard refresh failed"); },
  });
  const errorArea = () => card.all("p").find((node) => node.attributes.role === "alert");

  await button("Discard", card).fire("click");
  await button("Confirm discard", card).fire("click");
  await flush();
  assert.match(errorArea().textContent, /discard refresh failed/);
  assert.equal(button("Discard", card).disabled, false);
  assert.equal(button("Enable", card).disabled, false);
  assert.equal(input("Enable fs as", card).disabled, false);

  // Rejecting onDraftEnabled is awaited and shown in the same error area.
  await button("Enable", card).fire("click");
  await flush();
  assert.match(errorArea().textContent, /enable refresh failed/);
  assert.equal(button("Enable", card).disabled, false);
  assert.equal(button("Discard", card).disabled, false);
  assert.equal(input("Enable fs as", card).disabled, false);

  // Through the MCPs draft peek: a refresh() failure on Discard stays visible in the peek.
  api.sources = async () => sampleSourcesPayload();
  const main = await mount(renderMcps, { aliases: {}, mcps: {}, mcp_values: {} }, [], {
    refresh: async () => { throw new Error("reload failed"); },
  });
  await buttons(main).find((node) => node.textContent === "Enable…").fire("click");
  await button("Discard").fire("click");
  await button("Confirm discard").fire("click");
  await flush();
  assert.equal(isPeekOpen(), true, "peek stays open so the error stays visible");
  assert.match(panel().textContent, /reload failed/);
  destroyPeek();
});

test("draft_peek_on_close_restores_mcps_hash_only_when_opened_from_mcps", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  const closeButton = () => buttons(panel()).find((node) => node.attributes["aria-label"] === "Close panel");

  // Opened from #/mcps: closing restores #/mcps if the hash drifted.
  location.hash = "#/mcps";
  const mainFromList = await mount(renderMcps, mcpsConfig, []);
  await buttons(mainFromList).find((node) => node.textContent === "Enable…").fire("click");
  assert.ok(isPeekOpen());
  location.hash = "#/mcps/drifted";
  await closeButton().fire("click");
  assert.equal(location.hash, "#/mcps");

  // Opened from another hash (e.g. #/mcps/plain-mcp): closing leaves the hash alone.
  location.hash = "#/mcps/plain-mcp";
  const mainFromEditor = await mount(renderMcps, mcpsConfig, []);
  await buttons(mainFromEditor).find((node) => node.textContent === "Enable…").fire("click");
  assert.ok(isPeekOpen());
  await closeButton().fire("click");
  assert.equal(location.hash, "#/mcps/plain-mcp");
  destroyPeek();
});
