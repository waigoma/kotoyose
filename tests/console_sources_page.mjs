// Sources page (11a list + detail, 11b add + update flows): list rendering, update states,
// Check all / Check now, items links/badges, MCP draft enable/discard, Forget source, focus/busy/errors,
// add wizard (GitHub / marketplace / npm / local), preview conflicts, update mode local-edits choice.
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
const { destroyPeek, isPeekDirty, isPeekOpen } = await load("components/peek.js");
const { NAV_GROUPS } = await load("components/nav.js");
const { renderSources } = await load("pages/sources/index.js");

const original = { ...api };
const panel = () => document.body.all("aside")[0];
const buttons = (rootNode) => rootNode.all("button");
const button = (label, rootNode = panel()) => {
  const found = buttons(rootNode).find((node) => node.textContent === label);
  assert.ok(found, `Missing button: ${label}`);
  return found;
};
const input = (label, rootNode = panel()) => {
  const found = [
    ...rootNode.all("input"),
    ...rootNode.all("textarea"),
    ...rootNode.all("select"),
  ].find((node) => node.attributes["aria-label"] === label);
  assert.ok(found, `Missing input: ${label}`);
  return found;
};
const type = async (node, value) => {
  node.value = value;
  await node.fire("input", { bubbles: true });
};
const chooseSelect = async (node, value) => {
  node.value = value;
  await node.fire("change", { bubbles: true });
};
const setChecked = async (node, checked) => {
  node.checked = checked;
  await node.fire("change", { bubbles: true });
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

  const addLink = main.all("a").find((node) => node.textContent === "Add source");
  assert.ok(addLink, "Add source link present");
  assert.equal(addLink.attributes.href, "#/sources/new");

  const rows = main.all("a").filter((node) => node.attributes.href?.startsWith("#/sources/src-"));
  assert.equal(rows.length, 3);

  const ghRow = rows.find((node) => node.attributes.href === "#/sources/src-gh");
  assert.match(ghRow.textContent, /github:acme\/toolkit\/skills@v1\.2/);
  assert.match(ghRow.textContent, /2 skills · 1 MCP · 1 draft/);
  assert.match(ghRow.textContent, /v1\.2 @ abc1234/);
  assert.match(ghRow.textContent, /Update available: v1\.3/);
  const warnChip = ghRow.all("span").find((node) => node.className.includes("is-warning"));
  assert.ok(warnChip, "available update uses warning tone");

  const rateRow = rows.find((node) => node.attributes.href === "#/sources/src-rate");
  assert.match(rateRow.textContent, /Check failed: rate limited by GitHub; add a token secret/);
  const errChip = rateRow.all("span").find((node) => node.className.includes("is-negative"));
  assert.ok(errChip, "unknown check uses negative tone");
  assert.equal(errChip.attributes.title, "rate limited by GitHub; add a token secret");

  const npmRow = rows.find((node) => node.attributes.href === "#/sources/src-npm");
  assert.match(npmRow.textContent, /Up to date/);
  assert.match(npmRow.textContent, /2\.0\.0/);

  await button("Check all for updates", main).fire("click");
  await flush();
  assert.equal(checkAllCalls.length, 1);
  const updatedGhRow = main.all("a").find((node) => node.attributes.href === "#/sources/src-gh");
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

  const links = view.all("a").map((node) => node.attributes.href);
  assert.ok(links.includes("#/skills/pdf"), "links to skill pdf");
  assert.ok(links.includes("#/skills/review"), "links to skill review");
  assert.ok(links.includes("#/mcps/docs"), "links to mcp docs");

  await button("Update…").fire("click");
  assert.equal(location.hash, "#/sources/src-gh/update");

  // An up-to-date source has nothing to update, so the button goes away.
  await mount(["src-gh"]);
  await button("Check now").fire("click");
  await flush();
  assert.deepEqual(checkedIds, ["src-gh"]);
  assert.match(panel().textContent, /Up to date/);
  assert.ok(!buttons(panel()).some((node) => node.textContent === "Update…"), "up-to-date source hides Update…");

  // Removed item is muted with no link; declared source has no Update… button.
  await mount(["src-rate"]);
  const rateView = panel();
  assert.match(rateView.textContent, /gone/);
  assert.match(rateView.textContent, /removed/);
  assert.ok(!rateView.all("a").some((node) => node.attributes.href === "#/skills/gone"), "removed item is not linked");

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

  const nameInput = input("Enable fs as");
  assert.equal(nameInput.value, "fs");
  const remoteInput = input("Enable remote as");
  assert.equal(remoteInput.value, "remote");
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

test("sources_list_retry_button_reloads_after_error", async () => {
  reset();
  let calls = 0;
  api.sources = async () => {
    calls += 1;
    if (calls === 1) throw new Error("temporary outage");
    return sampleSourcesPayload();
  };

  const main = await mount([]);
  assert.match(main.textContent, /temporary outage/);
  await button("Retry", main).fire("click");
  await flush();
  assert.equal(calls, 2);
  assert.match(main.textContent, /github:acme\/toolkit\/skills@v1\.2/);
  destroyPeek();
});

test("detail_actions_update_in_place_and_manage_focus", async () => {
  reset();
  const payload = sampleSourcesPayload();
  payload.sources[0].drafts.push({
    name: "remote",
    server: { type: "http", url: "https://mcp.example/v1" },
    warnings: [],
  });
  api.sources = async () => payload;
  api.checkSource = async () => ({ check: { checked_at: "2026-12-03T04:00:00Z", state: "up_to_date" } });
  api.enableMcpDraft = async (_id, _draft, name) => ({ name });
  api.discardMcpDraft = async () => ({ status: "ok" });

  await mount(["src-gh"]);
  assert.equal(typeof panel().querySelectorAll("button").find, "undefined", "fake DOM querySelectorAll returns NodeList-like without .find");
  const peekBody = panel().all("div").find((node) => node.className.includes("peek-body"));
  assert.ok(peekBody, "peek body exists");
  peekBody.scrollTop = 120;

  // Check now updates in place without resetting scrollTop and keeps focus on Check now.
  const checkBtn = button("Check now");
  checkBtn.focus();
  await checkBtn.fire("click");
  await flush();
  assert.equal(peekBody.scrollTop, 120, "in-place check preserves peek scrollTop");
  assert.equal(document.activeElement?.textContent, "Check now", "focus stays on Check now");

  // Enabling first draft moves focus to remaining draft input without resetting scrollTop.
  await button("Enable").fire("click");
  await flush();
  assert.equal(peekBody.scrollTop, 120, "in-place draft enable preserves peek scrollTop");
  assert.equal(document.activeElement?.attributes["aria-label"], "Enable remote as", "focus moves to remaining draft input");

  // Discarding the last draft moves focus to a sensible control inside the panel.
  await button("Discard").fire("click");
  await button("Confirm discard").fire("click");
  await flush();
  assert.equal(peekBody.scrollTop, 120, "in-place draft discard preserves peek scrollTop");
  assert.equal(document.activeElement?.textContent, "Check now", "focus moves to Check now when no drafts remain");
  destroyPeek();
});

test("detail_action_errors_and_busy_disable_all_controls", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();

  let rejectCheck;
  api.checkSource = () => new Promise((_, reject) => { rejectCheck = reject; });
  let rejectEnable;
  api.enableMcpDraft = () => new Promise((_, reject) => { rejectEnable = reject; });
  let rejectDiscard;
  api.discardMcpDraft = () => new Promise((_, reject) => { rejectDiscard = reject; });
  let rejectForget;
  api.forgetSource = () => new Promise((_, reject) => { rejectForget = reject; });

  await mount(["src-gh"]);
  const checkBtn = button("Check now");
  const updateBtn = button("Update…");
  const forgetBtn = button("Forget source");

  // Pending checkSource must disable Forget source too.
  const checkPromise = checkBtn.fire("click");
  assert.equal(checkBtn.disabled, true);
  assert.equal(updateBtn.disabled, true);
  assert.equal(forgetBtn.disabled, true, "forgetBtn disabled while Check now runs");
  rejectCheck(new Error("check failed upstream"));
  await checkPromise;
  await flush();
  assert.match(panel().textContent, /check failed upstream/);
  assert.equal(checkBtn.textContent, "Check now");
  assert.equal(checkBtn.disabled, false);
  assert.equal(updateBtn.disabled, false);
  assert.equal(forgetBtn.disabled, false);

  // Forget source rejection shows error, disarms button, and does not navigate away.
  location.hash = "#/sources/src-gh";
  await forgetBtn.fire("click");
  const forgetPromise = button("Confirm forget").fire("click");
  assert.equal(checkBtn.disabled, true);
  assert.equal(updateBtn.disabled, true);
  rejectForget(new Error("forget refused"));
  await forgetPromise;
  await flush();
  assert.match(panel().textContent, /forget refused/);
  assert.equal(forgetBtn.textContent, "Forget source");
  assert.equal(location.hash, "#/sources/src-gh");
  assert.equal(checkBtn.disabled, false);

  // Invalid draft name fails client-side without calling API.
  let enableCalled = false;
  const origEnable = api.enableMcpDraft;
  api.enableMcpDraft = (...args) => { enableCalled = true; return origEnable(...args); };
  const draftInput = input("Enable fs as");
  await type(draftInput, "bad/name");
  await button("Enable").fire("click");
  assert.equal(enableCalled, false);
  assert.match(panel().textContent, /cannot contain/i);

  // Pending enableMcpDraft must disable Discard too; rejection re-enables all.
  await type(draftInput, "valid-fs");
  const enableBtn = button("Enable");
  const discardBtn = button("Discard");
  const enablePromise = enableBtn.fire("click");
  assert.equal(enableBtn.disabled, true);
  assert.equal(draftInput.disabled, true);
  assert.equal(discardBtn.disabled, true, "discardBtn disabled while Enable runs");
  rejectEnable(new Error("mcp name exists"));
  await enablePromise;
  await flush();
  assert.match(panel().textContent, /mcp name exists/);
  assert.equal(enableBtn.disabled, false);
  assert.equal(draftInput.disabled, false);
  assert.equal(discardBtn.disabled, false);

  // Pending discardMcpDraft disables Enable and input; rejection disarms and shows error.
  await discardBtn.fire("click");
  const discardPromise = button("Confirm discard").fire("click");
  assert.equal(enableBtn.disabled, true);
  assert.equal(draftInput.disabled, true);
  rejectDiscard(new Error("discard denied"));
  await discardPromise;
  await flush();
  assert.match(panel().textContent, /discard denied/);
  assert.equal(discardBtn.textContent, "Discard");
  assert.equal(enableBtn.disabled, false);
  assert.equal(draftInput.disabled, false);
  destroyPeek();
});

const samplePreviewPayload = (overrides = {}) => ({
  origin: { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2", token_secret: "gh-token" },
  resolved: {
    concrete: { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2", token_secret: "gh-token" },
    pin: { kind: "github", sha: "abc1234567890", tracking: { type: "tag", name: "v1.2" } },
  },
  version: "v1.2 @ abc1234",
  layout: "claude_plugin",
  skills: [
    { source_path: "skills/pdf", name: "pdf", description: "Work with PDFs", files: 3, bytes: 2048, conflict: null, modified: false },
  ],
  mcp_drafts: [
    {
      name: "fs",
      server: { type: "stdio", command: "npx", args: ["-y", "@mcp/fs"] },
      warnings: ["Requires npx at runtime"],
      conflict: null,
    },
  ],
  ignored: [{ path: "hooks/", reason: "Hooks are not imported" }],
  skipped: [{ path: "skills/pdf/logo.png", reason: "Non-UTF-8 file" }],
  existing_source_id: null,
  ...overrides,
});

test("add_github_flow_previews_and_installs", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => ({ secrets: [{ name: "gh-token" }, { name: "other-secret" }] });

  const previewCalls = [];
  const installCalls = [];
  const preview = samplePreviewPayload();
  api.previewSource = async (origin, sourceId) => {
    previewCalls.push([origin, sourceId]);
    return preview;
  };
  api.installSource = async (body) => {
    installCalls.push(body);
    return {
      source: {
        id: "src-new",
        origin: preview.origin,
        label: "github:acme/toolkit/skills@v1.2",
        kind: "imported",
        version: preview.version,
        installed_at: "2026-12-03T05:00:00Z",
        items: [{ kind: "skill", name: "pdf", present: true, modified: false }],
        drafts: [],
        check: null,
      },
    };
  };

  await mount(["new"]);
  await flush();
  const view = panel();
  assert.match(view.textContent, /Add source/);
  assert.match(view.textContent, /Needed for private repositories\./);

  assert.equal(isPeekDirty(), false, "fresh add flow is not dirty");
  await type(input("Repository"), "https://github.com/acme/toolkit/tree/v1.2/skills");
  assert.equal(isPeekDirty(), true, "typing marks add flow dirty");
  await chooseSelect(input("Token secret"), "gh-token");
  await button("Preview").fire("click");
  await flush();

  assert.deepEqual(previewCalls, [[
    { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2", token_secret: "gh-token" },
    null,
  ]]);

  assert.match(view.textContent, /v1\.2 @ abc1234/);
  assert.match(view.textContent, /Claude plugin/);
  assert.match(view.textContent, /Added as drafts\. Nothing runs until you enable one\./);
  assert.match(view.textContent, /Not imported/);
  assert.match(view.textContent, /hooks\//);
  assert.match(view.textContent, /Skipped/);
  assert.match(view.textContent, /skills\/pdf\/logo\.png/);

  const installBtn = button("Install");
  assert.equal(installBtn.disabled, false);
  await installBtn.fire("click");
  await flush();

  assert.deepEqual(installCalls, [{
    origin: preview.origin,
    resolved: preview.resolved,
    skills: [{ source_path: "skills/pdf", name: "pdf" }],
    mcp_drafts: ["fs"],
  }]);
  assert.equal(location.hash, "#/sources/src-new");
  assert.equal(isPeekDirty(), false, "install clears dirty state before navigating");
  destroyPeek();
});

test("select_all_and_clear_all_toggle_every_skill", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => ({ secrets: [] });
  const preview = samplePreviewPayload({
    skills: ["a", "b", "c"].map((name) => ({ source_path: `skills/${name}`, name, description: "", files: 1, bytes: 10, conflict: null, modified: false })),
  });
  api.previewSource = async () => preview;
  const installCalls = [];
  api.installSource = async (body) => {
    installCalls.push(body);
    return { source: { id: "src-bulk", origin: preview.origin, items: [], drafts: [] } };
  };
  await mount(["new"]);
  await flush();
  await type(input("Repository"), "acme/skills");
  await button("Preview").fire("click");
  await flush();

  const clearAll = buttons(panel()).find((node) => node.attributes["aria-label"] === "Clear all skills");
  const selectAll = buttons(panel()).find((node) => node.attributes["aria-label"] === "Select all skills");
  assert.equal(selectAll.disabled, true, "everything is already selected");
  assert.match(panel().textContent, /3 \/ 3 selected/);
  await clearAll.fire("click");
  assert.deepEqual(["a", "b", "c"].map((name) => input(`Include skill skills/${name}`).checked), [false, false, false]);
  assert.equal(clearAll.disabled, true);
  assert.match(panel().textContent, /0 \/ 3 selected/);
  await selectAll.fire("click");
  assert.deepEqual(["a", "b", "c"].map((name) => input(`Include skill skills/${name}`).checked), [true, true, true]);
  await setChecked(input("Include skill skills/b"), false);
  assert.match(panel().textContent, /2 \/ 3 selected/);
  assert.equal(selectAll.disabled, false);
  await button("Install").fire("click");
  await flush();
  assert.deepEqual(installCalls[0].skills.map((skill) => skill.source_path), ["skills/a", "skills/c"]);
  destroyPeek();
});

test("conflicting_skill_name_blocks_install_until_renamed", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => ({ secrets: [] });

  const preview = samplePreviewPayload({
    origin: { kind: "github", repo: "acme/skills" },
    skills: [
      { source_path: "skills/brainstorming", name: "brainstorming", description: "", files: 2, bytes: 512, conflict: "exists", modified: false },
      { source_path: "skills/bad", name: "bad name!", description: "", files: 1, bytes: 120, conflict: "invalid_name", modified: false },
    ],
    mcp_drafts: [],
  });
  api.previewSource = async () => preview;
  const installCalls = [];
  api.installSource = async (body) => {
    installCalls.push(body);
    return { source: { id: "src-renamed", origin: preview.origin, items: [], drafts: [] } };
  };

  await mount(["new"]);
  await flush();
  await type(input("Repository"), "acme/skills");
  await button("Preview").fire("click");
  await flush();

  const view = panel();
  assert.match(view.textContent, /Name in use/);
  assert.match(view.textContent, /Invalid skill name/);
  const installBtn = button("Install");
  assert.equal(installBtn.disabled, true, "Install blocked while conflicts remain");

  // Rename first skill; second conflict still blocks.
  const firstInput = input("Skill name for skills/brainstorming");
  await type(firstInput, "team-brainstorming");
  assert.equal(installBtn.disabled, true, "second conflict still blocks Install");

  // Unchecking the second skill unblocks Install.
  const secondCheck = input("Include skill skills/bad");
  await setChecked(secondCheck, false);
  assert.equal(installBtn.disabled, false, "unchecking conflicting skill unblocks Install");

  // Re-checking and renaming to duplicate blocks Install again.
  await setChecked(secondCheck, true);
  const secondInput = input("Skill name for skills/bad");
  await type(secondInput, "team-brainstorming");
  assert.equal(installBtn.disabled, true, "duplicate skill name blocks Install");
  assert.match(view.textContent, /Duplicate name/);

  // Rename to unique valid slug unblocks Install and submits both renamed skills.
  await type(secondInput, "clean-skill");
  assert.equal(installBtn.disabled, false);
  await installBtn.fire("click");
  await flush();

  assert.deepEqual(installCalls, [{
    origin: preview.origin,
    resolved: preview.resolved,
    skills: [
      { source_path: "skills/brainstorming", name: "team-brainstorming" },
      { source_path: "skills/bad", name: "clean-skill" },
    ],
    mcp_drafts: [],
  }]);
  assert.equal(location.hash, "#/sources/src-renamed");
  destroyPeek();
});

test("update_with_local_edits_requires_choice", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => ({ secrets: [] });

  const previewCalls = [];
  const updateCalls = [];
  const preview = samplePreviewPayload({
    origin: { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2" },
    version: "v1.3 @ def5678",
    skills: [
      { source_path: "skills/review", name: "review", description: "", files: 2, bytes: 800, conflict: null, modified: true },
    ],
    mcp_drafts: [],
    ignored: [],
    skipped: [],
  });
  api.previewSource = async (origin, sourceId) => {
    previewCalls.push([origin, sourceId]);
    return preview;
  };
  api.updateSource = async (id, body) => {
    updateCalls.push([id, body]);
    return { source: { id, origin: preview.origin, items: [], drafts: [] }, detached: [] };
  };

  await mount(["src-gh", "update"]);
  await flush();

  assert.deepEqual(previewCalls, [[
    { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2" },
    "src-gh",
  ]]);

  const view = panel();
  assert.match(view.textContent, /Edited locally/);
  assert.match(view.textContent, /Keep my version/);
  assert.match(view.textContent, /Overwrite/);

  const updateBtn = button("Update");
  assert.equal(updateBtn.disabled, true, "Update blocked until local edit handling is chosen");

  const radios = view.all("input").filter((node) => node.attributes.type === "radio");
  const keepRadio = radios.find((node) => node.value === "keep");
  const overwriteRadio = radios.find((node) => node.value === "overwrite");
  assert.ok(keepRadio && overwriteRadio, "Keep and Overwrite radio buttons rendered");

  await setChecked(keepRadio, true);
  assert.equal(updateBtn.disabled, false, "choosing Keep my version enables Update");

  await updateBtn.fire("click");
  await flush();

  assert.deepEqual(updateCalls, [[
    "src-gh",
    {
      resolved: preview.resolved,
      skills: [{ source_path: "skills/review", name: "review" }],
      mcp_drafts: [],
      local_changes: "keep",
    },
  ]]);
  assert.equal(location.hash, "#/sources/src-gh");
  destroyPeek();
});

test("add_marketplace_npm_and_local_flows", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => ({ secrets: [] });

  const catalogCalls = [];
  const previewCalls = [];
  api.sourceCatalog = async (locationSpec) => {
    catalogCalls.push(locationSpec);
    return {
      name: "Official Catalog",
      version: "2.0.0",
      plugins: [
        { name: "alpha", description: "Alpha plugin", version: "1.0", source: "relative", supported: true },
        { name: "legacy", description: "GitLab plugin", version: "0.9", source: "git", supported: false },
      ],
    };
  };
  api.previewSource = async (origin, sourceId) => {
    previewCalls.push([origin, sourceId]);
    return samplePreviewPayload({ origin, mcp_drafts: [], ignored: [], skipped: [] });
  };
  api.browse = async () => ({
    current: "/srv/skills",
    parent: "/srv",
    entries: [{ name: "pack", path: "/srv/skills/pack", is_dir: true }],
  });

  await mount(["new"]);
  await flush();
  const view = panel();

  // 1. Claude marketplace flow
  await button("Claude marketplace").fire("click");
  await type(input("Repository"), "acme/catalog");
  await button("Load plugins").fire("click");
  await flush();

  assert.deepEqual(catalogCalls, [{ kind: "github", repo: "acme/catalog" }]);
  assert.match(view.textContent, /Official Catalog/);
  assert.match(view.textContent, /Unsupported \(git\)/);

  const pluginRadios = view.all("input").filter((node) => node.attributes.type === "radio");
  const legacyRadio = pluginRadios.find((node) => node.value === "legacy");
  const alphaRadio = pluginRadios.find((node) => node.value === "alpha");
  assert.equal(legacyRadio.disabled, true, "unsupported plugin is disabled");
  assert.equal(alphaRadio.disabled, false, "supported plugin is enabled");

  assert.equal(button("Preview").disabled, true, "Preview disabled until a plugin is selected");
  await setChecked(alphaRadio, true);
  assert.equal(button("Preview").disabled, false);
  await button("Preview").fire("click");
  await flush();
  assert.deepEqual(previewCalls[0], [
    { kind: "marketplace", catalog: { kind: "github", repo: "acme/catalog" }, plugin: "alpha" },
    null,
  ]);

  // 2. npm flow
  await button("npm").fire("click");
  await type(input("Package"), "@acme/pack@1.2.3");
  await type(input("Folder inside the package"), "skills");
  await button("Preview").fire("click");
  await flush();
  assert.deepEqual(previewCalls[1], [
    { kind: "npm", package: "@acme/pack", version: "1.2.3", path: "skills" },
    null,
  ]);

  // 3. Local folder flow using pathField directory picker
  await button("Local folder").fire("click");
  await button("Browse…").fire("click");
  await flush();
  await button("Choose this folder", document.body.querySelector("dialog")).fire("click");
  await button("Preview").fire("click");
  await flush();
  assert.deepEqual(previewCalls[2], [
    { kind: "local", path: "/srv/skills" },
    null,
  ]);
  destroyPeek();
});

test("add_and_update_flow_error_paths", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => { throw new Error("secrets unavailable"); };

  let previewAttempts = 0;
  api.previewSource = async () => {
    previewAttempts += 1;
    throw new Error("repository not found or private: set a token secret");
  };

  // Validation error does not call previewSource.
  await mount(["new"]);
  await flush();
  await type(input("Repository"), "not-a-repo");
  await button("Preview").fire("click");
  await flush();
  assert.equal(previewAttempts, 0);
  assert.match(panel().textContent, /owner\/repo/i);

  // API preview failure shows error.
  await type(input("Repository"), "acme/private");
  await button("Preview").fire("click");
  await flush();
  assert.equal(previewAttempts, 1);
  assert.match(panel().textContent, /repository not found or private/);

  // Update preview failure shows Retry button, and Retry re-runs previewSource.
  previewAttempts = 0;
  api.previewSource = async () => {
    previewAttempts += 1;
    if (previewAttempts === 1) throw new Error("upstream timeout");
    return samplePreviewPayload({ skills: [{ source_path: "skills/pdf", name: "pdf", conflict: null, modified: false }], mcp_drafts: [] });
  };
  api.updateSource = async () => { throw new Error("update rejected 409"); };

  await mount(["src-gh", "update"]);
  await flush();
  assert.match(panel().textContent, /upstream timeout/);
  await button("Retry").fire("click");
  await flush();
  assert.equal(previewAttempts, 2);

  // Update submission error displays message and re-enables button.
  const updateBtn = button("Update");
  await updateBtn.fire("click");
  await flush();
  assert.match(panel().textContent, /update rejected 409/);
  assert.equal(updateBtn.disabled, false);

  // Declared source cannot be opened in update mode.
  let declaredPreviewCalled = false;
  api.previewSource = async () => { declaredPreviewCalled = true; return samplePreviewPayload(); };
  await mount(["src-npm", "update"]);
  await flush();
  assert.equal(declaredPreviewCalled, false);
  assert.match(panel().textContent, /Declared/i);
  destroyPeek();
});

test("stale_preview_and_catalog_responses_are_ignored_after_edit", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => ({ secrets: [] });
  let resolveOldPreview;
  let previewCallCount = 0;
  const oldPreview = samplePreviewPayload({ origin: { kind: "github", repo: "acme/old" }, version: "v0.1-stale" });
  const newPreview = samplePreviewPayload({ origin: { kind: "github", repo: "acme/new" }, version: "v2.0-fresh" });
  api.previewSource = () => (++previewCallCount === 1
    ? new Promise((resolve) => { resolveOldPreview = resolve; })
    : Promise.resolve(newPreview));
  const installCalls = [];
  api.installSource = async (body) => {
    installCalls.push(body);
    return { source: { id: "src-fresh", origin: body.origin, items: [], drafts: [] } };
  };
  let resolveOldCatalog;
  api.sourceCatalog = () => new Promise((resolve) => { resolveOldCatalog = resolve; });

  await mount(["new"]);
  await flush();
  await type(input("Repository"), "acme/old");
  button("Preview").fire("click");
  await flush();
  assert.equal(button("Previewing…").disabled, true);

  // Editing Repository while preview is pending invalidates the in-flight preview and re-enables Preview.
  await type(input("Repository"), "acme/new");
  assert.equal(button("Preview").disabled, false);
  resolveOldPreview(oldPreview);
  await flush();
  assert.doesNotMatch(panel().textContent, /v0\.1-stale/, "stale preview must not render");
  assert.ok(!buttons(panel()).some((b) => b.textContent === "Install"), "Install must not appear for dropped preview");

  // Re-previewing submits the fresh origin only.
  await button("Preview").fire("click");
  await flush();
  assert.match(panel().textContent, /v2\.0-fresh/);
  await button("Install").fire("click");
  await flush();
  assert.deepEqual(installCalls.map((call) => call.origin), [{ kind: "github", repo: "acme/new" }]);

  // Stale catalog response after catalog field edit is also dropped.
  await mount(["new"]);
  await flush();
  await button("Claude marketplace").fire("click");
  await type(input("Repository"), "acme/cat-old");
  button("Load plugins").fire("click");
  await flush();
  await type(input("Repository"), "acme/cat-new");
  assert.equal(button("Load plugins").disabled, false);
  resolveOldCatalog({ name: "Stale Catalog", plugins: [{ name: "stale-plugin", source: "relative", supported: true }] });
  await flush();
  assert.doesNotMatch(panel().textContent, /Stale Catalog|stale-plugin/);
  destroyPeek();
});

test("update_flow_closes_without_discard_prompt_and_unchecking_modified_unblocks_update", async () => {
  reset();
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => ({ secrets: [] });
  const previewCalls = [];
  const updateCalls = [];
  const preview = samplePreviewPayload({
    origin: { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2" },
    skills: [
      { source_path: "skills/review", name: "review", description: "", files: 2, bytes: 800, conflict: null, modified: true },
      { source_path: "skills/pdf", name: "pdf", description: "", files: 1, bytes: 400, conflict: null, modified: false },
    ],
    mcp_drafts: [],
    ignored: [],
    skipped: [],
  });
  api.previewSource = async (origin, sourceId) => { previewCalls.push([origin, sourceId]); return preview; };
  api.updateSource = async (id, body) => { updateCalls.push([id, body]); return { source: { id, origin: preview.origin, items: [], drafts: [] } }; };

  // Opening update mode + Refresh preview leaves panel clean and closes without a discard dialog.
  await mount(["src-gh", "update"]);
  await flush();
  assert.equal(isPeekDirty(), false, "auto-preview does not mark update flow dirty");
  await button("Refresh preview").fire("click");
  await flush();
  assert.equal(previewCalls.length, 2);
  assert.deepEqual(previewCalls[1], [previewCalls[0][0], "src-gh"]);
  assert.equal(isPeekDirty(), false, "Refresh preview keeps update flow clean");

  await buttons(panel()).find((b) => b.attributes["aria-label"] === "Close panel").fire("click");
  await flush();
  assert.equal(document.body.all("div").some((node) => node.attributes.role === "alertdialog"), false, "no discard prompt");
  assert.equal(isPeekOpen(), false, "update flow closed immediately");
  assert.equal(location.hash, "#/sources/src-gh");

  // Unchecking the only modified skill hides the Edited locally section and enables Update.
  await mount(["src-gh", "update"]);
  await flush();
  const updateBtn = button("Update");
  const localSec = panel().all("section").find((s) => s.attributes["aria-label"] === "Edited locally");
  assert.equal(updateBtn.disabled, true);
  assert.equal(localSec.hidden, false);
  await setChecked(input("Include skill skills/review"), false);
  assert.equal(isPeekDirty(), true, "unchecking a skill marks panel dirty");
  assert.equal(localSec.hidden, true, "Edited locally section hidden when no modified skill is included");
  assert.equal(updateBtn.disabled, false, "Update enabled when no included skill is modified");
  await updateBtn.fire("click");
  await flush();
  assert.equal(updateCalls.length, 1);
  assert.equal("local_changes" in updateCalls[0][1], false, "local_changes omitted when no included skill is modified");
  destroyPeek();
});

test("hostile_text_renders_as_plain_text", async () => {
  reset();
  const HOSTILE = "<img src=x onerror=alert(1)>";
  api.sources = async () => sampleSourcesPayload();
  api.secrets = async () => ({ secrets: [] });
  api.sourceCatalog = async () => ({
    name: `Catalog ${HOSTILE}`,
    plugins: [{ name: HOSTILE, description: HOSTILE, version: "1.0", source: "relative", supported: true }],
  });
  api.previewSource = async () => samplePreviewPayload({
    skills: [{ source_path: "skills/x", name: HOSTILE, description: HOSTILE, files: 1, bytes: 10, conflict: "invalid_name", modified: false }],
    mcp_drafts: [{ name: HOSTILE, server: { type: "stdio", command: HOSTILE }, warnings: [HOSTILE], conflict: null }],
    ignored: [{ path: HOSTILE, reason: HOSTILE }],
    skipped: [],
  });
  const assertNoHtml = () => { assert.equal(panel().all("img").length, 0); assert.equal(panel().all("script").length, 0); };

  await mount(["new"]);
  await flush();
  await button("Claude marketplace").fire("click");
  await type(input("Repository"), "acme/hostile-cat");
  await button("Load plugins").fire("click");
  await flush();
  assertNoHtml();
  assert.ok(panel().textContent.includes(HOSTILE), "hostile plugin name rendered as literal text");

  await button("GitHub").fire("click");
  await type(input("Repository"), "acme/hostile-skills");
  await button("Preview").fire("click");
  await flush();
  assertNoHtml();
  assert.equal(input("Skill name for skills/x").value, HOSTILE);
  assert.ok(panel().textContent.includes(HOSTILE), "hostile preview fields rendered as literal text");

  api.previewSource = async () => { throw new Error(`Server rejected: ${HOSTILE}`); };
  await type(input("Repository"), "acme/hostile-err");
  await button("Preview").fire("click");
  await flush();
  assertNoHtml();
  assert.ok(panel().textContent.includes(`Server rejected: ${HOSTILE}`), "hostile server error rendered as literal text");
  destroyPeek();
});
