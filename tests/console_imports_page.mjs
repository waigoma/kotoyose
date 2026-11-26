import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { join } from "node:path";

class Element {
  constructor(tag) {
    this.tag = tag;
    this.attributes = {};
    this.children = [];
    this.listeners = {};
    this.text = "";
    this.value = "";
    this.hidden = false;
    this.disabled = false;
    this.classList = { add() {} };
  }

  get parentNode() { return this.parent; }
  get isConnected() { return this === document.body || Boolean(this.parent?.isConnected); }
  get textContent() { return this.text + this.children.map((child) => child.textContent).join(""); }
  set textContent(text) { this.text = text; this.replaceChildren(); }

  append(...children) {
    for (const child of children) child.parent = this;
    this.children.push(...children);
  }

  replaceChildren(...children) {
    for (const child of this.children) child.parent = null;
    this.children = [];
    this.append(...children);
  }

  remove() {
    if (!this.parent) return;
    this.parent.children = this.parent.children.filter((child) => child !== this);
    this.parent = null;
  }

  setAttribute(name, value) {
    this.attributes[name] = value;
    if (name === "value") this.value = value;
    if (name === "checked" || name === "hidden" || name === "disabled") this[name] = true;
  }

  getAttribute(name) { return this.attributes[name] ?? null; }
  focus() { document.activeElement = this; }
  addEventListener(name, callback) { (this.listeners[name] ??= []).push(callback); }
  dispatchEvent(event) { return this.fire(event.type, event); }

  async fire(name, event = {}) {
    await Promise.all((this.listeners[name] || []).map((callback) => callback(event)));
    if (event.bubbles) await this.parent?.fire(name, event);
  }

  querySelectorAll(tag) {
    return this.children.flatMap((child) => [
      ...(child.tag === tag ? [child] : []), ...child.querySelectorAll(tag),
    ]);
  }
}

globalThis.Node = Element;
globalThis.document = {
  body: new Element("body"),
  createElement: (tag) => new Element(tag),
  createElementNS: (_ns, tag) => new Element(tag),
  createTextNode: (text) => Object.assign(new Element("#text"), { text }),
  addEventListener() {},
  removeEventListener() {},
  querySelector: () => null,
};
globalThis.window = {};
const load = (module) => import(pathToFileURL(join(process.argv[2], "js", module)));
const { api } = await load("api.js");
const { el } = await load("dom.js");
const main = el("main");
document.body.append(main);
const button = (label, root = main) => {
  const result = root.querySelectorAll("button").find((item) => item.textContent === label);
  assert.ok(result, `Missing button: ${label}`);
  return result;
};
const flush = () => new Promise((resolve) => setImmediate(resolve));

const { renderImports } = await load("pages/imports.js");
const calls = [];
globalThis.fetch = async (path, init) => {
  calls.push([path, init.method, init.body && JSON.parse(init.body)]);
  return { ok: true, text: async () => "{}" };
};
await api.importSources();
await api.runImport({ source_kind: "all", dry_run: true });
await api.importRuns();
await api.importRuns("5");
assert.deepEqual(calls, [
  ["/admin/imports/sources", "GET", undefined],
  ["/admin/imports/run", "POST", { source_kind: "all", dry_run: true }],
  ["/admin/imports/runs?limit=20", "GET", undefined],
  ["/admin/imports/runs?limit=5", "GET", undefined],
]);
const run = {
  source_kind: "claude", dry_run: true, started_at: "2026-11-26T15:00:00Z",
  completed_at: "2026-11-26T15:00:02Z", files_scanned: 5, sessions_detected: 3,
  turns_extracted: 12, turns_imported: 10, turns_skipped_duplicate: 2,
  redactions_count: 1, truncations_count: 4, errors: [],
};
let sourceLoads = 0;
let runLoads = 0;
api.importSources = async () => {
  sourceLoads++;
  return { sources: [
    { source_kind: "claude", default_path: "/local/<unsafe>", exists: true, file_count: 335, imported_turns: 42, last_imported_at: run.started_at },
    { source_kind: "extra", default_path: "/missing", exists: false, file_count: 0, imported_turns: 0 },
  ] };
};
api.importRuns = async (limit) => {
  assert.equal(limit, 20);
  runLoads++;
  return { runs: [run, { ...run, dry_run: false, errors: ["bad file"] }] };
};
await renderImports(main, {});
const tables = main.querySelectorAll("table");
assert.equal(tables.length, 2);
for (const text of ["claude", "/local/<unsafe>", "available", "not found", "335", "42"]) assert.ok(tables[0].textContent.includes(text), text);
for (const text of ["dry-run", "import", "10 / 2", "Completed", "Errors (1)"]) assert.ok(tables[1].textContent.includes(text), text);
assert.equal(main.querySelectorAll("unsafe").length, 0);
const input = (name) => [...main.querySelectorAll("input"), ...main.querySelectorAll("select")].find((node) => node.getAttribute("name") === name);
assert.deepEqual(input("source_kind").children.map((node) => node.value), ["all", "claude", "codex", "antigravity", "cursor", "grok", "extra"]);
assert.equal(input("dry_run").checked, true);
const form = main.querySelectorAll("form")[0];
const submit = button("Dry Run");
let complete;
const payloads = [];
api.runImport = (body) => {
  payloads.push(body);
  return new Promise((resolve) => { complete = resolve; });
};
input("source_kind").value = "extra";
input("since").value = "2026-01-01";
input("origin_hint").value = "personal";
const event = { preventDefault() {} };
const pending = form.fire("submit", event);
assert.equal(submit.disabled, true);
await form.fire("submit", event);
assert.equal(payloads.length, 1);
assert.deepEqual(payloads[0], { source_kind: "extra", dry_run: true, since: "2026-01-01", origin_hint: "personal" });
complete(run);
await pending;
assert.equal(submit.disabled, false);
assert.equal(sourceLoads, 2);
assert.equal(runLoads, 2);
const result = () => main.querySelectorAll("section").find((node) => node.getAttribute("aria-label") === "Import result");
for (const text of ["Sessions detected3", "Turns extracted12", "Would import10", "Duplicates skipped2", "Redactions1", "Truncations4"]) assert.ok(result().textContent.includes(text), text);
input("dry_run").checked = false;
await input("dry_run").fire("change");
assert.equal(submit.textContent, "Run Import");
input("source_kind").value = "codex";
input("origin_hint").value = "work";
api.runImport = async (body) => {
  payloads.push(body);
  return { ...run, dry_run: false, errors: ["<bad file>"] };
};
await form.fire("submit", event);
assert.deepEqual(payloads[1], { source_kind: "codex", dry_run: false, since: "2026-01-01", origin_hint: "work" });
assert.ok(result().textContent.includes("Imported10"));
assert.ok(result().textContent.includes("<bad file>"));
assert.equal(main.querySelectorAll("bad").length, 0);
assert.equal(sourceLoads, 3);
assert.equal(runLoads, 3);
input("since").value = " ";
input("origin_hint").value = "";
await form.fire("submit", event);
assert.deepEqual(payloads[2], { source_kind: "codex", dry_run: false });
const beforeError = [sourceLoads, runLoads];
api.runImport = async () => { throw new Error("permission denied"); };
await form.fire("submit", event);
assert.match(main.textContent, /Could not run import: permission denied/);
assert.equal(result(), undefined);
assert.equal(submit.disabled, false);
assert.deepEqual([sourceLoads, runLoads], beforeError);
await button("Refresh").fire("click");
assert.deepEqual([sourceLoads, runLoads], beforeError.map((n) => n + 1));
main.replaceChildren();
api.importSources = async () => ({ sources: [] });
api.importRuns = async () => ({ runs: [] });
await renderImports(main, {});
assert.match(main.textContent, /No local sources found/);
assert.match(main.textContent, /No import runs yet/);
main.replaceChildren();
api.importSources = async () => { throw new Error("sources offline"); };
api.importRuns = async () => { throw new Error("runs offline"); };
await renderImports(main, {});
assert.match(main.textContent, /Could not load sources: sources offline/);
assert.match(main.textContent, /Could not load recent runs: runs offline/);
assert.equal(button("Refresh").disabled, false);
console.log("Console imports page tests passed");
