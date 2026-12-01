import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
const load = (module) => import(pathToFileURL(join(process.argv[2] || join(process.cwd(), "assets/console"), "js", module)));
const { api } = await load("core/api.js");
const { el } = await load("core/dom.js");
const main = el("main");
document.body.append(main);
const button = (label, root = main) => {
  const result = root.querySelectorAll("button").find((item) => item.textContent === label);
  assert.ok(result, `Missing button: ${label}`);
  return result;
};
const flush = () => new Promise((resolve) => setImmediate(resolve));

const { renderImports } = await load("pages/imports/index.js");
const calls = [];
globalThis.fetch = async (path, init) => {
  calls.push([path, init.method, init.body && JSON.parse(init.body)]);
  return { ok: true, text: async () => "{}" };
};
await api.runImport({ source_kind: "claude", path: "/local/session.jsonl" });
await api.collectChildSessions("a/b", {});
assert.deepEqual(calls, [
  ["/admin/imports/run", "POST", { source_kind: "claude", path: "/local/session.jsonl" }],
  ["/admin/children/a%2Fb/collect", "POST", {}],
]);
api.children = async () => ({ children: [{ name: "online", connected: true }, { name: "offline", connected: false }] });
await renderImports(main);
assert.doesNotMatch(main.textContent, /offline/);
const select = main.querySelectorAll("select")[0];
assert.deepEqual(select.children.map((node) => node.value), ["claude", "codex"]);
const path = main.querySelectorAll("input")[0];
path.value = "/local/<unsafe>";
const payloads = [];
api.runImport = async (body) => { payloads.push(body); return { imported: 7 }; };
await main.querySelectorAll("form")[0].fire("submit", { preventDefault() {} });
assert.deepEqual(payloads, [{ path: "/local/<unsafe>", source_kind: "claude" }]);
assert.match(main.textContent, /Imported 7 turns from Claude Code\./);
assert.equal(main.querySelectorAll("unsafe").length, 0);
api.runImport = async () => { throw new Error("import failed"); };
await main.querySelectorAll("form")[0].fire("submit", { preventDefault() {} });
assert.match(main.textContent, /import failed/);
const collected = [];
api.collectChildSessions = async (name, body) => { collected.push([name, body]); return { imported: 2 }; };
await button("Collect").fire("click");
assert.deepEqual(collected, [["online", {}]]);
assert.match(main.textContent, /Imported 2 turns\./);
assert.match(main.textContent, /Raw response/);
console.log("Console v2 import tests passed");
