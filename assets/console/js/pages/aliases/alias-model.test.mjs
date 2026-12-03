// Alias forms: which form a saved alias opens in, and the bodies Flat and Compose save. DOM-free.
import assert from "node:assert/strict";
import { test } from "node:test";
import { aliasComposePrefill, aliasFormOf, composeAliasBody, composeRef, flatAliasBody } from "./alias-model.js";

test("aliasFormOf: an alias with a compose reference opens in Compose mode, any other alias in Flat", () => {
  assert.equal(aliasFormOf({ compose: { model: "claude/sol", place: "home" } }), "compose");
  assert.equal(aliasFormOf({ connection: "claude-cli", model: "m" }), "flat");
  assert.equal(aliasFormOf({}), "flat");
});

test("composeRef keeps model and place, and leaves out an empty toolset or approval", () => {
  assert.deepEqual(composeRef({ model: "claude/sol", place: "home", toolset: "dev", approval: "read-only" }),
    { model: "claude/sol", place: "home", toolset: "dev", approval: "read-only" });
  assert.deepEqual(composeRef({ model: "claude/sol", place: "home", toolset: null, approval: "" }), { model: "claude/sol", place: "home" });
});

test("composeAliasBody saves only the compose reference and the shared fields", () => {
  assert.deepEqual(composeAliasBody({
    model: "claude/sol", place: "home", toolset: "", approval: null, description: "Reviewer", timeout_seconds: 45,
    fixed_conversation_key: null, connection: "ignored",
  }), {
    compose: { model: "claude/sol", place: "home" },
    description: "Reviewer",
    timeout_seconds: 45,
    fixed_conversation_key: null,
  });
});

test("flatAliasBody drops a key whose control reports no value, so the saved alias keeps its old meaning", () => {
  assert.deepEqual(flatAliasBody([["model", "m"], ["approval_preset", undefined], ["bare", false]]), { model: "m", bare: false });
});

test("alias compose prefill preserves effort", () => {
  const query = (value) => new URLSearchParams({ compose: value });
  assert.equal(aliasComposePrefill(query("{")), null);
  assert.equal(aliasComposePrefill(query('{"model":"claude/sol","place":7}')), null);
  assert.equal(aliasComposePrefill(query('{"model":"claude/sol","place":"home","approval":[]}')), null);
  assert.deepEqual(aliasComposePrefill(query('{"model":"claude/sol","place":"home","toolset":null,"effort":"high"}')),
    { model: "claude/sol", place: "home", effort: "high" });
});
