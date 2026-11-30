import assert from "node:assert/strict";
import test from "node:test";

// Just enough DOM for el(): elements with children, attributes, listeners, and a text value.
class FakeNode {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.attributes = {};
    this.listeners = {};
    this.value = "";
    this.hidden = false;
    this.text = "";
  }
  get textContent() { return this.text + this.children.map((child) => child.textContent).join(""); }
  set textContent(text) { this.text = text; this.children = []; }
  append(...nodes) { for (const node of nodes) { node.parent = this; this.children.push(node); } }
  remove() { if (this.parent) this.parent.children = this.parent.children.filter((child) => child !== this); }
  setAttribute(name, value) {
    this.attributes[name] = value;
    if (name === "value") this.value = value;
    if (name === "hidden") this.hidden = true;
  }
  addEventListener(name, callback) { (this.listeners[name] ??= []).push(callback); }
  dispatchEvent(event) { for (const callback of this.listeners[event.type] || []) callback(event); return true; }
  fire(name) { this.dispatchEvent({ type: name }); }
  all(tag) { return this.children.flatMap((child) => [...(child.tag === tag ? [child] : []), ...child.all(tag)]); }
}
globalThis.Node = FakeNode;
globalThis.document = {
  createElement: (tag) => new FakeNode(tag),
  createTextNode: (text) => Object.assign(new FakeNode("#text"), { text: String(text) }),
};

const { kvEditor, MASKED_VALUE } = await import("./kv-editor.js");

const rowsOf = (editor) => editor.node.all("div").filter((node) => node.className === "kv-row kv-row--secret");
const controls = (row) => {
  const [key, value] = row.all("input");
  const [mode, secret] = row.all("select");
  return { key, value, mode, secret, remove: row.all("button")[0], hint: row.all("p")[0] };
};

test("direct values, secret references, and masked values round-trip unchanged", () => {
  const value = { URL_HINT: "plain", Authorization: "secret:mcp-auth", API_KEY: MASKED_VALUE };
  const editor = kvEditor({ value, secretNames: ["mcp-auth", "other"] });
  assert.deepEqual(editor.read(), value);
  const [plain, reference, masked] = rowsOf(editor).map(controls);
  assert.equal(plain.mode.value, "value");
  assert.equal(reference.mode.value, "secret");
  assert.equal(reference.secret.value, "mcp-auth");
  assert.equal(reference.value.hidden, true);
  assert.equal(masked.value.value, "", "the mask is never shown as a literal value");
  assert.equal(masked.value.attributes.placeholder, "set (hidden)");
});

test("switching a row to a secret reference and typing over a masked value", () => {
  const editor = kvEditor({ value: { TOKEN: "inline", API_KEY: MASKED_VALUE }, secretNames: ["token"] });
  const [token, apiKey] = rowsOf(editor).map(controls);
  token.mode.value = "secret";
  token.mode.fire("change");
  assert.equal(token.value.hidden, true);
  assert.equal(token.secret.hidden, false);
  token.secret.value = "token";
  apiKey.value.value = "replaced";
  assert.deepEqual(editor.read(), { TOKEN: "secret:token", API_KEY: "replaced" });
});

test("rows can be added and removed; blank keys are skipped and duplicates are rejected", () => {
  const editor = kvEditor({ value: { A: "1" } });
  const add = editor.node.all("button").find((button) => button.textContent === "Add");
  add.fire("click");
  add.fire("click");
  const [, second, third] = rowsOf(editor).map(controls);
  second.key.value = "B";
  second.value.value = "2";
  assert.deepEqual(editor.read(), { A: "1", B: "2" }, "the untouched third row has no key");
  third.key.value = "A";
  assert.throws(() => editor.read(), /Duplicate key: A/);
  third.remove.fire("click");
  assert.deepEqual(editor.read(), { A: "1", B: "2" });
});

test("a reference to a secret that no longer exists stays selectable and is labelled", () => {
  const editor = kvEditor({ value: { TOKEN: "secret:gone" }, secretNames: [] });
  const { secret } = controls(rowsOf(editor)[0]);
  assert.equal(secret.value, "gone");
  assert.ok(secret.textContent.includes("gone (missing)"));
  assert.deepEqual(editor.read(), { TOKEN: "secret:gone" });
});

test("credential-looking keys with a direct value show the Secrets hint", () => {
  const editor = kvEditor({ value: { Authorization: "Bearer x", Accept: "json" }, secretKeyHint: /authorization|token/i });
  const [auth, accept] = rowsOf(editor).map(controls);
  assert.equal(auth.hint.hidden, false);
  assert.equal(accept.hint.hidden, true);
});
