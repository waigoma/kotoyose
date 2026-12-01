// console.css is only an ordered list of @import lines. The child app cannot follow @import (it serves one
// inlined stylesheet), so child-app/src/web.rs must concatenate the same files in the same order.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

const entry = readFileSync(new URL("../assets/console/console.css", import.meta.url), "utf8");
const imports = [...entry.matchAll(/^@import url\("([^"]+)"\);$/gm)].map((match) => match[1]);

test("console.css holds only @import lines for existing stylesheets", () => {
  assert.ok(imports.length > 0);
  const rules = entry.replace(/\/\*[\s\S]*?\*\//g, "").split("\n").map((line) => line.trim()).filter(Boolean);
  assert.equal(rules.length, imports.length, "console.css must not contain rules of its own");
  assert.deepEqual(imports.slice(0, 3), ["css/tokens.css", "css/base.css", "css/components.css"]);
  for (const path of imports) {
    assert.ok(existsSync(new URL(`../assets/console/${path}`, import.meta.url)), path);
    const css = readFileSync(new URL(`../assets/console/${path}`, import.meta.url), "utf8");
    assert.doesNotMatch(css, /@import/, `${path} must not import further files`);
  }
});

test("child app inlines the console stylesheets in import order", () => {
  const web = readFileSync(new URL("../child-app/src/web.rs", import.meta.url), "utf8");
  const included = [...web.matchAll(/include_str!\("\.\.\/\.\.\/assets\/console\/([^"]+\.css)"\)/g)].map((match) => match[1]);
  assert.deepEqual(included, imports);
});
