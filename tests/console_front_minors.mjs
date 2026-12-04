import assert from "node:assert/strict";
import { test } from "node:test";
import { readFile } from "node:fs/promises";
import { installFakeDom } from "./support/fake-dom.mjs";
import * as picker from "../assets/console/js/components/path-picker.js";
import * as entityPage from "../assets/console/js/components/entity-page.js";

test("place path picker requires a selection callback at construction", () => {
  installFakeDom();
  assert.throws(() => picker.placePathPicker({}), /onChoose.*function/);
});

test("capture listeners can be removed independently of bubble listeners", async () => {
  const { body, document } = installFakeDom();
  for (const target of [body, document]) {
    let calls = 0;
    const listener = () => { calls++; };
    target.addEventListener("click", listener, true);
    target.addEventListener("click", listener);
    await target.fire("click");
    assert.equal(calls, 2);
    target.removeEventListener("click", listener, true);
    await target.fire("click");
    assert.equal(calls, 3);
  }
});

test("tag view state exposes a reset for test isolation", () => {
  entityPage.resetTagViews();
});

test("tag chip backgrounds distinguish pressed and unpressed states", async () => {
  const css = await readFile(new URL("../assets/console/css/components.css", import.meta.url), "utf8");
  const background = (rule) => rule?.match(/background:\s*([^;]+);/)?.[1];
  const base = background(css.match(/\.chip-toggle\s*\{[^}]+}/)?.[0])
    ?? background(css.match(/\.chip\s*\{[^}]+}/)?.[0]);
  const pressed = background(css.match(/\.chip-toggle\[aria-pressed="true"\]\s*\{[^}]+}/)?.[0]);
  assert.ok(base && pressed);
  assert.notEqual(base, pressed);
});

test("combo choices distinguish combos and chat capitalizes XHigh", async () => {
  const { modelChoices } = await import("../assets/console/js/components/model-label.js");
  const { chipLabels } = await import("../assets/console/js/pages/chat/selection/selection-model.js");
  const catalog = { models: [{ model_ref: "claude/opus", label: "Opus 5.5" }], combos: [{ name: "Fallback" }] };
  assert.deepEqual(modelChoices(catalog).map(({ label }) => label), ["Opus 5.5", "Fallback (combo)"]);
  assert.equal(chipLabels({ model: "claude/opus", effort: "xhigh" }, catalog).model, "Opus 5.5 XHigh");
});

test("model labels drop an 8-digit release date from the id", async () => {
  const { modelLabel } = await import("../assets/console/js/components/model-label.js");
  assert.equal(modelLabel({ model_ref: "claude/claude-opus-4-5-20251101" }), "Opus 4.5");
  assert.equal(modelLabel({ model_ref: "claude/claude-haiku-4-5-20251001", model: "claude-haiku-4-5-20251001" }), "Haiku 4.5");
  assert.equal(modelLabel({ model_ref: "claude/claude-haiku-4-5-20251001", label: "claude-haiku-4-5-20251001" }), "Haiku 4.5",
    "the server's label for a dated id is the id itself");
  assert.equal(modelLabel({ model_ref: "codex/sol", label: "sol" }), "sol");
  assert.equal(modelLabel({ model_ref: "claude/claude-sonnet-4-20250514" }), "Sonnet 4");
  assert.equal(modelLabel({ model_ref: "claude/claude-opus-5-5", label: "Opus 5.5" }), "Opus 5.5");
  assert.equal(modelLabel({ model_ref: "codex/gpt-9-20260101-mini" }), "codex/gpt-9-mini", "other ids lose the date too");
  assert.equal(modelLabel({ model_ref: "codex/gpt-9", model: "gpt-9" }), "gpt-9");
});

test("combo summaries include efforts and candidate editors are numbered in order", async () => {
  installFakeDom();
  const { api } = await import("../assets/console/js/core/api.js");
  const { candidatesField, renderCombos } = await import("../assets/console/js/pages/combos/index.js");
  const candidates = [{ model: "claude/opus", effort: "high" }, { model: "claude/sonnet", effort: "medium" }];
  const catalog = { models: [
    { model_ref: "claude/opus", label: "Opus 5.5", efforts: ["high"] },
    { model_ref: "claude/sonnet", label: "Sonnet 5.5", efforts: ["medium"] },
  ] };
  api.componentsCatalog = async () => catalog;
  api.poolState = async () => ({});
  globalThis.location = { hash: "#/combos" };
  const main = document.createElement("main");
  document.body.append(main);
  await renderCombos(main, { config: { pools: { fallback: { candidates, cooldown_seconds: 600 } } }, rest: [] });
  assert.match(main.textContent, /10m cooldown/, "the cooldown says what it is");
  assert.doesNotMatch(main.textContent, /Cooldown state/, "no card while nothing is cooling down");
  assert.match(main.textContent, /Opus 5.5 High→Sonnet 5.5 Medium/, "the chain reads in order, the arrow muted between steps");
  const chain = main.all("span").find((node) => node.className === "combo-chain");
  assert.equal(chain.getAttribute("aria-label"), "Opus 5.5 High then Sonnet 5.5 Medium");
  const editor = candidatesField(candidates, catalog);
  assert.deepEqual(editor.node.all("h3").map((heading) => heading.textContent), ["Candidate 1", "Candidate 2"]);
  assert.equal(editor.node.all("div").filter((node) => node.className.split(" ").includes("combo-candidate")).length, 2);
});

test("dashboard cooldown without a connection has no leading separator", async () => {
  const { attentionItems } = await import("../assets/console/js/pages/dashboard/index.js");
  const state = { pools: { "claude/opus": { cooldown_until: "2099-01-01T00:00:00Z" } } };
  assert.equal(attentionItems({}, state)[0].title, "claude/opus cooling down");
});

test("alias chip and combo separators have styles outside viewport-specific rules", async () => {
  const chatCss = await readFile(new URL("../assets/console/css/pages/chat.css", import.meta.url), "utf8");
  const componentsCss = await readFile(new URL("../assets/console/css/components.css", import.meta.url), "utf8");
  const aliasRule = chatCss.match(/^\.chat-alias-tag\s*\{[^}]+}/m)?.[0] ?? "";
  assert.match(aliasRule, /border: 1px solid/);
  assert.match(aliasRule, /border-radius:/);
  assert.match(aliasRule, /font-family: var\(--font-ui\)/);
  assert.match(componentsCss, /^\.combo-candidate \+ \.combo-candidate\s*\{\s*border-top: 1px solid/m);
});
