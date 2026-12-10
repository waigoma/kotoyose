import assert from "node:assert/strict";
import test from "node:test";

import { api } from "../../core/api.js";
import {
  applyCheckAllResults,
  applyCheckResult,
  applyDraftDiscarded,
  applyDraftEnabled,
  buildDeclaredOrigin,
  buildOrigin,
  collectMcpDrafts,
  DECLARED_ORIGIN_KINDS,
  declaredOriginFields,
  installBody,
  itemIndex,
  itemRoute,
  itemsSummary,
  mcpServerSummary,
  originLabel,
  parseGithubInput,
  parseNpmInput,
  selectionConflictMap,
  selectionConflicts,
  selectionFromPreview,
  sortSources,
  sourceById,
  sourceChipInfo,
  sourceLabel,
  updateBadge,
  updateBody,
  updateLabel,
} from "./model.js";

test("parseGithubInput parses shorthand, .git, repo URLs, and tree URLs", () => {
  assert.deepEqual(parseGithubInput("o/r"), { repo: "o/r", path: null, reference: null });
  assert.deepEqual(parseGithubInput("o/r.git"), { repo: "o/r", path: null, reference: null });
  assert.deepEqual(parseGithubInput("https://github.com/o/r"), { repo: "o/r", path: null, reference: null });
  assert.deepEqual(parseGithubInput("https://github.com/o/r.git"), { repo: "o/r", path: null, reference: null });
  assert.deepEqual(parseGithubInput("https://github.com/o/r/"), { repo: "o/r", path: null, reference: null });
  assert.deepEqual(parseGithubInput("https://github.com/o/r/tree/v1.2"), {
    repo: "o/r",
    path: null,
    reference: "v1.2",
  });
  assert.deepEqual(parseGithubInput("https://github.com/o/r/tree/v1.2/skills/pdf"), {
    repo: "o/r",
    path: "skills/pdf",
    reference: "v1.2",
  });
  assert.deepEqual(parseGithubInput("https://github.com/o/r/tree/v1.2/skills/pdf/"), {
    repo: "o/r",
    path: "skills/pdf",
    reference: "v1.2",
  });

  for (const bad of [
    "",
    "   ",
    "o",
    "o/r/x",
    "o/..",
    "https://gitlab.com/o/r",
    "http://github.com/o/r",
    "https://github.com/o",
    "https://github.com/o/r/blob/main/SKILL.md",
    "https://github.com/o/r/tree/",
    "https://github.com/o/r/tree/-bad/skills",
    "https://github.com/o/r/tree/v1.2/../evil",
  ]) {
    const res = parseGithubInput(bad);
    assert.equal(typeof res.error, "string", `expected error for ${JSON.stringify(bad)}`);
  }
});

test("parseNpmInput parses scoped and unscoped packages with optional version", () => {
  assert.deepEqual(parseNpmInput("@s/n@1.2.3"), { package: "@s/n", version: "1.2.3" });
  assert.deepEqual(parseNpmInput("@s/n"), { package: "@s/n", version: null });
  assert.deepEqual(parseNpmInput("n"), { package: "n", version: null });
  assert.deepEqual(parseNpmInput("n@latest"), { package: "n", version: "latest" });
  assert.deepEqual(parseNpmInput("my-pkg@1.2.3-rc.1"), { package: "my-pkg", version: "1.2.3-rc.1" });

  for (const bad of ["", "Upper", "@Scope/pkg", "@s/n@", "n@", "@onlyscope", "pkg@bad/tag", "has space"]) {
    const res = parseNpmInput(bad);
    assert.equal(typeof res.error, "string", `expected error for ${JSON.stringify(bad)}`);
  }
});

test("buildOrigin validates and builds github, marketplace, npm, and local specs", () => {
  assert.deepEqual(
    buildOrigin("github", {
      repo: "https://github.com/o/r/tree/v1.2/skills/pdf/",
      token_secret: "gh-token",
    }),
    {
      kind: "github",
      repo: "o/r",
      path: "skills/pdf",
      reference: "v1.2",
      token_secret: "gh-token",
    },
  );

  assert.deepEqual(buildOrigin("github", { repo: "o/r" }), {
    kind: "github",
    repo: "o/r",
  });

  assert.deepEqual(buildOrigin("npm", { package: "@s/n@1.2.3", path: "skills/" }), {
    kind: "npm",
    package: "@s/n",
    version: "1.2.3",
    path: "skills",
  });

  assert.deepEqual(buildOrigin("local", { path: "/opt/skills" }), {
    kind: "local",
    path: "/opt/skills",
  });

  assert.deepEqual(
    buildOrigin("marketplace", {
      catalog: { kind: "github", repo: "o/catalog", reference: "main" },
      plugin: "dev-tools",
    }),
    {
      kind: "marketplace",
      catalog: { kind: "github", repo: "o/catalog", reference: "main" },
      plugin: "dev-tools",
    },
  );

  assert.equal(typeof buildOrigin("github", { repo: "o/r", path: "../x" }).error, "string");
  assert.equal(typeof buildOrigin("github", { repo: "o/r", path: "a//b" }).error, "string");
  assert.equal(typeof buildOrigin("github", { repo: "o/r", reference: "-x" }).error, "string");
  assert.equal(typeof buildOrigin("github", { repo: "o/r", token_secret: "a/b" }).error, "string");
  assert.equal(typeof buildOrigin("local", { path: "relative/path" }).error, "string");
  assert.equal(typeof buildOrigin("marketplace", { catalog: { kind: "npm", package: "x" }, plugin: "p" }).error, "string");
  assert.equal(typeof buildOrigin("marketplace", { catalog: { kind: "local", path: "/cat" }, plugin: "bad/plugin" }).error, "string");
  assert.equal(typeof buildOrigin("unknown", {}).error, "string");
});

test("originLabel matches Task 1 label() format", () => {
  assert.equal(originLabel({ kind: "github", repo: "o/r" }), "github:o/r");
  assert.equal(
    originLabel({ kind: "github", repo: "o/r", path: "skills/pdf", reference: "v1.2" }),
    "github:o/r/skills/pdf@v1.2",
  );
  assert.equal(originLabel({ kind: "npm", package: "@s/n", version: "1.2.3" }), "npm:@s/n@1.2.3");
  assert.equal(originLabel({ kind: "npm", package: "plain" }), "npm:plain");
  assert.equal(originLabel({ kind: "local", path: "/abs/path" }), "local:/abs/path");
  assert.equal(
    originLabel({
      kind: "marketplace",
      catalog: { kind: "github", repo: "o/cat" },
      plugin: "tools",
    }),
    "marketplace:github:o/cat › tools",
  );
});

test("updateLabel formats every check state with exact text, tone, and title", () => {
  assert.deepEqual(updateLabel(null), { text: "Not checked", tone: "muted" });
  assert.deepEqual(updateLabel({ checked_at: "2026-12-03T00:00:00Z", state: "up_to_date" }), {
    text: "Up to date",
    tone: "ok",
  });
  assert.deepEqual(updateLabel({ checked_at: "2026-12-03T00:00:00Z", state: "available", latest: "2.0.0" }), {
    text: "Update available: 2.0.0",
    tone: "warn",
  });
  assert.deepEqual(updateLabel({ checked_at: "2026-12-03T00:00:00Z", state: "unpinned", latest: "1.4.0" }), {
    text: "Not pinned (latest 1.4.0)",
    tone: "muted",
  });
  assert.deepEqual(
    updateLabel({
      checked_at: "2026-12-03T00:00:00Z",
      state: "unknown",
      reason: "rate limited by GitHub; add a token secret",
    }),
    {
      text: "Check failed: rate limited by GitHub; add a token secret",
      tone: "error",
      title: "rate limited by GitHub; add a token secret",
    },
  );
});

test("selectionFromPreview, selectionConflicts, installBody, and updateBody", () => {
  const preview = {
    origin: { kind: "github", repo: "o/r" },
    resolved: { concrete: { kind: "github", repo: "o/r", reference: "abc1234" }, pin: { kind: "github" } },
    skills: [
      { source_path: "skills/a", name: "alpha", conflict: null },
      { source_path: "skills/b", name: "brainstorming", conflict: "exists" },
      { source_path: "skills/c", name: "other", conflict: "other_source" },
      { source_path: "skills/d", name: "bad name", conflict: "invalid_name" },
    ],
    mcp_drafts: [
      { name: "db", warnings: [], conflict: null },
      { name: "fs", warnings: [], conflict: "exists" },
    ],
  };

  const selection = selectionFromPreview(preview);
  assert.deepEqual(selection, {
    skills: [
      { source_path: "skills/a", name: "alpha", include: true },
      { source_path: "skills/b", name: "brainstorming", include: true },
      { source_path: "skills/c", name: "other", include: true },
      { source_path: "skills/d", name: "bad name", include: true },
    ],
    drafts: [
      { name: "db", include: true },
      { name: "fs", include: true },
    ],
  });

  // Unchanged exists, other_source, and invalid_name conflicts are reported.
  assert.deepEqual(selectionConflicts(selection, preview), ["brainstorming", "other", "bad name"]);

  // An update preview starts from the server's `selected` (what was left out last time stays out).
  const remembered = selectionFromPreview({
    ...preview,
    skills: preview.skills.map((skill, index) => ({ ...skill, selected: index !== 1 })),
    mcp_drafts: preview.mcp_drafts.map((draft) => ({ ...draft, selected: draft.name !== "fs" })),
  });
  assert.deepEqual(remembered.skills.map((skill) => skill.include), [true, false, true, true]);
  assert.deepEqual(remembered.drafts.map((draft) => draft.include), [true, false]);
  const conflictMap = selectionConflictMap(selection, preview);
  assert.deepEqual(conflictMap.get("skills/b"), { code: "exists", name: "brainstorming" });
  assert.deepEqual(conflictMap.get("skills/c"), { code: "other_source", name: "other" });
  assert.deepEqual(conflictMap.get("skills/d"), { code: "invalid_name", name: "bad name" });
  assert.equal(conflictMap.has("skills/a"), false);

  // Renaming to valid unique slugs clears conflicts; duplicating a name creates a conflict; unchecking excludes it.
  selection.skills[1].name = "alpha"; // duplicates skills/a
  selection.skills[2].include = false; // unchecked
  selection.skills[3].name = "good-name";
  assert.deepEqual(selectionConflicts(selection, preview), ["alpha"]);
  assert.deepEqual(selectionConflictMap(selection, preview).get("skills/b"), { code: "duplicate", name: "alpha" });
  assert.equal(selectionConflictMap(selection, preview).has("skills/c"), false);

  selection.skills[1].name = "beta";
  selection.drafts[1].include = false;
  assert.deepEqual(selectionConflicts(selection, preview), []);

  assert.deepEqual(installBody(preview, selection), {
    origin: preview.origin,
    resolved: preview.resolved,
    skills: [
      { source_path: "skills/a", name: "alpha" },
      { source_path: "skills/b", name: "beta" },
      { source_path: "skills/d", name: "good-name" },
    ],
    mcp_drafts: ["db"],
  });

  assert.deepEqual(updateBody(preview, selection, null), {
    resolved: preview.resolved,
    skills: [
      { source_path: "skills/a", name: "alpha" },
      { source_path: "skills/b", name: "beta" },
      { source_path: "skills/d", name: "good-name" },
    ],
    mcp_drafts: ["db"],
  });

  assert.deepEqual(updateBody(preview, selection, "keep"), {
    resolved: preview.resolved,
    skills: [
      { source_path: "skills/a", name: "alpha" },
      { source_path: "skills/b", name: "beta" },
      { source_path: "skills/d", name: "good-name" },
    ],
    mcp_drafts: ["db"],
    local_changes: "keep",
  });
});

test("itemIndex returns ItemView for skills and mcps and null otherwise", () => {
  const payload = {
    items: {
      skills: {
        pdf: { source_id: "s1", label: "github:o/r", version: "v1.0", update: "up_to_date" },
      },
      mcps: {
        fs: { source_id: "s2", label: "npm:@s/fs", version: "1.0.0", update: "available" },
      },
    },
  };
  const lookup = itemIndex(payload);
  assert.deepEqual(lookup("skills", "pdf"), payload.items.skills.pdf);
  assert.deepEqual(lookup("mcps", "fs"), payload.items.mcps.fs);
  assert.equal(lookup("skills", "missing"), null);
  assert.equal(lookup("skills", "toString"), null);
  assert.equal(lookup("prompts", "pdf"), null);
  assert.equal(itemIndex(null)("skills", "pdf"), null);
});

test("api Sources endpoints issue expected methods, paths, and bodies", async () => {
  const prevFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (path, init) => {
    calls.push({ path, method: init.method, body: init.body ? JSON.parse(init.body) : null });
    return { status: 200, ok: true, text: async () => "{}" };
  };
  try {
    await api.sources();
    await api.sourceCatalog({ kind: "github", repo: "o/cat" });
    await api.previewSource({ kind: "npm", package: "pkg" });
    await api.previewSource({ kind: "npm", package: "pkg" }, "src/1");
    await api.installSource({ origin: { kind: "local", path: "/tmp/s" }, resolved: {}, skills: [], mcp_drafts: [] });
    await api.updateSource("src/1", { resolved: {}, skills: [], mcp_drafts: [], local_changes: "keep" });
    await api.checkSource("src/1");
    await api.checkAllSources();
    await api.forgetSource("src/1");
    await api.enableMcpDraft("src/1", "my/draft");
    await api.enableMcpDraft("src/1", "my/draft", "renamed");
    await api.discardMcpDraft("src/1", "my/draft");
    await api.putMcpOrigin("my/mcp", { kind: "npm", package: "pkg", version: "1.0.0" });
    await api.deleteMcpOrigin("my/mcp");

    assert.deepEqual(calls, [
      { path: "/admin/sources", method: "GET", body: null },
      { path: "/admin/sources/catalog", method: "POST", body: { location: { kind: "github", repo: "o/cat" } } },
      { path: "/admin/sources/preview", method: "POST", body: { origin: { kind: "npm", package: "pkg" } } },
      {
        path: "/admin/sources/preview",
        method: "POST",
        body: { origin: { kind: "npm", package: "pkg" }, source_id: "src/1" },
      },
      {
        path: "/admin/sources",
        method: "POST",
        body: { origin: { kind: "local", path: "/tmp/s" }, resolved: {}, skills: [], mcp_drafts: [] },
      },
      {
        path: "/admin/sources/src%2F1/update",
        method: "POST",
        body: { resolved: {}, skills: [], mcp_drafts: [], local_changes: "keep" },
      },
      { path: "/admin/sources/src%2F1/check", method: "POST", body: {} },
      { path: "/admin/sources/check", method: "POST", body: {} },
      { path: "/admin/sources/src%2F1", method: "DELETE", body: null },
      { path: "/admin/sources/src%2F1/drafts/my%2Fdraft/enable", method: "POST", body: {} },
      { path: "/admin/sources/src%2F1/drafts/my%2Fdraft/enable", method: "POST", body: { name: "renamed" } },
      { path: "/admin/sources/src%2F1/drafts/my%2Fdraft", method: "DELETE", body: null },
      {
        path: "/admin/mcp-origins/my%2Fmcp",
        method: "PUT",
        body: { origin: { kind: "npm", package: "pkg", version: "1.0.0" } },
      },
      { path: "/admin/mcp-origins/my%2Fmcp", method: "DELETE", body: null },
    ]);
  } finally {
    globalThis.fetch = prevFetch;
  }
});

test("itemsSummary formats singular and plural skill, MCP, and draft counts", () => {
  assert.equal(
    itemsSummary({
      items: [
        { kind: "skill", name: "a" },
        { kind: "skill", name: "b" },
        { kind: "mcp", name: "m1" },
      ],
      drafts: [{ name: "d1" }],
    }),
    "2 skills · 1 MCP · 1 draft",
  );
  assert.equal(
    itemsSummary({
      items: [{ kind: "skill", name: "only" }, { kind: "mcp", name: "m1" }, { kind: "mcp", name: "m2" }],
      drafts: [{ name: "d1" }, { name: "d2" }],
    }),
    "1 skill · 2 MCPs · 2 drafts",
  );
  assert.equal(itemsSummary({ items: [], drafts: [] }), "No items");
  assert.equal(itemsSummary(null), "No items");
});

test("mcpServerSummary formats stdio commands and http/sse URLs", () => {
  assert.equal(mcpServerSummary({ type: "stdio", command: "npx", args: ["-y", "@mcp/fs"] }), "npx -y @mcp/fs");
  assert.equal(mcpServerSummary({ command: "my-mcp" }), "my-mcp");
  assert.equal(mcpServerSummary({ type: "http", url: "https://mcp.example/v1" }), "https://mcp.example/v1");
  assert.equal(mcpServerSummary({ type: "sse", url: "https://mcp.example/sse" }), "https://mcp.example/sse");
  assert.equal(mcpServerSummary(null), "");
});

test("updateBadge maps updateLabel tones to statusChip tones and preserves title", () => {
  assert.deepEqual(updateBadge(null), { tone: "", label: "Not checked", title: null });
  assert.deepEqual(updateBadge({ state: "up_to_date" }), { tone: "positive", label: "Up to date", title: null });
  assert.deepEqual(updateBadge({ state: "available", latest: "v2.0" }), {
    tone: "warning",
    label: "Update available: v2.0",
    title: null,
  });
  assert.deepEqual(updateBadge({ state: "unpinned", latest: "1.2.3" }), {
    tone: "",
    label: "Not pinned (latest 1.2.3)",
    title: null,
  });
  assert.deepEqual(updateBadge({ state: "unknown", reason: "rate limited by GitHub; add a token secret" }), {
    tone: "negative",
    label: "Check failed: rate limited by GitHub; add a token secret",
    title: "rate limited by GitHub; add a token secret",
  });
});

test("itemRoute, sourceLabel, sortSources, and pure state updaters", () => {
  assert.equal(itemRoute("skill"), "skills");
  assert.equal(itemRoute("mcp"), "mcps");
  assert.equal(itemRoute("other"), null);

  assert.equal(sourceLabel({ id: "s1", label: "github:a/b" }), "github:a/b");
  assert.equal(sourceLabel({ id: "s1", origin: { kind: "npm", package: "pkg" } }), "npm:pkg");
  assert.equal(sourceLabel({ id: "s1" }), "s1");

  const list = [
    { id: "b", label: "npm:z", items: [], drafts: [{ name: "d1" }, { name: "d2" }], check: null },
    { id: "a", label: "github:a/b", items: [], drafts: [], check: null },
  ];
  assert.deepEqual(sortSources(list).map((s) => s.id), ["a", "b"]);
  assert.deepEqual(list.map((s) => s.id), ["b", "a"], "does not mutate input");

  const checkedOne = applyCheckResult(list, "a", { state: "up_to_date", checked_at: "2026-12-03T00:00:00Z" });
  assert.equal(checkedOne[1].check.state, "up_to_date");
  assert.equal(list[1].check, null);

  const checkedAll = applyCheckAllResults(list, { b: { state: "available", latest: "2.0.0" } });
  assert.equal(checkedAll[0].check.latest, "2.0.0");
  assert.equal(checkedAll[1].check, null);

  const enabled = applyDraftEnabled(list, "b", "d1", "custom-d1");
  assert.deepEqual(enabled[0].drafts.map((d) => d.name), ["d2"]);
  assert.deepEqual(enabled[0].items, [{ kind: "mcp", name: "custom-d1", present: true, modified: false }]);

  const discarded = applyDraftDiscarded(enabled, "b", "d2");
  assert.deepEqual(discarded[0].drafts, []);
});

test("sourceChipInfo formats kind, version, and update availability", () => {
  assert.equal(sourceChipInfo(null), null);
  assert.deepEqual(
    sourceChipInfo({ source_id: "s1", label: "github:acme/kit/skills@v1.2", version: "v1.2 @ abc1234", update: "available" }),
    { text: "GitHub · v1.2 @ abc1234", title: "github:acme/kit/skills@v1.2", updateAvailable: true },
  );
  assert.deepEqual(
    sourceChipInfo({ source_id: "s2", label: "npm:@mcp/fs@1.0.0", version: "1.0.0", update: "up_to_date" }),
    { text: "npm · 1.0.0", title: "npm:@mcp/fs@1.0.0", updateAvailable: false },
  );
  assert.deepEqual(
    sourceChipInfo({ source_id: "s3", label: "local:/opt/skills", version: "sha256:abcd1234", update: null }),
    { text: "Local · sha256:abcd1234", title: "local:/opt/skills", updateAvailable: false },
  );
  assert.deepEqual(
    sourceChipInfo({ source_id: "s4", label: "marketplace:github:o/cat › tools", version: null, update: "unpinned" }),
    { text: "Marketplace", title: "marketplace:github:o/cat › tools", updateAvailable: false },
  );
});

test("sourceById and collectMcpDrafts extract source metadata and flattened sorted drafts", () => {
  const sources = [
    {
      id: "s2",
      label: "github:z/repo",
      drafts: [{ name: "beta", server: { type: "http", url: "https://b.example/mcp" }, warnings: [] }],
    },
    {
      id: "s1",
      label: "github:a/repo",
      drafts: [
        { name: "zeta", server: { type: "stdio", command: "npx", args: ["-y", "z"] }, warnings: ["Needs secret X"] },
        { name: "alpha", server: { type: "stdio", command: "node", args: ["a.js"] }, warnings: [] },
      ],
    },
  ];
  assert.equal(sourceById(sources, "s1")?.label, "github:a/repo");
  assert.equal(sourceById(sources, "missing"), null);

  const drafts = collectMcpDrafts(sources);
  assert.deepEqual(drafts.map((entry) => [entry.source.id, entry.draft.name, entry.transport, entry.summary]), [
    ["s1", "alpha", "stdio", "node a.js"],
    ["s2", "beta", "http", "https://b.example/mcp"],
    ["s1", "zeta", "stdio", "npx -y z"],
  ]);
  assert.deepEqual(collectMcpDrafts(null), []);
});

test("declaredOriginFields and buildDeclaredOrigin support npm and github origins", () => {
  assert.deepEqual(DECLARED_ORIGIN_KINDS.map((item) => item.value), ["npm", "github"]);

  assert.deepEqual(declaredOriginFields(null), {
    kind: "npm",
    package: "",
    repo: "",
    version: "",
    token_secret: "",
  });
  assert.deepEqual(declaredOriginFields({ kind: "npm", package: "@mcp/fs", version: "1.2.3" }), {
    kind: "npm",
    package: "@mcp/fs",
    repo: "",
    version: "1.2.3",
    token_secret: "",
  });
  assert.deepEqual(
    declaredOriginFields({ kind: "github", repo: "acme/mcp", reference: "v2.0", token_secret: "gh-tok" }),
    {
      kind: "github",
      package: "",
      repo: "acme/mcp",
      version: "v2.0",
      token_secret: "gh-tok",
    },
  );

  assert.deepEqual(
    buildDeclaredOrigin("npm", { package: "@mcp/fs", version: "1.2.3" }),
    { kind: "npm", package: "@mcp/fs", version: "1.2.3" },
  );
  assert.deepEqual(
    buildDeclaredOrigin("npm", { package: "@mcp/fs@2.0.0", version: "" }),
    { kind: "npm", package: "@mcp/fs", version: "2.0.0" },
  );
  assert.deepEqual(
    buildDeclaredOrigin("github", { repo: "https://github.com/acme/mcp", version: "v1.0", token_secret: "gh-tok" }),
    { kind: "github", repo: "acme/mcp", reference: "v1.0", token_secret: "gh-tok" },
  );
  assert.equal(typeof buildDeclaredOrigin("github", { repo: "bad" }).error, "string");
  assert.equal(typeof buildDeclaredOrigin("local", { path: "/tmp" }).error, "string");
});
