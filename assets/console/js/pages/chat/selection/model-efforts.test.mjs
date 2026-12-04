import assert from "node:assert/strict";
import { test } from "node:test";
import { modelConnectionMemory, modelEffortMemory } from "./model-efforts.js";

const KEY = "kotoyose.chat.modelEfforts";
const storage = (initial) => {
  const values = new Map(initial === undefined ? [] : [[KEY, initial]]);
  return { values, getItem: (name) => values.get(name) ?? null, setItem: (name, value) => values.set(name, value) };
};

test("efforts are stored per model ref and Default removes the entry", () => {
  const store = storage();
  const memory = modelEffortMemory(store);
  memory.remember("claude/opus", "high");
  memory.remember("codex/sol", "low");
  memory.remember("codex/sol", null);
  assert.deepEqual(JSON.parse(store.values.get(KEY)), { "claude/opus": "high" });
  assert.equal(modelEffortMemory(store).get("claude/opus"), "high");
  assert.equal(modelEffortMemory(store).get("codex/sol"), null);
});

test("unreadable or foreign stored values read as nothing remembered", () => {
  for (const raw of ["not json", "[1]", "null", JSON.stringify({ "claude/opus": 3 })]) {
    assert.equal(modelEffortMemory(storage(raw)).get("claude/opus"), null, raw);
  }
});

test("without usable storage the memory lasts for the page", () => {
  const memory = modelEffortMemory({ getItem: () => null, setItem: () => { throw new Error("quota"); } });
  memory.remember("claude/opus", "high");
  assert.equal(memory.get("claude/opus"), "high");
  const none = modelEffortMemory(null);
  none.remember("claude/opus", "low");
  assert.equal(none.get("claude/opus"), "low");
});

test("each change starts from what another tab stored, and the oldest entries go past 50", () => {
  const store = storage(JSON.stringify({ "claude/opus": "high" }));
  const memory = modelEffortMemory(store);
  store.values.set(KEY, JSON.stringify({ "claude/opus": "high", "codex/sol": "low" }));
  memory.remember("claude/haiku", "max");
  assert.deepEqual(JSON.parse(store.values.get(KEY)), { "claude/opus": "high", "codex/sol": "low", "claude/haiku": "max" });
  for (let i = 0; i < 60; i += 1) memory.remember(`m/${i}`, "low");
  const kept = Object.keys(JSON.parse(store.values.get(KEY)));
  assert.equal(kept.length, 50);
  assert.equal(kept[0], "m/10");
  assert.equal(kept.at(-1), "m/59");
});

test("prune forgets models the catalog no longer lists", () => {
  const store = storage(JSON.stringify({ "claude/opus": "high", "old/model": "low" }));
  const memory = modelEffortMemory(store);
  memory.prune(["claude/opus", "codex/sol"]);
  assert.deepEqual(JSON.parse(store.values.get(KEY)), { "claude/opus": "high" });
  assert.equal(memory.get("old/model"), null);
});

test("connections are remembered per model under their own key, apart from efforts", () => {
  const store = storage();
  const connections = modelConnectionMemory(store);
  modelEffortMemory(store).remember("claude/opus", "high");
  connections.remember("claude/opus", "claude-apikey");
  assert.deepEqual(JSON.parse(store.values.get("kotoyose.chat.modelConnections")), { "claude/opus": "claude-apikey" });
  assert.deepEqual(JSON.parse(store.values.get(KEY)), { "claude/opus": "high" });
  connections.prune(["codex/sol"]);
  assert.equal(modelConnectionMemory(store).get("claude/opus"), null);
  assert.equal(modelEffortMemory(store).get("claude/opus"), "high");
});
