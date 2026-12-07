import assert from "node:assert/strict";
import test from "node:test";
import { installFakeDom } from "../../../../tests/support/fake-dom.mjs";

installFakeDom();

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

test("renaming the key of a hidden value asks for the value again instead of sending the mask", () => {
  const editor = kvEditor({ value: { API_KEY: MASKED_VALUE } });
  const row = rowsOf(editor)[0];
  const { key, value } = controls(row);
  const rekey = row.all("p")[1];
  assert.equal(rekey.hidden, true);
  key.value = "NEW_KEY";
  key.fire("input");
  assert.equal(rekey.hidden, false);
  assert.equal(rekey.textContent, "Re-enter the value for the renamed key.");
  assert.equal(value.attributes.placeholder, "Value", "the field no longer claims a stored value");
  assert.throws(() => editor.read(), /Re-enter the value for NEW_KEY/, "the mask is never sent under another key");
  value.value = "typed again";
  value.fire("input");
  assert.equal(rekey.hidden, true);
  assert.deepEqual(editor.read(), { NEW_KEY: "typed again" });
  key.value = "API_KEY";
  value.value = "";
  key.fire("input");
  assert.deepEqual(editor.read(), { API_KEY: MASKED_VALUE }, "back under its own key, the stored value is kept");
  assert.equal(value.attributes.placeholder, "set (hidden)");
});

const prefixed = (row) => {
  const selects = row.all("select");
  const named = (label) => selects.find((node) => node.attributes["aria-label"] === label);
  return { ...controls(row), mode: named("Value source"), secret: named("Secret"), prefix: named("Prefix") };
};

test("header rows with prefixes parse and emit `<Prefix> secret:NAME`", () => {
  const value = { Authorization: "Bearer secret:tok", "X-Key": "secret:key", Plain: "x" };
  const editor = kvEditor({ value, secretNames: ["tok", "key"], prefixes: true });
  assert.deepEqual(editor.read(), value);
  const [auth, key, plain] = rowsOf(editor).map(prefixed);
  assert.equal(auth.prefix.value, "Bearer");
  assert.equal(auth.secret.value, "tok");
  assert.equal(key.prefix.value, "");
  assert.equal(plain.mode.value, "value");
  auth.prefix.value = "Basic";
  auth.prefix.fire("change");
  key.prefix.value = "Token";
  key.prefix.fire("change");
  assert.deepEqual(editor.read(), { Authorization: "Basic secret:tok", "X-Key": "Token secret:key", Plain: "x" });
  key.prefix.value = "";
  key.prefix.fire("change");
  assert.equal(editor.read()["X-Key"], "secret:key");
});

test("switching an Authorization row to a secret reference defaults the prefix to Bearer", () => {
  const editor = kvEditor({ value: { authorization: "tok", "X-Other": "v" }, secretNames: ["tok"], prefixes: true });
  const [auth, other] = rowsOf(editor).map(prefixed);
  auth.mode.value = "secret";
  auth.mode.fire("change");
  assert.equal(auth.prefix.value, "Bearer");
  auth.secret.value = "tok";
  assert.deepEqual(editor.read(), { authorization: "Bearer secret:tok", "X-Other": "v" });
  other.mode.value = "secret";
  other.mode.fire("change");
  assert.equal(other.prefix.value, "", "other keys start without a prefix");
});

test("env editors never show the prefix and keep `Bearer secret:x` as a literal value", () => {
  const editor = kvEditor({ value: { A: "Bearer secret:x", B: "secret:y" }, secretNames: ["y"] });
  const [a, b] = rowsOf(editor).map(prefixed);
  assert.equal(a.prefix, undefined);
  assert.equal(a.mode.value, "value");
  assert.equal(b.mode.value, "secret");
  assert.deepEqual(editor.read(), { A: "Bearer secret:x", B: "secret:y" });
});

test("raw keys and password values preserve every character and reject exact duplicates", async () => {
  const value = { " KEY ": "secret:literal", KEY: "***", ["__proto__"]: "", "": "blank" };
  const editor = kvEditor({
    value,
    raw: { valueLabel: "Value", showLabel: "Show", hideLabel: "Hide", removeLabel: "Remove", duplicateError: "Duplicate" },
  });
  assert.deepEqual({ ...editor.read() }, value);
  const [key, secret] = editor.node.all("input");
  const [reveal] = editor.node.all("button");
  assert.equal(key.getAttribute("required"), "");
  assert.equal(secret.getAttribute("type"), "password");
  await reveal.fire("click");
  assert.equal(secret.getAttribute("type"), "text");
  assert.equal(reveal.textContent, "Hide");
  await reveal.fire("click");
  assert.equal(secret.getAttribute("type"), "password");
  assert.equal(secret.value, "secret:literal");
  key.value = "KEY";
  assert.throws(() => editor.read(), { message: "Duplicate" });
});

const kindButton = (row, label) => row.all("button").find((button) => button.textContent === label);
const sends = (row) => row.all("div").find((node) => node.className === "kv-sends");

test("kv value kinds read the same strings", () => {
  const value = { Authorization: "Bearer secret:GH" };
  const editor = kvEditor({ value, secretNames: ["GH"], prefixes: true, valueKinds: true });
  const [row] = rowsOf(editor);
  assert.deepEqual(editor.read(), value);
  assert.equal(kindButton(row, "Secret").getAttribute("aria-pressed"), "true");
  kindButton(row, "Text").fire("click");
  const { value: input, prefix } = prefixed(row);
  assert.equal(input.hidden, false);
  assert.equal(prefix.hidden, true);
  input.value = "abc";
  input.fire("input");
  assert.deepEqual(editor.read(), { Authorization: "abc" });

  const literal = kvEditor({ value: { Authorization: "Bearer abc" }, prefixes: true, valueKinds: true });
  assert.equal(kindButton(rowsOf(literal)[0], "Text").getAttribute("aria-pressed"), "true");
  assert.deepEqual(literal.read(), { Authorization: "Bearer abc" });
});

test("kv value kind toggling keeps the secret and dispatches input", async () => {
  const value = { Authorization: "Bearer secret:GH" };
  const editor = kvEditor({ value, secretNames: ["GH"], prefixes: true, valueKinds: true });
  const [row] = rowsOf(editor);
  const inputs = [];
  editor.node.addEventListener("input", () => inputs.push(editor.read()));
  await kindButton(row, "Text").click();
  assert.deepEqual(inputs, [{ Authorization: "" }]);
  await kindButton(row, "Secret").click();
  assert.deepEqual(inputs, [{ Authorization: "" }, value]);
  assert.deepEqual(editor.read(), value);
});

test("kv keeps masked values", () => {
  const value = { "X-Key": "***" };
  const editor = kvEditor({ value, prefixes: true, valueKinds: true });
  const [row] = rowsOf(editor);
  assert.equal(controls(row).value.getAttribute("placeholder"), "hidden — leave to keep");
  assert.deepEqual(editor.read(), value);
  assert.equal(sends(row).textContent, "Sends: X-Key: ••••••••");
});

test("kv sends preview masks a replacement for a masked value", () => {
  const editor = kvEditor({ value: { "X-Key": "***" }, prefixes: true, valueKinds: true });
  const [row] = rowsOf(editor);
  const { value } = controls(row);
  value.value = "new-key-value";
  value.fire("input");
  assert.equal(sends(row).textContent, "Sends: X-Key: ••••••••");
  assert.ok(!editor.node.textContent.includes("new-key-value"));
  assert.deepEqual(editor.read(), { "X-Key": "new-key-value" });
});

test("kv sends preview shows an empty value until a secret is picked and the pick dispatches input", async () => {
  const { body } = installFakeDom();
  const editor = kvEditor({
    value: { Authorization: "" }, secretNames: ["GH"], prefixes: true, valueKinds: true,
  });
  body.append(editor.node);
  const [row] = rowsOf(editor);
  await kindButton(row, "Secret").click();
  assert.deepEqual(editor.read(), { Authorization: "" });
  assert.equal(sends(row).textContent, "Sends: Authorization:");

  const inputs = [];
  editor.node.addEventListener("input", () => inputs.push(editor.read()));
  const picker = row.all("button").find((button) => button.className === "btn picker-button");
  await picker.click();
  const option = body.all("button").find((button) =>
    button.className.includes("search-option") && button.querySelector("span")?.textContent === "GH");
  assert.ok(option);
  await option.click();
  assert.deepEqual(editor.read(), { Authorization: "Bearer secret:GH" });
  assert.deepEqual(inputs, [{ Authorization: "Bearer secret:GH" }]);
  assert.equal(sends(row).textContent, "Sends: Authorization: Bearer ••••••••");
});

test("kv sends preview masks secrets", () => {
  const editor = kvEditor({
    value: { Authorization: "Bearer secret:GH" }, secretNames: ["GH"], prefixes: true, valueKinds: true,
  });
  const [row] = rowsOf(editor);
  const { key, prefix, value } = prefixed(row);
  assert.equal(sends(row).textContent, "Sends: Authorization: Bearer ••••••••");
  prefix.value = "Basic";
  prefix.fire("change");
  assert.equal(sends(row).textContent, "Sends: Authorization: Basic ••••••••");
  kindButton(row, "Text").fire("click");
  key.value = "X-Header";
  key.fire("input");
  value.value = "Bearer abc";
  value.fire("input");
  assert.equal(sends(row).textContent, "Sends: X-Header: Bearer abc");
});
