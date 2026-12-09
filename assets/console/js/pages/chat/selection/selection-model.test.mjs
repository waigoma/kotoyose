import assert from "node:assert/strict";
import { test } from "node:test";
import {
  allowedPresets, initialSelection, lastCompletedTurnModel, chooseModel, chooseModelEffort, chooseEffort,
  chooseToolset, choosePlace, chooseFolder, chooseAlias, modelGroups, savedGroups,
  effortStepsFor, validateSelection, requestFields, chipLabels, settingsPatch, runTargetForModel,
  chooseModelConnection, connectionsAt, effectiveConnection, runTarget, storedConnection,
} from "./selection-model.js";

const opus = "claude/claude-opus-5-5";
const other = "openrouter/openai/gpt-x";
const catalog = {
  models: [
    { model_ref: opus, provider: "claude", label: "Opus 5.5", driver: "cli", efforts: ["low", "high"],
      places: { host: { connection: "local" }, win: { error: "No Claude login" } } },
    { model_ref: other, provider: "openrouter", places: { win: { connection: "remote" } } },
  ],
  combos: [{ name: "fallback", candidates: [{ model: opus, effort: "high" }] }],
  aliases: [{ name: "lead", tags: ["work"], compose: { model: opus, effort: "high", place: "host", toolset: "coding" } },
    { name: "untagged", compose: { model: "fallback", place: "host" } }],
  places: [{ name: "host", cwd: "/work" }, { name: "win" }],
  presets: ["read-only", "ask-all", "edit-auto", "edit-auto-ask", "full"].map((id) => ({ id })),
  default_preset: "ask-all",
  effort_steps: { cli: ["low", "medium", "high"] },
};
const initial = () => initialSelection({ catalog });

test("saved model and effort restore before project defaults and preference", () => {
  const settings = { model: opus, reasoning_effort: "high", cwd: "/custom", project: "web" };
  const selected = initialSelection({ catalog, sessionSettings: settings, project: { model: other }, preferred: "fallback" });
  assert.equal(selected.model, opus);
  assert.equal(selected.effort, "high");
  assert.equal(selected.folder, "/custom");
  assert.equal(settingsPatch(selected).model, opus);
  assert.equal(settingsPatch(selected).reasoning_effort, "high");
  assert.equal(settingsPatch(selected).project, "web");
});

test("old engine settings and preferred names fall back quietly", () => {
  const selection = initialSelection({ catalog, preferred: "old-engine", sessionSettings: { engine: "old-engine", cwd: "/repo", reasoning_effort: "high" } });
  assert.equal(selection.model, opus);
  assert.equal(selection.effort, null);
  assert.equal(selection.folder, "/repo");
  assert.deepEqual(validateSelection(selection, catalog), []);
});

test("effort is limited to the selected model and default is hidden on the chip", () => {
  assert.deepEqual(effortStepsFor(catalog, opus), ["low", "high"]);
  assert.equal(chipLabels(initial(), catalog).model, "Opus 5.5");
  const high = chooseEffort(initial(), catalog, "high");
  assert.equal(chipLabels(high, catalog).model, "Opus 5.5 High");
  assert.equal(requestFields(high).selection.effort, "high");
  assert.equal(requestFields(high).model, `adhoc:${opus}/-/host@high`);
  assert.equal(chooseEffort(high, catalog, "medium").effort, null);
});

test("effort steps prefer a model's ACP, mixed-driver, or explicitly empty list", () => {
  const effortCatalog = {
    models: [
      { model_ref: "agy/sample", driver: "acp", efforts: ["quick", "think"] },
      { model_ref: "mixed", driver: null, efforts: ["none", "low"] },
      { model_ref: "cli/sample", driver: "cli" },
      { model_ref: "cli/no-efforts", driver: "cli", efforts: [] },
    ],
    effort_steps: { acp: [], cli: ["low", "high"] },
  };
  assert.deepEqual(effortStepsFor(effortCatalog, "agy/sample"), ["quick", "think"]);
  assert.deepEqual(effortStepsFor(effortCatalog, "mixed"), ["none", "low"]);
  assert.deepEqual(effortStepsFor(effortCatalog, "cli/sample"), ["low", "high"]);
  assert.deepEqual(effortStepsFor(effortCatalog, "cli/no-efforts"), []);
  assert.deepEqual(effortStepsFor(effortCatalog, "new-model"), []);
  assert.deepEqual(effortStepsFor(null, "agy/sample"), []);
});

test("combo never serializes a direct effort", () => {
  const high = chooseEffort(initial(), catalog, "high");
  const selected = chooseModel(high, catalog, "fallback");
  assert.equal(selected.effort, null);
  assert.deepEqual(effortStepsFor(catalog, selected.model), []);
  assert.deepEqual(requestFields({ ...selected, effort: "high" }), {
    model: "adhoc:fallback/-/host",
    selection: { model: "fallback", place: "host", toolset: null, approval: "ask-all", project: null },
    cwd: null,
  });
});

test("named alias exposes parts and becomes compose upon editing a part", () => {
  const lead = chooseAlias(chooseFolder(initial(), catalog, "/custom"), catalog, "lead");
  assert.equal(lead.folder, "/custom");
  assert.equal(chipLabels(lead, catalog).model, "Opus 5.5 High");
  assert.equal(chipLabels(lead, catalog).toolset, "coding");
  assert.equal(requestFields(lead).model, "lead");
  assert.equal(settingsPatch(lead).alias, "lead");
  const changed = chooseToolset(lead, catalog, "research");
  assert.equal(changed.alias, "lead");
  assert.equal(changed.mode, "compose");
  assert.equal(requestFields(changed).selection.toolset, "research");
  assert.equal(settingsPatch(changed).alias, null);
});

test("changing place clears its folder and resolves the fallback model at the new place", () => {
  const win = choosePlace(chooseFolder(initial(), catalog, "/custom"), catalog, "win");
  assert.equal(win.model, other);
  assert.equal(win.folder, null);
  assert.deepEqual(runTargetForModel(requestFields(win).model, catalog), { mode: "compose", name: other, place: "win" });
  assert.deepEqual(validateSelection({ ...win, model: opus }, catalog), ["No Claude login"]);
});

test("models group by provider and combos, and saved aliases group by tag", () => {
  const groups = modelGroups(catalog, "win");
  assert.deepEqual(groups.map((group) => group.provider), ["claude", "openrouter", "Combos"]);
  assert.deepEqual(groups[0].models[0], { name: opus, label: "Opus 5.5", disabled: true, reason: "No Claude login", older: false });
  assert.deepEqual(savedGroups(catalog).map(({ tag }) => tag), ["work", "No tag"]);
});

test("approvals retain catalog order and Full requires allow_full", () => {
  assert.deepEqual(allowedPresets(catalog).map(({ label }) => label), ["Read only", "Ask all", "Auto edit", "Auto edit, ask"]);
  assert.equal(allowedPresets({ ...catalog, allow_full: true }).at(-1).label, "Full");
});

test("failed, stopped and live turns cannot override the last completed alias", () => {
  const turns = [{ status: "done_unread", model: "lead" }, { status: "failed", model: "untagged" }, { status: "running", model: other }];
  assert.equal(lastCompletedTurnModel(turns), "lead");
  assert.equal(initialSelection({ catalog, turns, preferred: other }).alias, "lead");
});

test("a newly chosen model starts from its remembered effort, or Default when that is stale", () => {
  const start = chooseModel(initial(), catalog, "fallback");
  assert.equal(chooseModel(start, catalog, opus, "high").effort, "high");
  assert.equal(chooseModel(start, catalog, opus, "medium").effort, null, "Opus no longer offers medium");
  assert.equal(chooseModel(start, catalog, opus).effort, null);
  const high = chooseEffort(initial(), catalog, "high");
  assert.equal(chooseModel(high, catalog, opus, "low").effort, "high", "choosing the current model keeps its effort");
  assert.equal(chooseModel(high, catalog, "fallback", "high").effort, null, "combos take no effort");
});

test("an effort chosen beside another model selects that model with it", () => {
  const lead = chooseAlias(initial(), catalog, "lead");
  const low = chooseModelEffort(lead, catalog, opus, "low");
  assert.equal(low.model, opus);
  assert.equal(low.effort, "low");
  assert.equal(low.mode, "compose");
  assert.equal(chooseModelEffort(chooseModel(initial(), catalog, "fallback"), catalog, opus, null).effort, null);
  assert.equal(chooseModelEffort(initial(), catalog, opus, "max").effort, null);
  const current = initial();
  assert.equal(chooseModelEffort(current, catalog, "gone", "low"), current, "an unknown model changes nothing");
});

const token = { name: "claude-token", auth: "subscription", places: ["host", "win"] };
const key = { name: "claude-apikey", auth: "api_key", places: ["host"] };
const twoWays = { ...catalog, models: [
  { ...catalog.models[0], connections: [token, key], places: { host: { connection: "claude-token" }, win: { connection: "claude-token" } } },
  { ...catalog.models[1], latest_in_family: false },
] };

test("the connections of a model are those that run it at the place, in the server's order", () => {
  assert.deepEqual(connectionsAt(twoWays, opus, "host"), [token, key]);
  assert.deepEqual(connectionsAt(twoWays, opus, "win"), [token]);
  assert.deepEqual(connectionsAt(twoWays, opus, null), [], "no place, no choice");
  assert.deepEqual(connectionsAt(twoWays, other, "win"), []);
  assert.equal(modelGroups(twoWays, "host")[1].models[0].older, true);
});

test("a chosen connection is sent, shown on the chip and dropped where it cannot run the model", () => {
  const start = initialSelection({ catalog: twoWays });
  assert.equal(start.connection, null);
  assert.equal(effectiveConnection(start, twoWays), token, "the server's default runs it");
  assert.equal(requestFields(start).selection.connection, undefined);
  assert.equal(chipLabels(start, twoWays).billing, null);
  const api = chooseModelConnection(start, twoWays, opus, "claude-apikey");
  assert.equal(requestFields(api).selection.connection, "claude-apikey");
  assert.equal(chipLabels(api, twoWays).billing, "API");
  assert.deepEqual(runTarget(api), { mode: "compose", name: opus, place: "host", connection: "claude-apikey" });
  assert.equal(runTarget(start).connection, null, "the default is asked for by sending none");
  assert.equal(chooseModelConnection(start, twoWays, opus, "unknown").connection, null);
  assert.equal(choosePlace(api, twoWays, "win").connection, null, "the API key does not run at win");
  assert.equal(chooseEffort(api, twoWays, "high").connection, "claude-apikey", "another part keeps it");
  assert.equal(chooseModel(chooseModel(api, twoWays, "fallback"), twoWays, opus, null, "claude-apikey").connection, "claude-apikey",
    "a model chosen again starts from its remembered connection");
  assert.equal(initialSelection({ catalog: twoWays, rememberedConnection: () => "claude-apikey" }).connection, "claude-apikey");
  const lead = chooseAlias(api, twoWays, "lead");
  assert.equal(effectiveConnection(lead, twoWays), null, "an alias brings its own");
  assert.equal(requestFields(lead).selection.connection, undefined);
});

test("a conversation reopens on its stored connection, a new chat on the remembered one", () => {
  const remembered = () => "claude-token";
  const reopened = (connection) => initialSelection({ catalog: twoWays, rememberedConnection: remembered,
    sessionSettings: { model: opus, place: "host", connection } });
  assert.equal(reopened("claude-apikey").connection, "claude-apikey");
  assert.equal(reopened(null).connection, null, "it ran without one, so it keeps sending none");
  assert.equal(initialSelection({ catalog: twoWays, rememberedConnection: remembered, sessionSettings: { model: opus } }).connection,
    "claude-token", "a project's defaults store no connection");
  assert.equal(storedConnection({ connection: null }), null);
  assert.equal(storedConnection({}), undefined);
  assert.equal(storedConnection(null), undefined);
});

test("a run's alias name may end in the connection it asked for", () => {
  assert.deepEqual(runTargetForModel(`adhoc:${opus}/-/host@high#claude-apikey`, catalog),
    { mode: "compose", name: opus, place: "host", connection: "claude-apikey" });
  assert.deepEqual(runTargetForModel(`adhoc:${opus}/coding/host#claude-apikey`, catalog),
    { mode: "compose", name: opus, place: "host", connection: "claude-apikey" });
});
