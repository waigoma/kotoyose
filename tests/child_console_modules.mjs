import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { posix } from "node:path";
import { test } from "node:test";

test("Child に配信する Console モジュールの import は配信表の中で解決する", () => {
  const web = readFileSync(new URL("../child-app/src/web.rs", import.meta.url), "utf8");
  const table = web.match(/^const CONSOLE_MODULES:.*= &\[([\s\S]*?)^\];/m);
  assert.ok(table, "Console モジュールの配信表");
  const rows = [...table[1].matchAll(/\(\s*"\/js\/console\/([^"]+)",\s*include_str!\("\.\.\/\.\.\/assets\/console\/js\/([^"]+)"\),?\s*\),/g)];
  assert.ok(rows.length > 0);
  assert.equal(rows.length, [...table[1].matchAll(/include_str!/g)].length);
  const paths = new Set(rows.map(([, path]) => path));

  for (const [, path, source] of rows) {
    assert.equal(path, source);
    assert.notEqual(path, "core/api.js");
    assert.notEqual(posix.basename(path), "path-picker.js");
    const js = readFileSync(new URL(`../assets/console/js/${source}`, import.meta.url), "utf8");
    const imports = js.matchAll(/(?:^\s*(?:import\s+(?:[^;"']*?\s+from\s+)?|export\s+(?:\{[^}]*\}|\*[^;"']*)\s+from\s+)|\bimport\s*\(\s*)["']([^"']+)["']/gm);
    for (const [, specifier] of imports) {
      assert.match(specifier, /^\.\.?\//, `${path} → ${specifier}`);
      assert.ok(paths.has(posix.join(posix.dirname(path), specifier)), `${path} → ${specifier}`);
    }
  }
});
