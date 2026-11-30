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
