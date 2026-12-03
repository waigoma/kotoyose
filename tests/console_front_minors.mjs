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
