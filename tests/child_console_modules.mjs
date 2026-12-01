import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join, posix, relative, sep } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const webSource = new URL("../child-app/src/", import.meta.url);
const web = readFileSync(new URL("web.rs", webSource), "utf8");

function moduleTable(name) {
  const table = web.match(new RegExp(`^const ${name}:.*= &\\[([\\s\\S]*?)^\\];`, "m"));
  assert.ok(table, name);
  const rows = [...table[1].matchAll(/\(\s*"([^"]+)",\s*include_str!\("([^"]+)"\),?\s*\),/g)];
  assert.ok(rows.length > 0, name);
  assert.equal(rows.length, [...table[1].matchAll(/include_str!/g)].length, name);
  return new Map(rows.map(([, path, source]) => [path, source]));
}

function imports(source) {
  const js = readFileSync(new URL(source, webSource), "utf8");
  return Array.from(js.matchAll(/(?:^\s*(?:import\s+(?:[^;"']*?\s+from\s+)?|export\s+(?:\{[^}]*\}|\*[^;"']*)\s+from\s+)|\bimport\s*\(\s*)["']([^"']+)["']/gm),
    ([, specifier]) => specifier);
}

test("Child に配信する Console モジュールの import は配信表の中で解決する", () => {
  const consoleModules = moduleTable("CONSOLE_MODULES");
  for (const [path, source] of consoleModules) {
    assert.match(path, /^\/js\/console\//);
    assert.equal(source, `../../assets/console/js/${path.slice("/js/console/".length)}`);
    assert.notEqual(path, "/js/console/core/api.js");
    assert.notEqual(posix.basename(path), "path-picker.js");
    for (const specifier of imports(source)) {
      assert.match(specifier, /^\.\.?\//, `${path} → ${specifier}`);
      assert.ok(consoleModules.has(posix.join(posix.dirname(path), specifier)), `${path} → ${specifier}`);
    }
  }
});

test("Child の全 JS モジュールと相対 import は配信先に登録されている", () => {
  const childModules = moduleTable("CHILD_MODULES");
  const consoleModules = moduleTable("CONSOLE_MODULES");
  const jsRoot = fileURLToPath(new URL("web/js/", webSource));
  const entries = readdirSync(jsRoot, { recursive: true, withFileTypes: true });
  for (const entry of entries.filter((entry) => entry.isFile() && entry.name.endsWith(".js"))) {
    const file = relative(jsRoot, join(entry.parentPath, entry.name)).split(sep).join("/");
    assert.equal(childModules.get(`/js/${file}`), `web/js/${file}`, `CHILD_MODULES: /js/${file}`);
  }

  const providers = web.match(/\.route\(\s*"(\/providers\.js)",\s*get\(async \|\| \{[^}]*include_str!\("([^"]+)"\)/);
  assert.ok(providers, "/providers.js");
  const [, providersPath, providersSource] = providers;
  assert.equal(providersSource, "web/providers.js");

  for (const [path, source] of [...childModules, [providersPath, providersSource]]) {
    for (const specifier of imports(source)) {
      if (!/^\.\.?\//.test(specifier)) continue;
      const target = new URL(specifier, `http://child.test${path}`).pathname;
      const registered = target.startsWith("/js/console/")
        ? consoleModules.has(target)
        : childModules.has(target) || target === providersPath;
      assert.ok(registered, `${path} → ${specifier} (${target})`);
    }
  }
});
