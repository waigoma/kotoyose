// Sources page (11a: list + detail views): list rendering, update states, Check all / Check now,
// items links/badges, MCP draft enable/discard, Forget source confirmation, empty/error states, nav entry.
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
const { api } = await load("core/api.js");
const { el } = await load("core/dom.js");
const { destroyPeek } = await load("components/peek.js");
const { NAV_GROUPS } = await load("components/nav.js");
const { renderSources } = await load("pages/sources/index.js");

const original = { ...api };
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

async function mount(rest = [], { refresh = async () => {}, notice = null } = {}) {
  destroyPeek();
  const main = el("main");
  document.body.replaceChildren(main);
  await renderSources(main, { config: {}, rest, refresh, notice });
  return main;
}

function reset() {
  Object.assign(api, original);
  location.hash = "";
}

const sampleSourcesPayload = () => ({
  storage: "memory",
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
        { kind: "skill", name: "review", present: true, modified: true },
        { kind: "mcp", name: "docs", present: true, modified: false },
      ],
      drafts: [
        {
          name: "fs",
          server: { type: "stdio", command: "npx", args: ["-y", "@mcp/fs"], env: { API_KEY: "secret:API_KEY" } },
          warnings: ["Needs secret API_KEY", "Requires npx at runtime"],
        },
      ],
      check: {
        checked_at: "2026-12-03T02:15:00Z",
        state: "available",
        latest: "v1.3",
      },
    },
    {
      id: "src-rate",
      origin: { kind: "github", repo: "org/private-pack" },
      label: "github:org/private-pack",
      kind: "imported",
      version: "main @ 1112223",
      installed_at: "2026-12-02T12:00:00Z",
      items: [{ kind: "skill", name: "gone", present: false, modified: false }],
      drafts: [],
      check: {
        checked_at: "2026-12-03T02:20:00Z",
        state: "unknown",
        reason: "rate limited by GitHub; add a token secret",
      },
    },
    {
      id: "src-npm",
      origin: { kind: "npm", package: "@mcp/server", version: "2.0.0" },
      label: "npm:@mcp/server@2.0.0",
      kind: "declared",
      version: "2.0.0",
      installed_at: null,
      items: [{ kind: "mcp", name: "remote-mcp", present: true, modified: false }],
      drafts: [],
      check: {
        checked_at: "2026-12-03T02:25:00Z",
        state: "up_to_date",
      },
    },
  ],
  items: { skills: {}, mcps: {} },
});

test("sources_list_shows_version_and_update_state", async () => {
  reset();
  const payload = sampleSourcesPayload();
  api.sources = async () => payload;
  const checkAllCalls = [];
  api.checkAllSources = async () => {
    checkAllCalls.push(true);
    return {
      checks: {
        "src-gh": { checked_at: "2026-12-03T03:00:00Z", state: "up_to_date" },
      },
    };
  };

  const main = await mount([]);
  const text = main.textContent;
  assert.match(text, /Sources/);
  assert.match(text, /Where imported skills, plugins and MCP servers came from\. Kotoyose never updates them on its own\./);
  assert.match(text, /kept in memory only/i);

  const addLink = main.querySelectorAll("a").find((node) => node.textContent === "Add source");
  assert.ok(addLink, "Add source link present");
  assert.equal(addLink.attributes.href, "#/sources/new");

  const rows = main.querySelectorAll("a").filter((node) => node.attributes.href?.startsWith("#/sources/src-"));
  assert.equal(rows.length, 3);

  const ghRow = rows.find((node) => node.attributes.href === "#/sources/src-gh");
  assert.match(ghRow.textContent, /github:acme\/toolkit\/skills@v1\.2/);
  assert.match(ghRow.textContent, /2 skills · 1 MCP · 1 draft/);
  assert.match(ghRow.textContent, /v1\.2 @ abc1234/);
  assert.match(ghRow.textContent, /Update available: v1\.3/);
  const warnChip = ghRow.querySelectorAll("span").find((node) => node.className.includes("is-warning"));
  assert.ok(warnChip, "available update uses warning tone");

  const rateRow = rows.find((node) => node.attributes.href === "#/sources/src-rate");
  assert.match(rateRow.textContent, /Check failed: rate limited by GitHub; add a token secret/);
  const errChip = rateRow.querySelectorAll("span").find((node) => node.className.includes("is-negative"));
  assert.ok(errChip, "unknown check uses negative tone");
  assert.equal(errChip.attributes.title, "rate limited by GitHub; add a token secret");

  const npmRow = rows.find((node) => node.attributes.href === "#/sources/src-npm");
  assert.match(npmRow.textContent, /Up to date/);
  assert.match(npmRow.textContent, /2\.0\.0/);

  await button("Check all for updates", main).fire("click");
  await flush();
  assert.equal(checkAllCalls.length, 1);
  const updatedGhRow = main.querySelectorAll("a").find((node) => node.attributes.href === "#/sources/src-gh");
  assert.match(updatedGhRow.textContent, /Up to date/);
});

test("source_detail_shows_metadata_items_check_and_update", async () => {
  reset();
  const payload = sampleSourcesPayload();
  payload.storage = "postgres";
  api.sources = async () => payload;
  const checkedIds = [];
  api.checkSource = async (id) => {
    checkedIds.push(id);
    return { check: { checked_at: "2026-12-03T04:00:00Z", state: "up_to_date" } };
  };

  const main = await mount(["src-gh"]);
  assert.doesNotMatch(main.textContent, /kept in memory only/i);
  const view = panel();
  assert.ok(view, "detail peek opened");
  assert.match(view.textContent, /Origin/);
  assert.match(view.textContent, /Version/);
  assert.match(view.textContent, /Installed/);
  assert.match(view.textContent, /Last check/);
  assert.match(view.textContent, /v1\.2 @ abc1234/);
  assert.match(view.textContent, /edited locally/);

  const links = view.querySelectorAll("a").map((node) => node.attributes.href);
  assert.ok(links.includes("#/skills/pdf"), "links to skill pdf");
  assert.ok(links.includes("#/skills/review"), "links to skill review");
  assert.ok(links.includes("#/mcps/docs"), "links to mcp docs");

  await button("Check now").fire("click");
  await flush();
  assert.deepEqual(checkedIds, ["src-gh"]);
  assert.match(panel().textContent, /Up to date/);

  await button("Update…").fire("click");
  assert.equal(location.hash, "#/sources/src-gh/update");

  // Removed item is muted with no link; declared source has no Update… button.
  await mount(["src-rate"]);
  const rateView = panel();
  assert.match(rateView.textContent, /gone/);
  assert.match(rateView.textContent, /removed/);
  assert.ok(!rateView.querySelectorAll("a").some((node) => node.attributes.href === "#/skills/gone"), "removed item is not linked");

  await mount(["src-npm"]);
  assert.ok(!buttons(panel()).some((node) => node.textContent === "Update…"), "declared source hides Update…");
});

test("enable_draft_sends_name", async () => {
  reset();
  const payload = sampleSourcesPayload();
  payload.sources[0].drafts.push({
    name: "remote",
    server: { type: "http", url: "https://mcp.example/v1" },
    warnings: [],
  });
  api.sources = async () => payload;
  const enabled = [];
  const discarded = [];
  const refreshes = [];
  api.enableMcpDraft = async (id, draft, name) => {
    enabled.push([id, draft, name]);
    return { name };
  };
  api.discardMcpDraft = async (id, draft) => {
    discarded.push([id, draft]);
    return { status: "ok" };
  };

  await mount(["src-gh"], { refresh: async (opts) => { refreshes.push(opts); } });
  const view = panel();
  assert.match(view.textContent, /npx -y @mcp\/fs/);
  assert.match(view.textContent, /https:\/\/mcp\.example\/v1/);
  assert.match(view.textContent, /Needs secret API_KEY/);
  assert.match(view.textContent, /Requires npx at runtime/);

  const nameInput = input("Enable as");
  assert.equal(nameInput.value, "fs");
  await type(nameInput, "team-fs");
  await button("Enable").fire("click");
  await flush();

  assert.deepEqual(enabled, [["src-gh", "fs", "team-fs"]]);
  assert.equal(refreshes.length, 1);
  assert.match(panel().textContent, /team-fs/);

  // Discard the remaining draft requires two-step confirm.
  await button("Discard").fire("click");
  assert.deepEqual(discarded, [], "first click arms confirmation");
  await button("Confirm discard").fire("click");
  await flush();
  assert.deepEqual(discarded, [["src-gh", "remote"]]);
});

test("forget_confirms_then_calls_api", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  const forgotten = [];
  api.forgetSource = async (id) => {
    forgotten.push(id);
    return { detached: [] };
  };

  await mount(["src-gh"]);
  const view = panel();
  assert.match(view.textContent, /Keeps the skills and MCP servers; only the link to the source is removed\./);

  await button("Forget source").fire("click");
  assert.deepEqual(forgotten, [], "first click only arms Forget source");
  await button("Confirm forget").fire("click");
  await flush();
  assert.deepEqual(forgotten, ["src-gh"]);
  assert.equal(location.hash, "#/sources");
});

test("sources_list_empty_error_and_nav", async () => {
  reset();
  api.sources = async () => ({ storage: "postgres", sources: [], items: { skills: {}, mcps: {} } });
  let main = await mount([]);
  assert.match(main.textContent, /No sources/i);
  assert.equal(button("Check all for updates", main).disabled, true);

  api.sources = async () => { throw new Error("backend down"); };
  main = await mount([]);
  assert.match(main.textContent, /backend down/);

  api.sources = async () => sampleSourcesPayload();
  await mount(["does-not-exist"]);
  assert.match(panel().textContent, /Source "does-not-exist" not found\./);

  const library = NAV_GROUPS.find((group) => group.label === "Library");
  assert.ok(library, "Library nav group exists");
  const keys = library.items.map((item) => item.key);
  assert.deepEqual(keys, ["prompts", "skills", "mcps", "sources"]);
  const sourcesItem = library.items.find((item) => item.key === "sources");
  assert.deepEqual(sourcesItem, { key: "sources", label: "Sources" });
  destroyPeek();
});
