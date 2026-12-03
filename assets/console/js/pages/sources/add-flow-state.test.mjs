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

  state = applyPreviewLoaded(startPreview(state), samplePreview());
  assert.equal(canSubmit(state), true);

  // Editing any field clears the stale preview.
  state = setField(state, "github", "reference", "v1.3");
  assert.equal(state.preview, null);
  assert.equal(canSubmit(state), false);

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
  });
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

  state = applyCatalogFailed(startCatalogLoad(state), "catalog not found");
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
  let state = applyPreviewLoaded(createAddState(), preview);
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

test("update state requires local_changes choice when any skill is modified", () => {
  const source = {
    id: "src-gh",
    origin: { kind: "github", repo: "acme/toolkit", path: "skills", reference: "v1.2" },
    kind: "imported",
  };
  let state = createUpdateState(source);
  assert.equal(state.mode, FLOW_MODES.UPDATE);
  assert.equal(state.sourceId, "src-gh");
  assert.deepEqual(buildFlowOrigin(state), source.origin);

  const preview = samplePreview({
    skills: [
      { source_path: "skills/review", name: "review", conflict: null, modified: true },
    ],
    mcp_drafts: [],
  });
  state = applyPreviewLoaded(startPreview(state), preview);
  assert.deepEqual(modifiedSkillNames(state.preview), ["review"]);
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
    skills: [{ source_path: "skills/review", name: "review" }],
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
  state = applyPreviewFailed(startPreview(state), "network down");
  assert.equal(state.previewLoading, false);
  assert.equal(state.previewError, "network down");
});
