import assert from "node:assert/strict";
import { test } from "node:test";
import { installFakeDom } from "../../../../tests/support/fake-dom.mjs";
import { autoChip, isWakeTurn } from "./badge.js";

test("isWakeTurn reads turn_origin", () => {
  assert.equal(isWakeTurn({ metadata: { turn_origin: "wake" } }), true);
  assert.equal(isWakeTurn({ turn_origin: "wake" }), true);
  assert.equal(isWakeTurn({ metadata: { turn_origin: "delegated" } }), false);
  assert.equal(isWakeTurn({ metadata: { turn_origin: null } }), false);
  assert.equal(isWakeTurn({ metadata: {} }), false);
  assert.equal(isWakeTurn(null), false);
});

test("autoChip renders Auto badge with optional title", () => {
  installFakeDom();
  const chip = autoChip("Started automatically");
  assert.equal(chip.textContent, "Auto");
  assert.ok(chip.className.includes("chip-auto"));
  assert.equal(chip.getAttribute("title"), "Started automatically");
});
