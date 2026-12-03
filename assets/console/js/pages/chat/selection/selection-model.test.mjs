import assert from "node:assert/strict";
import { test } from "node:test";
import {
  allowedPresets, initialSelection, lastCompletedTurnModel,
  chooseEngine, chooseEffort, chooseToolset, choosePlace, chooseFolder, chooseApproval, chooseAlias,
  engineGroups, savedGroups, effortStepsFor, validateSelection, requestFields, chipLabels, settingsPatch,
} from "./selection-model.js";

function makeCatalog() {
  return {
    presets: [
      { id: "read-only", label: "Read only", ceiling: "read", rules: { read: "allow", edit: "deny", execute: "deny", other: "deny" } },
      { id: "edit-auto", label: "Auto edit, no commands", ceiling: "write", rules: { read: "allow", edit: "allow", execute: "deny", other: "deny" } },
      { id: "edit-auto-ask", label: "Auto edit, ask for the rest", ceiling: "write", rules: { read: "allow", edit: "allow", execute: "ask", other: "ask" } },
      { id: "ask-all", label: "Ask for everything but reads", ceiling: "write", rules: { read: "allow", edit: "ask", execute: "ask", other: "ask" } },
      { id: "full", label: "Allow everything", ceiling: "full", rules: { read: "allow", edit: "allow", execute: "allow", other: "allow" } },
    ],
    default_preset: "edit-auto-ask",
    tool_classes: ["read", "edit", "execute", "other"],
    effort_steps: {
      claude: ["low", "medium", "high", "xhigh", "max"],
      codex: ["none", "minimal", "low", "medium", "high", "xhigh"],
      openai: ["none", "minimal", "low", "medium", "high"],
      acp: [],
    },
    engines: [
      {
        name: "win-only", label: "Win Only", provider: "codex", description: null, driver: "codex", model: "gpt-6.2-sol",
        effort: "low", efforts: ["none", "minimal", "low", "medium", "high", "xhigh"], context_window: 200000,
        places: { host: { error: "no connection for engine 'win-only' on place 'host'" }, win: { connection: "codex-win" } },
      },
      {
        name: "opus", label: "Claude Opus", provider: "claude", description: null, driver: "claude", model: "claude-opus-5-5",
        effort: "high", efforts: ["low", "medium", "high", "xhigh", "max"], context_window: 200000,
        places: { host: { connection: "claude-cli" }, win: { error: "no connection for engine 'opus' on place 'win'" } },
      },
      {
        name: "sol", label: "gpt-6.2-sol", provider: "codex", description: null, driver: "codex", model: "gpt-6.2-sol",
        effort: "low", efforts: ["none", "minimal", "low", "medium", "high", "xhigh"], context_window: 128000,
        places: { host: { connection: "codex-cli" }, win: { connection: "codex-win" } },
      },
      {
        name: "agy", label: "AGY", provider: "antigravity", description: null, driver: "acp", model: "agy-default",
        effort: null, efforts: [], context_window: null,
        places: { host: { error: "ambiguous connection for engine 'agy' on place 'host': a, b; set engines.agy.connections" }, win: { connection: "agy-win" } },
      },
    ],
    toolsets: [
      { name: "coding", description: "Coding", approval: "edit-auto", prompts: [], mcps: [], skills: [], delegates: [], skills_mode: "inline" },
      { name: "research", description: "Research", approval: null, prompts: [], mcps: [], skills: [], delegates: [], skills_mode: "inline" },
    ],
    places: [
      { name: "host", on: "host", isolation: "local", description: "Host", cwd: "/work", roots: ["/work"], browse: "host" },
      { name: "win", on: "child:win", isolation: "local", description: "Win", cwd: "C:\\proj", roots: ["C:\\proj"], browse: "child" },
    ],
    aliases: [
      { name: "dev", form: "compose", compose: { engine: "opus", toolset: "coding", place: "host", approval: null }, driver: "claude", model: "claude-opus-5-5", place: "host", placement: "local", approval_preset: "edit-auto-ask", description: "Dev compose alias" },
      { name: "flat-claude", form: "flat", compose: null, driver: "claude", model: "claude-sonnet", place: null, placement: "local", approval_preset: null, description: null },
    ],
    pools: [{ name: "default-pool", candidates: ["dev", "flat-claude"] }],
  };
}

test("initial_selection_precedence", () => {
  const catalog = makeCatalog();
  const project = { name: "web", label: "Web", place: "win", folder: "C:\\proj\\web", engine: "sol", toolset: "coding", approval: "ask-all" };
  const preferred = { mode: "compose", engine: "sol", toolset: "research", place: "host", folder: "/work/pref", effort: "medium", approval: "read-only" };

  // 1. Session settings win over project, lastCompletedModel, preferred, default.
  const fromSession = initialSelection({
    catalog,
    sessionSettings: { engine: "opus", toolset: "research", place: "host", cwd: "/work/session", reasoning_effort: "xhigh", approval: "edit-auto", project: "web" },
    project,
    lastCompletedModel: "dev",
    preferred,
  });
  assert.deepEqual(fromSession, {
    mode: "compose", alias: null, engine: "opus", toolset: "research",
    place: "host", folder: "/work/session", effort: "xhigh", approval: "edit-auto", project: "web",
  });

  const fromSessionAlias = initialSelection({
    catalog,
    sessionSettings: { alias: "flat-claude", cwd: "/work/a", reasoning_effort: "low", approval: "read-only" },
    project,
    lastCompletedModel: "dev",
    preferred,
  });
  assert.equal(fromSessionAlias.mode, "alias");
  assert.equal(fromSessionAlias.alias, "flat-claude");
  assert.equal(fromSessionAlias.engine, null);
  assert.equal(fromSessionAlias.folder, "/work/a");
  assert.equal(fromSessionAlias.effort, "low");
  assert.equal(fromSessionAlias.approval, "read-only");

  // 2. Project defaults win over lastCompletedModel, preferred, default.
  const fromProject = initialSelection({ catalog, project, lastCompletedModel: "dev", preferred });
  assert.equal(fromProject.mode, "compose");
  assert.equal(fromProject.engine, "sol");
  assert.equal(fromProject.toolset, "coding");
  assert.equal(fromProject.place, "win");
  assert.equal(fromProject.folder, "C:\\proj\\web");
  assert.equal(fromProject.approval, "ask-all");
  assert.equal(fromProject.project, "web");

  // 3. Last completed turn's model wins over preferred and default (alias mode).
  const fromCompleted = initialSelection({ catalog, lastCompletedModel: "dev", preferred });
  assert.equal(fromCompleted.mode, "alias");
  assert.equal(fromCompleted.alias, "dev");
  assert.equal(fromCompleted.place, "host");
  assert.equal(fromCompleted.engine, null);

  // 4. Preferred wins over default.
  const fromPreferred = initialSelection({ catalog, preferred });
  assert.equal(fromPreferred.mode, "compose");
  assert.equal(fromPreferred.engine, "sol");
  assert.equal(fromPreferred.toolset, "research");
  assert.equal(fromPreferred.folder, "/work/pref");
  assert.equal(fromPreferred.effort, "medium");
  assert.equal(fromPreferred.approval, "read-only");

  // 5. Fallback: first engine resolvable on the first place (skips win-only, picks opus on host).
  const fromDefault = initialSelection({ catalog });
  assert.equal(fromDefault.mode, "compose");
  assert.equal(fromDefault.place, "host");
  assert.equal(fromDefault.engine, "opus");
  assert.equal(fromDefault.effort, "high");
  assert.equal(fromDefault.approval, "edit-auto-ask");

  // Project without default engine falls through to first resolvable engine on project.place, keeping project folder/place.
  const projectNoEngine = initialSelection({
    catalog,
    sessionSettings: { reasoning_effort: "low" },
    project: { name: "win-app", place: "win", folder: "C:\\proj\\win-app" },
  });
  assert.equal(projectNoEngine.mode, "compose");
  assert.equal(projectNoEngine.place, "win");
  assert.equal(projectNoEngine.engine, "win-only");
  assert.equal(projectNoEngine.folder, "C:\\proj\\win-app");
  assert.equal(projectNoEngine.effort, "low");
  assert.equal(projectNoEngine.project, "win-app");
});

test("failed_turn_does_not_pick_model", () => {
  const catalog = makeCatalog();
  const onlyFailed = [
    { id: 1, model: "flat-claude", status: "failed" },
    { id: 2, model: "dev", status: "in_progress" },
  ];
  assert.equal(lastCompletedTurnModel(onlyFailed), null);

  const mixed = [
    { id: 1, model: "dev", status: "completed" },
    { id: 2, model: "flat-claude", status: "failed" },
  ];
  assert.equal(lastCompletedTurnModel(mixed), "dev");

  const sel = initialSelection({ catalog, turns: onlyFailed, preferred: { mode: "compose", engine: "sol", place: "host" } });
  assert.equal(sel.mode, "compose");
  assert.equal(sel.engine, "sol");
  assert.equal(sel.alias, null);

  const selAfterMixed = initialSelection({ catalog, turns: mixed, preferred: { mode: "compose", engine: "sol", place: "host" } });
  assert.equal(selAfterMixed.mode, "alias");
  assert.equal(selAfterMixed.alias, "dev");
});

test("choose_place_drops_unresolvable_engine", () => {
  const catalog = makeCatalog();
  const start = {
    mode: "compose", alias: null, engine: "opus", toolset: "coding",
    place: "host", folder: "/work/repo", effort: "high", approval: "edit-auto-ask", project: null,
  };
  const onWin = choosePlace(start, catalog, "win");
  assert.equal(onWin.place, "win");
  assert.equal(onWin.engine, null);
  assert.equal(onWin.effort, null);
  assert.equal(onWin.folder, null);
  assert.equal(onWin.toolset, "coding");
  assert.equal(start.engine, "opus");
  assert.equal(start.folder, "/work/repo");

  // B21: changing place always clears folder, even when engine resolves on the new place.
  const solOnWin = choosePlace({ ...start, engine: "sol", effort: "low", folder: "C:\\proj\\app" }, catalog, "win");
  assert.equal(solOnWin.place, "win");
  assert.equal(solOnWin.engine, "sol");
  assert.equal(solOnWin.effort, "low");
  assert.equal(solOnWin.folder, null);

  // Choosing the same place keeps both folder and resolvable engine.
  const sameHost = choosePlace(start, catalog, "host");
  assert.equal(sameHost.place, "host");
  assert.equal(sameHost.engine, "opus");
  assert.equal(sameHost.effort, "high");
  assert.equal(sameHost.folder, "/work/repo");
});

test("project_place_override_clears_unresolvable_engine", () => {
  const catalog = makeCatalog();
  // opus does not resolve on win: project.place overriding preferred.place must clear engine & effort.
  const cleared = initialSelection({
    catalog,
    preferred: { mode: "compose", engine: "opus", toolset: "coding", place: "host", folder: "/work/pref", effort: "high", approval: "read-only" },
    project: { name: "win-app", place: "win", folder: "C:\\proj\\win-app" },
  });
  assert.equal(cleared.mode, "compose");
  assert.equal(cleared.place, "win");
  assert.equal(cleared.engine, null);
  assert.equal(cleared.effort, null);
  assert.equal(cleared.folder, "C:\\proj\\win-app");
  assert.equal(cleared.toolset, "coding");
  assert.equal(cleared.project, "win-app");

  // sol resolves on win: engine & effort stay; old place's folder is cleared when project has no folder.
  const kept = initialSelection({
    catalog,
    preferred: { mode: "compose", engine: "sol", place: "host", folder: "/work/pref", effort: "medium" },
    project: { name: "win-bare", place: "win" },
  });
  assert.equal(kept.place, "win");
  assert.equal(kept.engine, "sol");
  assert.equal(kept.effort, "medium");
  assert.equal(kept.folder, null);
  assert.equal(kept.project, "win-bare");
});

test("engine_groups_mark_unresolvable_with_reason", () => {
  const hostGroups = engineGroups(makeCatalog(), "host");
  assert.deepEqual(hostGroups.map((g) => g.provider), ["codex", "claude", "antigravity"]);
  assert.deepEqual(hostGroups[0].engines, [
    { name: "win-only", label: "Win Only", disabled: true, reason: "no connection for engine 'win-only' on place 'host'" },
    { name: "sol", label: "gpt-6.2-sol", disabled: false, reason: null },
  ]);
  assert.deepEqual(hostGroups[1].engines, [{ name: "opus", label: "Claude Opus", disabled: false, reason: null }]);
  assert.deepEqual(hostGroups[2].engines, [
    { name: "agy", label: "AGY", disabled: true, reason: "ambiguous connection for engine 'agy' on place 'host': a, b; set engines.agy.connections" },
  ]);
});

test("effort_steps_from_catalog", () => {
  const catalog = makeCatalog();
  assert.deepEqual(effortStepsFor(catalog, "opus"), ["low", "medium", "high", "xhigh", "max"]);
  assert.deepEqual(effortStepsFor(catalog, "sol"), ["none", "minimal", "low", "medium", "high", "xhigh"]);
  assert.deepEqual(effortStepsFor(catalog, "agy"), []);
  assert.deepEqual(effortStepsFor(catalog, "unknown"), []);

  const sparse = { effort_steps: { codex: ["low", "high"], acp: [] }, engines: [{ name: "c", driver: "codex" }, { name: "a", driver: "acp" }] };
  assert.deepEqual(effortStepsFor(sparse, "c"), ["low", "high"]);
  assert.deepEqual(effortStepsFor(sparse, "a"), []);
});

test("validate_selection_reasons", () => {
  const catalog = makeCatalog();
  const valid = {
    mode: "compose", alias: null, engine: "opus", toolset: "coding",
    place: "host", folder: "/work/app", effort: "high", approval: "edit-auto-ask", project: null,
  };
  assert.deepEqual(validateSelection(valid, catalog), []);
  assert.deepEqual(validateSelection({ ...valid, engine: null, effort: null }, catalog), ["Choose an engine"]);
  // B13/B20/B22: matrix error text (including "has no connection") is rendered verbatim from cell.error only.
  assert.deepEqual(
    validateSelection({ ...valid, engine: "opus", place: "win", folder: "C:\\proj\\app" }, catalog),
    ["no connection for engine 'opus' on place 'win'"],
  );
  const withServerHasNoConn = {
    ...catalog,
    engines: catalog.engines.map((e) => (
      e.name === "opus"
        ? { ...e, places: { ...e.places, win: { error: "opus has no connection on win" }, empty: {} } }
        : e
    )),
  };
  assert.deepEqual(
    validateSelection({ ...valid, engine: "opus", place: "win" }, withServerHasNoConn),
    ["opus has no connection on win"],
  );
  assert.deepEqual(
    validateSelection({ ...valid, engine: "agy", place: "host", effort: null }, catalog),
    ["ambiguous connection for engine 'agy' on place 'host': a, b; set engines.agy.connections"],
  );
  // B22: missing matrix cell (or cell without error/connection) returns "Choose an engine", never a Console-made "has no connection".
  assert.deepEqual(
    validateSelection({ ...valid, engine: "opus", place: "missing-place" }, catalog),
    ["Choose an engine"],
  );
  assert.deepEqual(
    validateSelection({ ...valid, engine: "opus", place: "empty" }, withServerHasNoConn),
    ["Choose an engine"],
  );
  // B21: validateSelection does no client-side root check (server 422 decides).
  assert.deepEqual(validateSelection({ ...valid, folder: "/etc/passwd" }, catalog), []);
  assert.deepEqual(validateSelection({ ...valid, folder: "/work/../etc" }, catalog), []);
  // Brief's exact effort mismatch string.
  assert.deepEqual(validateSelection({ ...valid, effort: "minimal" }, catalog), ["opus does not offer effort minimal"]);
  assert.deepEqual(
    validateSelection({ ...valid, engine: "agy", place: "win", folder: "C:\\proj\\a", effort: "low" }, catalog),
    ["agy does not offer effort low"],
  );
  // No invented "Unknown engine/place/toolset/alias" or "Choose a place" strings.
  assert.deepEqual(validateSelection({ ...valid, engine: "deleted-engine", effort: null }, catalog), ["Choose an engine"]);
  assert.deepEqual(validateSelection({ ...valid, mode: "alias", alias: "deleted-alias", effort: null }, catalog), ["Choose an engine"]);
  assert.deepEqual(validateSelection({ ...valid, toolset: "deleted-toolset" }, catalog), []);
  assert.deepEqual(validateSelection({ ...valid, place: null }, catalog), []);
});

test("request_fields_compose_and_alias_modes", () => {
  const compose = {
    mode: "compose", alias: null, engine: "opus", toolset: "coding",
    place: "host", folder: "/work/app", effort: "high", approval: "edit-auto-ask", project: "web",
  };
  assert.deepEqual(requestFields(compose), {
    model: "adhoc:opus/coding/host",
    selection: { engine: "opus", toolset: "coding", place: "host", approval: "edit-auto-ask", project: "web" },
    cwd: "/work/app",
    reasoning_effort: "high",
  });
  assert.deepEqual(requestFields({ ...compose, toolset: null, folder: null, effort: null, project: null }), {
    model: "adhoc:opus/-/host",
    selection: { engine: "opus", toolset: null, place: "host", approval: "edit-auto-ask", project: null },
    cwd: null,
    reasoning_effort: null,
  });
  assert.deepEqual(
    requestFields({ mode: "alias", alias: "dev", engine: null, toolset: null, place: "host", folder: "/work/app", effort: "low", approval: "ask-all", project: "web" }),
    { model: "dev", selection: { approval: "ask-all", project: "web" }, cwd: "/work/app", reasoning_effort: "low" },
  );
});

test("chip_labels", () => {
  const catalog = makeCatalog();
  const compose = {
    mode: "compose", alias: null, engine: "sol", toolset: null,
    place: "host", folder: "/work/repo", effort: "low", approval: "edit-auto-ask", project: null,
  };
  assert.deepEqual(chipLabels(compose, catalog), {
    engine: "Codex gpt-6.2-sol · low",
    toolset: "No toolset",
    place: "host",
    folder: "/work/repo",
    approval: "Auto edit, ask for the rest",
  });
  assert.deepEqual(chipLabels({ ...compose, toolset: "coding", effort: null, folder: null, approval: "read-only" }, catalog), {
    engine: "Codex gpt-6.2-sol",
    toolset: "coding",
    place: "host",
    folder: "/work",
    approval: "Read only",
  });
  const flatAliasSel = chooseAlias(compose, catalog, "flat-claude");
  assert.equal(chipLabels(flatAliasSel, catalog).engine, "flat-claude · low");
  assert.equal(chipLabels(flatAliasSel, catalog).place, "local");
  assert.equal(chipLabels(flatAliasSel, catalog).toolset, "No toolset");
});

test("savedGroups accepts api.tags() shape only with Untagged last", () => {
  const catalog = makeCatalog();
  // Exact shape returned by api.tags() -> GET /admin/tags: { tags: { alias: { ... }, ... } }
  assert.deepEqual(savedGroups(catalog, { tags: { alias: { dev: ["Work", "Primary"] } } }), [
    { tag: "Primary", items: [{ name: "dev", kind: "alias" }] },
    { tag: "Work", items: [{ name: "dev", kind: "alias" }] },
    { tag: "Untagged", items: [{ name: "flat-claude", kind: "alias" }, { name: "default-pool", kind: "pool" }] },
  ]);

  // An alias named "alias" is unambiguous under { tags: { alias: { ... } } }.
  const withKindNamedAlias = { ...catalog, aliases: [{ name: "alias" }], pools: [] };
  assert.deepEqual(savedGroups(withKindNamedAlias, { tags: { alias: { alias: ["Ops"] } } }), [
    { tag: "Ops", items: [{ name: "alias", kind: "alias" }] },
  ]);

  // B22: tags are compared and grouped exactly as returned by the server (no client-side case folding).
  const caseSplit = savedGroups(catalog, {
    tags: {
      alias: { dev: ["Work", "work", "Work"], "flat-claude": ["work"] },
      pool: { "default-pool": ["Work"] },
    },
  });
  const byTag = Object.fromEntries(caseSplit.map((g) => [g.tag, g.items]));
  assert.deepEqual(Object.keys(byTag).sort(), ["Work", "work"]);
  assert.deepEqual(byTag.Work, [{ name: "dev", kind: "alias" }, { name: "default-pool", kind: "pool" }]);
  assert.deepEqual(byTag.work, [{ name: "dev", kind: "alias" }, { name: "flat-claude", kind: "alias" }]);

  // Same-named alias and pool stay distinct when grouped via tag-view.
  const sameNameCatalog = { ...catalog, aliases: [{ name: "shared" }], pools: [{ name: "shared" }] };
  assert.deepEqual(
    savedGroups(sameNameCatalog, { tags: { alias: { shared: ["alpha"] }, pool: { shared: ["beta"] } } }),
    [
      { tag: "alpha", items: [{ name: "shared", kind: "alias" }] },
      { tag: "beta", items: [{ name: "shared", kind: "pool" }] },
    ],
  );

  // Flat or unwrapped shapes are not sniffed: items fall into Untagged.
  const expectedUntagged = [
    { tag: "Untagged", items: [{ name: "dev", kind: "alias" }, { name: "flat-claude", kind: "alias" }, { name: "default-pool", kind: "pool" }] },
  ];
  assert.deepEqual(savedGroups(catalog, { dev: ["Work"] }), expectedUntagged);
  assert.deepEqual(savedGroups(catalog, { alias: { dev: ["Work"] } }), expectedUntagged);
});

test("transitions and settingsPatch cover compose and alias modes", () => {
  const catalog = makeCatalog();
  let sel = initialSelection({ catalog });
  sel = chooseToolset(sel, catalog, "coding");
  sel = chooseFolder(sel, catalog, "/work/demo");
  sel = chooseEffort(sel, catalog, "low");
  sel = chooseApproval(sel, catalog, "ask-all");
  assert.deepEqual(settingsPatch(sel), {
    alias: null, engine: "opus", toolset: "coding", place: "host",
    cwd: "/work/demo", reasoning_effort: "low", approval: "ask-all", project: null,
  });

  const switchedAgy = chooseEngine(sel, catalog, "agy");
  assert.equal(switchedAgy.engine, "agy");
  assert.equal(switchedAgy.effort, null);

  const aliasSel = chooseAlias(sel, catalog, "dev");
  assert.equal(aliasSel.mode, "alias");
  assert.equal(aliasSel.place, "host");
  assert.deepEqual(settingsPatch(aliasSel), {
    alias: "dev", engine: null, toolset: null, place: "host",
    cwd: "/work/demo", reasoning_effort: "low", approval: "edit-auto-ask", project: null,
  });
});

test("allowedPresets exposes full only when the catalog allows it", () => {
  const presets = [{ id: "ask" }, { id: "full", ceiling: "full" }];
  assert.deepEqual(allowedPresets({ presets }), [presets[0]]);
  assert.deepEqual(allowedPresets({ presets, allow_full: true }), presets);
  assert.deepEqual(allowedPresets({}), []);
});
