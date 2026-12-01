// Shared components: card count / id, stat cards, form helpers (select labels, secret input, check groups, sections,
// segmented control), the path list editor, the list filter, clickable table rows, and confirmButton callbacks.
import assert from "node:assert/strict";
import test from "node:test";

class FakeNode {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.attributes = {};
    this.listeners = {};
    this.value = "";
    this.hidden = false;
    this.disabled = false;
    this.text = "";
    const classes = new Set();
    this.classList = { add: (name) => classes.add(name), contains: (name) => classes.has(name) };
  }
  get textContent() { return this.text + this.children.map((child) => child.textContent).join(""); }
  set textContent(text) { this.text = text ?? ""; this.children = []; }
  append(...nodes) {
    for (const node of nodes) {
      const child = node instanceof FakeNode ? node : Object.assign(new FakeNode("#text"), { text: String(node) });
      child.parent = this;
      this.children.push(child);
    }
  }
  replaceChildren(...nodes) { this.children = []; this.append(...nodes); }
  remove() { if (this.parent) this.parent.children = this.parent.children.filter((child) => child !== this); this.parent = null; }
  setAttribute(name, value) {
    this.attributes[name] = value;
    if (name === "value") this.value = value;
    if (name === "checked" || name === "hidden" || name === "disabled") this[name] = true;
  }
  getAttribute(name) { return this.attributes[name] ?? null; }
  addEventListener(name, callback) { (this.listeners[name] ??= []).push(callback); }
  dispatchEvent(event) { return this.fire(event.type, event); }
  async fire(name, event = {}) {
    await Promise.all((this.listeners[name] || []).map((callback) => callback(event)));
    if (event.bubbles) await this.parent?.fire(name, event);
  }
  closest(selector) {
    const tags = selector.split(",").map((part) => part.trim());
    for (let node = this; node; node = node.parent) if (tags.includes(node.tag)) return node;
    return null;
  }
  focus() {}
  all(tag) { return this.children.flatMap((child) => [...(child.tag === tag ? [child] : []), ...child.all(tag)]); }
}
globalThis.Node = FakeNode;
globalThis.document = {
  createElement: (tag) => new FakeNode(tag),
  createTextNode: (text) => Object.assign(new FakeNode("#text"), { text: String(text) }),
};
globalThis.location = { hash: "" };
let selectedText = "";
globalThis.window = { getSelection: () => selectedText };

const { encodeSegment, encodePath } = await import("../core/api.js");
const { card, statCard, statGrid } = await import("./card.js");
const { confirmButton } = await import("./confirm.js");
const { checkGroup, checkRow, checkbox, formSection, secretInput, segmentedControl, selectInput } = await import("./form.js");
const { dataTable, listFilter } = await import("./list.js");
const { pathListEditor } = await import("./path-list-editor.js");

const byClass = (root, className) => [root, ...root.all("div"), ...root.all("span"), ...root.all("section")]
  .filter((node) => (node.className || "").split(" ").includes(className));

test("encodeSegment escapes one segment; encodePath keeps the separators", () => {
  assert.equal(encodeSegment("a/b c#d"), "a%2Fb%20c%23d");
  assert.equal(encodePath("refs/a b.md"), "refs/a%20b.md");
});

test("card: id and a count that updates in place", () => {
  const node = card({ title: "Conversations", count: 3, id: "list" });
  assert.equal(node.attributes.id, "list");
  const [count] = byClass(node, "card-count");
  assert.equal(count.textContent, "3");
  node.setCount("10 / 12");
  assert.equal(count.textContent, "10 / 12");
  assert.equal(count.hidden, false);
  node.setCount(null);
  assert.equal(count.hidden, true);

  const empty = card({ title: "Later" });
  assert.equal(byClass(empty, "card-count")[0].hidden, true, "a card without a count hides the slot until setCount");
  empty.setCount(0);
  assert.equal(byClass(empty, "card-count")[0].textContent, "0");
});

test("statCard / statGrid", () => {
  const grid = statGrid([statCard({ label: "Requests", value: "12", sub: "7d: 40" }), statCard({ label: "Errors", value: "0" })]);
  assert.equal(grid.className, "stat-grid");
  assert.equal(grid.children.length, 2);
  assert.match(grid.children[0].className, /stat-card/);
  assert.equal(grid.children[0].textContent, "Requests127d: 40");
  assert.equal(byClass(grid.children[1], "stat-sub").length, 0, "no sub line without `sub`");
});

test("selectInput takes labelled options and keeps an unknown current value", () => {
  const select = selectInput("full", [{ value: "read", label: "Read only" }, "write"], { "aria-label": "Surface" });
  assert.deepEqual(select.children.map((option) => [option.attributes.value, option.textContent]),
    [["full", "full"], ["read", "Read only"], ["write", "write"]]);
  assert.equal(select.value, "full");
  assert.equal(selectInput(null, [{ value: "a", label: "A" }]).value, "a");
});

test("secretInput never carries a value attribute", () => {
  const input = secretInput({ "aria-label": "Token", value: undefined });
  assert.equal(input.attributes.type, "password");
  assert.equal(input.attributes.autocomplete, "new-password");
  assert.equal("value" in input.attributes, false);
});

test("checkGroup lists options, keeps selected extras, and reads in order", () => {
  const group = checkGroup({ options: ["a", { value: "b", label: "Bee", detail: "second" }], value: ["b", "gone"] });
  assert.deepEqual([...group.boxes.keys()], ["a", "b", "gone"]);
  assert.match(group.node.textContent, /Beesecond/);
  assert.deepEqual(group.read(), ["b", "gone"]);
  group.boxes.get("a").checked = true;
  group.boxes.get("gone").checked = false;
  assert.deepEqual(group.read(), ["a", "b"]);
  const row = checkRow(checkbox(true), "All", "detail");
  assert.equal(row.className, "check-row");
});

test("formSection: heading, description, actions and fields", () => {
  const action = document.createElement("button");
  const section = formSection({ title: "Files", description: "What it holds", actions: action, fields: ["body", null] });
  assert.equal(section.className, "sub-section");
  assert.equal(section.attributes["aria-label"], "Files");
  assert.equal(section.textContent, "FilesWhat it holdsbody");
  assert.ok(section.all("button").includes(action));
  assert.equal(formSection({ title: "Plain", fields: [] }).children.length, 1);
});

test("segmentedControl presses one option and reports changes", async () => {
  const changes = [];
  const control = segmentedControl({
    label: "Series", value: "a", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }], onChange: (value) => changes.push(value),
  });
  const [a, b] = control.all("button");
  assert.equal(a.attributes["aria-pressed"], "true");
  await b.fire("click");
  assert.deepEqual(changes, ["b"]);
  assert.equal(a.attributes["aria-pressed"], "false");
  assert.equal(b.attributes["aria-pressed"], "true");
  await b.fire("click");
  assert.deepEqual(changes, ["b"], "pressing the current option is not a change");
});

test("pathListEditor adds, numbers, removes and reads trimmed paths", async () => {
  const editor = pathListEditor({ value: ["/a"], itemLabel: "Root", addLabel: "Add root" });
  const inputs = () => editor.node.all("input");
  const events = [];
  editor.node.addEventListener("input", () => events.push("input"));
  const add = editor.node.all("button").find((node) => node.textContent === "Add root");
  await add.fire("click");
  assert.deepEqual(inputs().map((node) => node.attributes["aria-label"]), ["Root 1", "Root 2"]);
  inputs()[1].value = "  /b  ";
  assert.deepEqual(editor.read(), ["/a", "/b"]);
  const removeFirst = editor.node.all("button").find((node) => node.textContent === "Remove");
  await removeFirst.fire("click");
  assert.deepEqual(editor.read(), ["/b"]);
  assert.equal(inputs()[0].attributes["aria-label"], "Root 1", "rows are renumbered");
  assert.deepEqual(events, ["input", "input"], "adding and removing notify the form");
});

test("listFilter debounces typing, runs at once on Enter, and disables the toggle while it works", async () => {
  const searches = [];
  let release;
  const toggled = [];
  const filter = listFilter({
    label: "Search", debounceMs: 5, onSearch: (query) => searches.push(query),
    toggle: { label: "Show all", onChange: (checked) => { toggled.push(checked); return new Promise((resolve) => { release = resolve; }); } },
  });
  const [search, box] = filter.all("input");
  search.value = "ab";
  await search.fire("input");
  search.value = "abc";
  await search.fire("input");
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(searches, ["abc"]);
  search.value = "x";
  await search.fire("keydown", { key: "Enter" });
  assert.deepEqual(searches, ["abc", "x"]);
  box.checked = true;
  const pending = box.fire("change");
  assert.equal(box.disabled, true);
  release();
  await pending;
  assert.equal(box.disabled, false);
  assert.deepEqual(toggled, [true]);
});

test("dataTable rowHref: rows navigate except from links or a text selection", async () => {
  const link = document.createElement("a");
  const table = dataTable([{ label: "Name" }], [["one"], [link]], { rowHref: (index) => `#/item/${index}` });
  const [first, second] = table.all("tr").slice(1);
  assert.equal(first.classList.contains("clickable-row"), true);
  await first.fire("click", { target: first.children[0] });
  assert.equal(location.hash, "#/item/0");
  await second.fire("click", { target: link });
  assert.equal(location.hash, "#/item/0", "a click on a link is left to the link");
  selectedText = "selected";
  await second.fire("click", { target: second.children[0] });
  assert.equal(location.hash, "#/item/0", "finishing a text selection does not navigate");
  selectedText = "";
  const plain = dataTable([{ label: "Name" }], [["one"]]);
  assert.equal(plain.all("tr")[1].classList.contains("clickable-row"), false);
});

test("confirmButton: onStatus receives failures and clears, after navigates or calls back", async () => {
  const messages = [];
  let fail = true;
  const button = confirmButton({
    label: "Remove",
    onConfirm: async () => { if (fail) throw new Error("busy"); },
    onStatus: (text) => messages.push(text),
    after: "#/list",
  });
  await button.fire("click");
  await button.fire("click");
  assert.deepEqual(messages, ["", "", "busy"]);
  assert.equal(button.textContent, "Remove", "a failure disarms the button");
  fail = false;
  await button.fire("click");
  await button.fire("click");
  assert.equal(location.hash, "#/list");

  let called = 0;
  const other = confirmButton({ label: "Go", onConfirm: () => {}, after: () => { called += 1; } });
  await other.fire("click");
  await other.fire("click");
  assert.equal(called, 1);
});
