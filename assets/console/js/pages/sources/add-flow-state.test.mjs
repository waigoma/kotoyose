// DOM-free unit tests for the Sources add/update wizard state machine (`add-flow-state.js`).
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CATALOG_KINDS,
  CONFLICT_LABELS,
  FLOW_MODES,
  LAYOUT_LABELS,
  LOCAL_CHANGE_CHOICES,
  SOURCE_KINDS,
  applyCatalogFailed,
  applyCatalogLoaded,
  applyPreviewFailed,
  applyPreviewLoaded,
  applySubmitFailed,
  applySubmitSucceeded,
  buildCatalogLocation,
  buildFlowOrigin,
  buildSubmitRequest,
  canPreview,
  canSubmit,
  createAddState,
  createUpdateState,
  layoutLabel,
  modifiedSkillNames,
  pluginSourceLabel,
  requiresLocalChangesChoice,
  selectPlugin,
  setCatalogField,
  setCatalogKind,
  setDraftIncluded,
  setField,
  setKind,
  setLocalChanges,
  setSkillIncluded,
  setSkillName,
  skillConflictReasons,
  startCatalogLoad,
  startPreview,
  startSubmit,
} from "./add-flow-state.js";

const samplePreview = (overrides = {}) => ({
  origin: { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2" },
  resolved: {
    concrete: { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2" },
    pin: { kind: "github", sha: "abc1234567890", tracking: { type: "tag", name: "v1.2" } },
  },
  version: "v1.2 @ abc1234",
  layout: "claude_plugin",
  skills: [
    { source_path: "skills/pdf", name: "pdf", description: "PDF", files: 2, bytes: 1024, conflict: null, modified: false },
  ],
  mcp_drafts: [
    { name: "fs", server: { type: "stdio", command: "npx", args: ["-y", "@mcp/fs"] }, warnings: [], conflict: null },
  ],
  ignored: [],
  skipped: [],
  existing_source_id: null,
  ...overrides,
});

test("policy tables expose expected kinds, labels, and choices", () => {
  assert.deepEqual(SOURCE_KINDS.map((k) => k.value), ["github", "marketplace", "npm", "local"]);
  assert.deepEqual(CATALOG_KINDS.map((k) => k.value), ["github", "local"]);
  assert.deepEqual(LOCAL_CHANGE_CHOICES.map((c) => c.value), ["keep", "overwrite"]);
  assert.equal(layoutLabel("claude_plugin"), LAYOUT_LABELS.claude_plugin);
  assert.equal(layoutLabel("single_skill"), "Single skill");
  assert.equal(layoutLabel("skill_collection"), "Skill collection");
  assert.equal(pluginSourceLabel({ source: "relative", supported: true }), "Catalog folder");
  assert.equal(pluginSourceLabel({ source: "git", supported: false }), "Unsupported (git)");
  assert.equal(pluginSourceLabel({ source: "unsupported", supported: false }), "Unsupported");
});

test("add state switches kinds, builds origins, and clears stale previews on edit", () => {
  let state = createAddState();
  assert.equal(state.mode, FLOW_MODES.ADD);
  assert.equal(state.kind, "github");
  assert.equal(state.dirty, false);
  assert.equal(canSubmit(state), false);

  state = setField(state, "github", "repo", "https://github.com/acme/toolkit/tree/v1.2/skills");
  state = setField(state, "github", "token_secret", "gh-token");
  assert.equal(state.dirty, true);
  assert.deepEqual(buildFlowOrigin(state), {
    kind: "github",
    repo: "acme/toolkit",
    path: "skills",
    reference: "v1.2",
    token_secret: "gh-token",
  });

  state = startPreview(state);
  state = applyPreviewLoaded(state, samplePreview(), state.previewToken);
  assert.equal(canSubmit(state), true);

  // Editing any field clears the stale preview.
  state = setField(state, "github", "reference", "v1.3");
  assert.equal(state.preview, null);
  assert.equal(canSubmit(state), false);
  assert.equal(buildSubmitRequest(state), null);

  // Switching kinds preserves per-kind inputs and validates npm/local origins.
  state = setKind(state, "npm");
  state = setField(state, "npm", "package", "@acme/skills@1.2.3");
  state = setField(state, "npm", "path", "skills");
  assert.deepEqual(buildFlowOrigin(state), {
    kind: "npm",
    package: "@acme/skills",
    version: "1.2.3",
    path: "skills",
  });

  state = setKind(state, "local");
  state = setField(state, "local", "path", "/srv/skills");
  assert.deepEqual(buildFlowOrigin(state), { kind: "local", path: "/srv/skills" });

  // Unknown kind is ignored without crashing.
  const before = state;
  assert.equal(setKind(state, "ftp"), before);
});

test("marketplace catalog loading rejects unsupported plugin selection", () => {
  let state = setKind(createAddState(), "marketplace");
  assert.equal(canPreview(state), false);

  state = setCatalogField(state, "github", "repo", "acme/catalog");
  assert.deepEqual(buildCatalogLocation(state), { kind: "github", repo: "acme/catalog" });

  state = startCatalogLoad(state);
  assert.equal(state.marketplace.loading, true);

  state = applyCatalogLoaded(state, {
    name: "Acme Catalog",
    version: "1.0.0",
    plugins: [
      { name: "good-plugin", description: "Supported", version: "1.0", source: "relative", supported: true },
      { name: "bad-plugin", description: "Unsupported", version: "1.0", source: "git", supported: false },
    ],
  }, state.marketplace.catalogToken);
  assert.equal(state.marketplace.loading, false);
  assert.equal(canPreview(state), false);

  // Selecting an unsupported plugin is refused.
  state = selectPlugin(state, "bad-plugin");
  assert.equal(state.marketplace.selectedPlugin, "");
  assert.equal(canPreview(state), false);

  // Selecting a supported plugin enables Preview and builds a marketplace origin.
  state = selectPlugin(state, "good-plugin");
  assert.equal(state.marketplace.selectedPlugin, "good-plugin");
  assert.equal(canPreview(state), true);
  assert.deepEqual(buildFlowOrigin(state), {
    kind: "marketplace",
    catalog: { kind: "github", repo: "acme/catalog" },
    plugin: "good-plugin",
  });

  // Switching catalog kind to local resets catalog & selection.
  state = setCatalogKind(state, "local");
  assert.equal(state.marketplace.catalog, null);
  assert.equal(state.marketplace.selectedPlugin, "");
  state = setCatalogField(state, "local", "path", "/opt/catalog");
  assert.deepEqual(buildCatalogLocation(state), { kind: "local", path: "/opt/catalog" });

  state = startCatalogLoad(state);
  state = applyCatalogFailed(state, "catalog not found", state.marketplace.catalogToken);
  assert.equal(state.marketplace.error, "catalog not found");
});

test("skill conflicts block submit until renamed or unchecked", () => {
  const preview = samplePreview({
    skills: [
      { source_path: "skills/a", name: "existing", conflict: "exists", modified: false },
      { source_path: "skills/b", name: "other", conflict: "other_source", modified: false },
      { source_path: "skills/c", name: "bad name", conflict: "invalid_name", modified: false },
    ],
  });
  let state = startPreview(createAddState());
  state = applyPreviewLoaded(state, preview, state.previewToken);
  assert.equal(canSubmit(state), false);

  const reasons = skillConflictReasons(state.selection, state.preview);
  assert.equal(reasons.get("skills/a"), CONFLICT_LABELS.exists);
  assert.equal(reasons.get("skills/b"), CONFLICT_LABELS.other_source);
  assert.equal(reasons.get("skills/c"), CONFLICT_LABELS.invalid_name);

  // Rename skills/a and skills/c, uncheck skills/b -> unblocks submit.
  state = setSkillName(state, "skills/a", "renamed-a");
  assert.equal(canSubmit(state), false);
  state = setSkillIncluded(state, "skills/b", false);
  assert.equal(canSubmit(state), false);
  state = setSkillName(state, "skills/c", "valid-c");
  assert.equal(skillConflictReasons(state.selection, state.preview).size, 0);
  assert.equal(canSubmit(state), true);

  // Renaming skills/c to duplicate skills/a blocks submit again.
  state = setSkillName(state, "skills/c", "renamed-a");
  assert.equal(canSubmit(state), false);
  assert.equal(skillConflictReasons(state.selection, state.preview).get("skills/c"), CONFLICT_LABELS.duplicate);

  // Fix duplicate and toggle draft off; verify install payload.
  state = setSkillName(state, "skills/c", "valid-c");
  state = setDraftIncluded(state, "fs", false);
  assert.deepEqual(buildSubmitRequest(state), {
    origin: preview.origin,
    resolved: preview.resolved,
    skills: [
      { source_path: "skills/a", name: "renamed-a" },
      { source_path: "skills/c", name: "valid-c" },
    ],
    mcp_drafts: [],
  });
});

test("update state stays clean on preview load, reuses stored origin, and gates local_changes on included modified skills", () => {
  const source = {
    id: "src-gh",
    origin: {
      kind: "marketplace",
      catalog: { kind: "github", repo: "acme/catalog", reference: "v2" },
      plugin: "toolkit",
    },
    kind: "imported",
  };
  let state = createUpdateState(source);
  assert.equal(state.mode, FLOW_MODES.UPDATE);
  assert.equal(state.sourceId, "src-gh");
  assert.equal(state.dirty, false);
  assert.deepEqual(buildFlowOrigin(state), source.origin);

  const preview = samplePreview({
    origin: source.origin,
    skills: [
      { source_path: "skills/review", name: "review", conflict: null, modified: true },
      { source_path: "skills/pdf", name: "pdf", conflict: null, modified: false },
    ],
    mcp_drafts: [],
  });
  state = startPreview(state);
  state = applyPreviewLoaded(state, preview, state.previewToken);
  assert.equal(state.dirty, false, "loading preview must not mark update state dirty");
  assert.deepEqual(buildFlowOrigin(state), source.origin, "Refresh preview keeps stored origin");
  assert.deepEqual(modifiedSkillNames(state.preview, state.selection), ["review"]);
  assert.equal(requiresLocalChangesChoice(state), true);
  assert.equal(canSubmit(state), false);

  // Unchecking the only modified skill removes the Keep/Overwrite requirement.
  state = setSkillIncluded(state, "skills/review", false);
  assert.equal(state.dirty, true, "toggling a skill is a user edit");
  assert.deepEqual(buildFlowOrigin(state), source.origin, "Refresh preview still reuses stored origin after edits");
  assert.deepEqual(modifiedSkillNames(state.preview, state.selection), []);
  assert.equal(requiresLocalChangesChoice(state), false);
  assert.equal(canSubmit(state), true);
  assert.deepEqual(buildSubmitRequest(state), {
    resolved: preview.resolved,
    skills: [{ source_path: "skills/pdf", name: "pdf" }],
    mcp_drafts: [],
  });

  // Re-including the modified skill restores the Keep/Overwrite requirement.
  state = setSkillIncluded(state, "skills/review", true);
  assert.equal(requiresLocalChangesChoice(state), true);
  assert.equal(canSubmit(state), false);

  // Invalid choice is ignored.
  state = setLocalChanges(state, "merge");
  assert.equal(state.localChanges, null);
  assert.equal(canSubmit(state), false);

  state = setLocalChanges(state, "keep");
  assert.equal(canSubmit(state), true);
  assert.deepEqual(buildSubmitRequest(state), {
    resolved: preview.resolved,
    skills: [
      { source_path: "skills/review", name: "review" },
      { source_path: "skills/pdf", name: "pdf" },
    ],
    mcp_drafts: [],
    local_changes: "keep",
  });

  state = startSubmit(state);
  assert.equal(canSubmit(state), false);
  state = applySubmitFailed(state, "conflict");
  assert.equal(state.submitError, "conflict");
  assert.equal(canSubmit(state), true);

  state = applySubmitSucceeded(startSubmit(state));
  assert.equal(state.dirty, false);
  assert.equal(state.submitting, false);

  // Preview failure resets previewLoading and records error.
  state = startPreview(state);
  state = applyPreviewFailed(state, "network down", state.previewToken);
  assert.equal(state.previewLoading, false);
  assert.equal(state.previewError, "network down");
});

test("stale preview and catalog responses are dropped on edit, kind switch, or catalog change", () => {
  // Edit during pending preview drops the old response; Install cannot submit the old origin.
  let state = setField(createAddState(), "github", "repo", "acme/old");
  state = startPreview(state);
  const oldToken = state.previewToken;
  assert.equal(state.previewLoading, true);

  state = setField(state, "github", "repo", "acme/new");
  assert.equal(state.previewLoading, false, "edit cancels loading so user can re-preview immediately");
  assert.equal(canPreview(state), true);
  assert.ok(state.previewToken > oldToken);

  const oldPreview = samplePreview({ origin: { kind: "github", repo: "acme/old" } });
  const newPreview = samplePreview({ origin: { kind: "github", repo: "acme/new" } });
  state = applyPreviewLoaded(state, oldPreview, oldToken);
  assert.equal(state.preview, null, "stale preview response must be ignored");
  assert.equal(canSubmit(state), false);
  assert.equal(buildSubmitRequest(state), null);

  state = applyPreviewFailed(state, "old failure", oldToken);
  assert.equal(state.previewError, null, "stale preview error must be ignored");

  // Starting a fresh preview still ignores the old response and accepts the current one.
  state = startPreview(state);
  const newToken = state.previewToken;
  state = applyPreviewLoaded(state, oldPreview, oldToken);
  assert.equal(state.preview, null);
  assert.equal(state.previewLoading, true);
  state = applyPreviewLoaded(state, newPreview, newToken);
  assert.equal(canSubmit(state), true);
  assert.deepEqual(buildSubmitRequest(state).origin, { kind: "github", repo: "acme/new" });

  // Editing after a preview loaded clears it so Install cannot submit a different origin.
  state = setField(state, "github", "repo", "acme/other");
  assert.equal(canSubmit(state), false);
  assert.equal(buildSubmitRequest(state), null);

  // Kind switch during pending preview drops the old response.
  state = startPreview(state);
  const preSwitchToken = state.previewToken;
  state = setKind(state, "marketplace");
  assert.equal(state.previewLoading, false);
  state = applyPreviewLoaded(state, newPreview, preSwitchToken);
  assert.equal(state.preview, null);

  // Catalog edit / catalog kind switch during pending catalog load drops stale catalog.
  state = setCatalogField(state, "github", "repo", "acme/cat-old");
  state = startCatalogLoad(state);
  const oldCatToken = state.marketplace.catalogToken;
  state = setCatalogField(state, "github", "repo", "acme/cat-new");
  assert.equal(state.marketplace.loading, false);
  assert.ok(state.marketplace.catalogToken > oldCatToken);
  state = applyCatalogLoaded(state, { name: "Old", plugins: [] }, oldCatToken);
  assert.equal(state.marketplace.catalog, null);
  state = applyCatalogFailed(state, "old catalog err", oldCatToken);
  assert.equal(state.marketplace.error, null);

  // Selecting a new plugin during pending preview drops the old preview.
  state = startCatalogLoad(state);
  state = applyCatalogLoaded(state, {
    name: "Cat",
    plugins: [
      { name: "p1", source: "relative", supported: true },
      { name: "p2", source: "relative", supported: true },
    ],
  }, state.marketplace.catalogToken);
  state = selectPlugin(state, "p1");
  state = startPreview(state);
  const p1Token = state.previewToken;
  state = selectPlugin(state, "p2");
  assert.equal(state.previewLoading, false);
  state = applyPreviewLoaded(state, oldPreview, p1Token);
  assert.equal(state.preview, null);
});
