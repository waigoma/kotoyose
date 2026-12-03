import assert from "node:assert/strict";
import { test } from "node:test";
import { modelEffortMemory } from "./model-efforts.js";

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
