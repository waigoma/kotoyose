import assert from "node:assert/strict";
import { test } from "node:test";
import {
  composeUsers, modelBody, modelEffortSteps, isChildMachine, machineBrowsePhrase, machineChoices, machineFolderTitle, orNull, placeBody, presetChoices, toolsetBody,
} from "./component-model.js";

const catalog = {
  effort_steps: { claude: ["low", "high"], codex: ["none", "low"], openai: [], acp: [] },
  models: [
    { model_ref: "sol", driver: "claude", efforts: ["low"] },
    { model_ref: "mixed", driver: null, efforts: ["none", "low"] },
  ],
  aliases: [
    { name: "reviewer", form: "compose", compose: { model: "sol", toolset: "dev", place: "win" } },
    { name: "writer", form: "compose", compose: { model: "sol", toolset: null, place: "home" } },
    { name: "plain", form: "flat", compose: null },
  ],
};

test("composeUsers lists the compose aliases that use an model, toolset or place, sorted", () => {
  assert.deepEqual(composeUsers(catalog, "model", "sol"), ["reviewer", "writer"]);
  assert.deepEqual(composeUsers(catalog, "toolset", "dev"), ["reviewer"]);
  assert.deepEqual(composeUsers(catalog, "place", "home"), ["writer"]);
  assert.deepEqual(composeUsers(catalog, "place", "nowhere"), []);
  assert.deepEqual(composeUsers(null, "model", "sol"), []);
});

test("modelEffortSteps uses the driver's steps, the effective list for a mixed model, and none for a new model", () => {
  assert.deepEqual(modelEffortSteps(catalog, "sol"), ["low", "high"]);
  assert.deepEqual(modelEffortSteps(catalog, "mixed"), ["none", "low"]);
  assert.deepEqual(modelEffortSteps(catalog, "new-model"), []);
  assert.deepEqual(modelEffortSteps(null, "sol"), []);
});

test("orNull trims text and maps empty text to null", () => {
  assert.equal(orNull("  x  "), "x");
  assert.equal(orNull("   "), null);
  assert.equal(orNull(undefined), null);
});

test("modelBody keeps the order of connections and efforts and nulls empty optional text", () => {
  const form = {
    provider: "claude", model: "m", label: "", description: " ", effort: "", efforts: ["high", "low"],
    context_window: null, connections: ["b", "a"],
  };
  assert.equal(modelBody({ ...form, cost: 3 }).cost, 3);
  assert.deepEqual(modelBody({ ...form, price: { input: 4, output: 20 } }).price, { input: 4, output: 20 });
  assert.deepEqual(modelBody({ ...form, cost: null, price: null }), {
    label: null, description: null, effort: null, efforts: ["high", "low"],
    context_window: null, connections: ["b", "a"],
  });
});

test("toolsetBody sends the approval preset only when one is chosen", () => {
  const form = { description: "", prompts: ["p"], mcps: [], skills: [], skills_mode: "index", delegates: [], approval: "" };
  assert.deepEqual(toolsetBody(form), {
    description: null, prompts: ["p"], mcps: [], skills: [], skills_mode: "index", delegates: [], approval: null,
  });
  assert.equal(toolsetBody({ ...form, approval: "read-only" }).approval, "read-only");
});

test("toolsetBody shapes an enabled team frame and omits an empty maximum approval", () => {
  const form = { prompts: [], mcps: [], skills: [], delegates: [] };
  const frame = { models: ["sol"], toolsets: ["dev"], places: ["home"] };
  const team = { enabled: true, ...frame, max_approval: "" };
  assert.deepEqual(toolsetBody({ ...form, team }).team, frame);
  assert.deepEqual(toolsetBody({ ...form, team: { ...team, max_approval: "read-only" } }).team,
    { ...frame, max_approval: "read-only" });
});

test("toolsetBody omits the team frame when unticked", () => {
  const form = { prompts: [], mcps: [], skills: [], delegates: [] };
  const team = { enabled: false, models: ["sol"], toolsets: ["dev"], places: ["home"], max_approval: "read-only" };
  assert.equal(Object.hasOwn(toolsetBody({ ...form, team }), "team"), false);
});

test("placeBody sends isolation for the host only", () => {
  const roots = ["/work"];
  assert.deepEqual(placeBody({ on: "host", isolation: "isolated", cwd: "/work", roots, description: "" }), {
    on: "host", isolation: "isolated", cwd: "/work", roots: ["/work"], description: null,
  });
  assert.deepEqual(placeBody({ on: "child:win", isolation: "isolated", cwd: null, roots: [], description: "Win" }), {
    on: "child:win", cwd: null, roots: [], description: "Win",
  });
});

test("machine helpers: child values, host and enrolled children as choices", () => {
  assert.equal(isChildMachine("child:win"), true);
  assert.equal(isChildMachine("host"), false);
  assert.deepEqual(machineChoices([{ name: "win" }]).map((choice) => choice.value), ["host", "child:win"]);
  assert.deepEqual(machineChoices(), [{ value: "host", label: "Host (this machine)" }]);
});

test("presetChoices lists the catalog presets, with the default first as the empty choice", () => {
  const presets = { presets: [{ id: "read-only", label: "Read only" }, { id: "edit-auto", label: "Auto edit" }], default_preset: "edit-auto" };
  assert.deepEqual(presetChoices(presets), [
    { value: "", label: "Default (edit-auto)" },
    { value: "read-only", label: "Read only" },
    { value: "edit-auto", label: "Auto edit" },
  ]);
  assert.deepEqual(presetChoices(null), [{ value: "", label: "Default (the server's default)" }]);
});

test("machineFolderTitle names the machine a place's folders are on", () => {
  assert.equal(machineFolderTitle("host"), "Folders on this machine");
  assert.equal(machineFolderTitle("child:win"), "Folders on win");
  assert.equal(machineFolderTitle(undefined), "Folders on this machine");
});

test("machineBrowsePhrase says where a folder button's folders are", () => {
  assert.equal(machineBrowsePhrase("host"), "server paths");
  assert.equal(machineBrowsePhrase(undefined), "server paths");
  assert.equal(machineBrowsePhrase("child:win"), "folders on win");
});
