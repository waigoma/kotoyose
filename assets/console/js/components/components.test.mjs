// Shared components: card count / id, stat cards, form helpers (select labels, secret input, check groups, sections,
// segmented control, ordered check group), the path list editor, the list filter, clickable table rows, confirmButton
// callbacks, the confirm dialog, the dirty tracker, and the peek's discard question.
import assert from "node:assert/strict";
import test from "node:test";
import { flush, installFakeDom } from "../../../../tests/support/fake-dom.mjs";

installFakeDom();
globalThis.location = { hash: "" };
let selectedText = "";
globalThis.window = { getSelection: () => selectedText };

const { encodeSegment, encodePath } = await import("../core/api.js");
const { card, statCard, statGrid } = await import("./card.js");
const { confirmButton, confirmDialog, isConfirmDialogOpen } = await import("./confirm.js");
const { checkGroup, checkRow, checkbox, formSection, orderedCheckGroup, secretInput, segmentedControl, selectInput } = await import("./form.js");
const { closePeek, createDirtyTracker, destroyPeek, isPeekDirty, isPeekOpen, openPeek } = await import("./peek.js");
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

test("orderedCheckGroup keeps the saved order, appends newly ticked values, and moves ticked ones", async () => {
  const group = orderedCheckGroup({ options: ["a-override", "m-mid", "z-base"], value: ["z-base", "a-override"], names: true });
  const events = [];
  group.node.addEventListener("input", () => events.push("input"));
  assert.deepEqual(group.read(), ["z-base", "a-override"], "untouched, the saved order is read back");
  const labels = () => group.node.all("input").map((box) => `${box.value}:${box.checked ? "on" : "off"}`);
  assert.deepEqual(labels(), ["z-base:on", "a-override:on", "m-mid:off"], "ticked values first, in order");
  const box = (value) => group.node.all("input").find((node) => node.value === value);
  const move = (label) => group.node.all("button").find((node) => node.attributes["aria-label"] === label);
  assert.equal(move("Move z-base up").disabled, true);
  box("m-mid").checked = true;
  await box("m-mid").fire("change");
  assert.deepEqual(group.read(), ["z-base", "a-override", "m-mid"], "a newly ticked value goes last");
  await move("Move m-mid up").fire("click");
  assert.deepEqual(group.read(), ["z-base", "m-mid", "a-override"]);
  box("z-base").checked = false;
  await box("z-base").fire("change");
  assert.deepEqual(group.read(), ["m-mid", "a-override"]);
  assert.deepEqual(labels(), ["m-mid:on", "a-override:on", "z-base:off"], "an unticked value returns to the rest");
  assert.deepEqual(events, ["input", "input", "input"], "every change notifies the form");

  const kept = orderedCheckGroup({ options: ["a"], value: ["gone", "a"], ranks: true, unusedText: "unused" });
  assert.deepEqual(kept.read(), ["gone", "a"], "a ticked value that is no longer an option stays");
  assert.match(kept.node.textContent, /gone.*#1.*a.*#2/);
});

test("createDirtyTracker: event flag by default, values with isChanged, release ends tracking", async () => {
  const form = document.createElement("form");
  const flagged = createDirtyTracker(form);
  const calls = [];
  flagged.onChange(() => calls.push(flagged.isDirty()));
  assert.equal(flagged.isDirty(), false);
  await form.fire("input");
  assert.equal(flagged.isDirty(), true);
  flagged.markClean();
  assert.equal(flagged.isDirty(), false);
  assert.deepEqual(calls, [true, false]);

  let text = "saved";
  const compared = createDirtyTracker(form, { isChanged: () => text !== "saved" });
  await form.fire("input");
  assert.equal(compared.isDirty(), false, "an event alone does not make a value-compared form dirty");
  text = "edited";
  assert.equal(compared.isDirty(), true);
  compared.release();
  assert.equal(compared.isDirty(), false, "released after a delete or a navigating save");
});

test("confirmDialog answers once: confirm, cancel, or Esc; a second ask shares the answer", async () => {
  const before = document.createElement("button");
  document.body.append(before);
  before.focus();
  let answer = confirmDialog({ title: "Discard?", confirmLabel: "Discard changes", cancelLabel: "Keep editing" });
  assert.equal(confirmDialog({ title: "Again?" }), answer, "only one dialog at a time");
  const dialog = () => document.body.all("div").find((node) => node.attributes.role === "alertdialog");
  assert.ok(dialog());
  assert.equal(document.activeElement.textContent, "Keep editing", "the safe choice has the focus");
  await dialog().all("button").find((node) => node.textContent === "Discard changes").fire("click");
  assert.equal(await answer, true);
  assert.equal(dialog(), undefined);
  assert.equal(isConfirmDialogOpen(), false);

  before.focus();
  answer = confirmDialog({ title: "Discard?" });
  await dialog().fire("keydown", { key: "Escape", bubbles: true, preventDefault() {}, stopPropagation() { this.stopped = true; } });
  assert.equal(await answer, false);
  assert.equal(document.activeElement, before, "focus returns to where it was");

  answer = confirmDialog({ title: "Rewind?", confirmLabel: "Rewind", tone: "primary" });
  assert.ok(dialog().className.includes("confirm-dialog--primary"));
  assert.equal(document.activeElement.textContent, "Rewind", "primary choice has the focus");
  assert.ok(document.activeElement.className.includes("btn-primary"));
  await dialog().fire("keydown", { key: "Enter", bubbles: true, preventDefault() {}, stopPropagation() {} });
  assert.equal(await answer, true);
  before.remove();
});

test("closing a dirty peek asks in the app (never window.confirm) and keeps it open unless discarded", async () => {
  window.confirm = () => { throw new Error("window.confirm must not be used"); };
  globalThis.requestAnimationFrame = (callback) => callback();
  let dirty = true;
  const closed = [];
  openPeek({ title: "Edit", body: "x", isDirty: () => dirty, onClose: () => closed.push("closed") });
  assert.equal(isPeekDirty(), true);
  const dialog = () => document.body.all("div").find((node) => node.attributes.role === "alertdialog");
  const choose = async (label) => dialog().all("button").find((node) => node.textContent === label).fire("click");
  const closeButton = document.body.all("button").find((node) => node.attributes["aria-label"] === "Close panel");

  assert.equal(closePeek(), false, "a dirty peek does not close at once");
  await choose("Keep editing");
  await flush();
  assert.equal(isPeekOpen(), true);
  assert.deepEqual(closed, []);

  await closeButton.fire("click");
  await choose("Discard changes");
  await flush();
  assert.equal(isPeekOpen(), false);
  assert.deepEqual(closed, ["closed"]);
  destroyPeek();

  openPeek({ title: "Edit", body: "x", isDirty: () => dirty, onClose: () => closed.push("esc") });
  await document.fire("keydown", { key: "Escape", preventDefault() {}, stopPropagation() {} });
  assert.ok(dialog(), "Esc asks too");
  await choose("Discard changes");
  await flush();
  assert.deepEqual(closed, ["closed", "esc"]);
  destroyPeek();

  dirty = false;
  openPeek({ title: "Clean", body: "x", isDirty: () => dirty, onClose: () => closed.push("clean") });
  assert.equal(closePeek(), true, "nothing to lose: it closes without asking");
  assert.equal(dialog(), undefined);
  destroyPeek();
});

test("list editor can keep empty entries and configure required fields and the remove label", async () => {
  const { listEditor } = await import("./list-editor.js");
  const value = ["", "--flag"];
  assert.deepEqual(listEditor({ value }).read(), ["--flag"]);
  const editor = listEditor({ value, keepEmpty: true, required: true, mono: false, removeLabel: "Delete" });
  const [input] = editor.node.all("input");
  assert.equal(input.getAttribute("required"), "");
  assert.equal(input.className, "input");
  assert.deepEqual(editor.read(), value);
  await editor.node.all("button").find((button) => button.textContent === "Delete").fire("click");
  assert.deepEqual(editor.read(), ["--flag"]);
});

test("openPeek with mount renders inline and moves on reuse", (t) => {
  t.after(destroyPeek);
  const a = document.createElement("div");
  const b = document.createElement("div");
  const html = document.createElement("html");
  const focused = document.createElement("button");
  const previousFocus = document.activeElement;
  document.documentElement = html;
  focused.focus();
  t.after(() => {
    delete document.documentElement;
    document.activeElement = previousFocus;
  });
  openPeek({ title: "First", body: "x", mount: a });
  const [panel] = a.all("aside");
  assert.equal(panel.getAttribute("role"), "region");
  assert.equal(panel.getAttribute("aria-labelledby"), "peek-dialog-title");
  assert.equal(panel.getAttribute("aria-modal"), null);
  assert.equal(panel.all("button").length, 0);
  assert.equal(byClass(panel, "peek-resize").length, 0);
  assert.equal(document.activeElement, focused);
  assert.equal(document.documentElement.classList.contains("peek-scroll-lock"), false);

  openPeek({ title: "Second", body: "y", mount: b });
  assert.deepEqual(b.all("aside"), [panel]);
  assert.equal(a.all("aside").length, 0);
  assert.equal(isPeekOpen(), true);
  for (const container of [b, document.body]) {
    assert.equal(byClass(container, "peek-backdrop").length, 0);
  }
});

test("inline peek ignores Escape", async (t) => {
  t.after(destroyPeek);
  openPeek({ title: "Edit", body: "x", mount: document.createElement("div") });
  await document.fire("keydown", { key: "Escape", preventDefault() {}, stopPropagation() {} });
  assert.equal(isPeekOpen(), true);
});

test("inline and overlay peeks do not reuse each other", (t) => {
  t.after(destroyPeek);
  const a = document.createElement("div");
  openPeek({ title: "Inline", body: "x", mount: a });
  openPeek({ title: "Overlay", body: "y" });
  assert.equal(a.all("aside").length, 0);
  assert.equal(byClass(document.body, "peek-backdrop").length, 1);

  openPeek({ title: "Inline again", body: "z", mount: a });
  assert.equal(byClass(document.body, "peek-backdrop").length, 0);
  assert.equal(a.all("aside").length, 1);
  assert.equal(closePeek(), true);
  assert.equal(isPeekOpen(), false);
  assert.equal(a.all("aside").length, 0);
});

test("an overlay peek with its head hidden keeps a visible Close panel button", async (t) => {
  t.after(destroyPeek);
  globalThis.requestAnimationFrame = (callback) => callback();
  openPeek({ title: "Edit", body: "x", hideHead: true });
  const close = document.body.all("button").find((node) => node.attributes["aria-label"] === "Close panel");
  assert.ok(close, "the Close panel button exists");
  assert.equal(close.parent.hidden, false, "its bar is shown");
  assert.equal(close.parent.className, "peek-close-bar");
  assert.equal(close.parent.parent.all("header")[0].hidden, true, "the title row stays hidden");
  await close.fire("click");
  await flush();
  assert.equal(isPeekOpen(), false);
});

test("hideHead hides the title row", (t) => {
  t.after(destroyPeek);
  const mount = document.createElement("div");
  openPeek({ title: "Edit", body: "x", mount, hideHead: true });
  const [panel] = mount.all("aside");
  const [head] = panel.all("header");
  assert.equal(head.hidden, true);
  assert.equal(panel.getAttribute("aria-label"), "Edit");
  assert.equal(panel.getAttribute("aria-labelledby"), null);

  openPeek({ title: "Rename", body: "x", mount, hideHead: true });
  assert.equal(panel.getAttribute("aria-label"), "Rename");
  openPeek({ title: "Rename", body: "x", mount });
  assert.equal(head.hidden, false);
  assert.equal(panel.getAttribute("aria-label"), null);
  assert.equal(panel.getAttribute("aria-labelledby"), "peek-dialog-title");
});
