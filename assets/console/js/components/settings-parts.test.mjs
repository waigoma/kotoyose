// Shared settings controls and the header form, exercised through their DOM events.

import assert from "node:assert/strict";
import { test } from "node:test";
import { installFakeDom, flush } from "../../../../tests/support/fake-dom.mjs";
import { api } from "../core/api.js";
import { el } from "../core/dom.js";
import { entityForm } from "./entity-page.js";
import * as tags from "./tags-field.js";

const parts = () => import("./settings-parts.js");
const button = (node, label) => node.all("button").find((item) =>
  (item.className.includes("search-option") ? item.querySelector("span")?.textContent ?? item.textContent : item.textContent) === label || item.getAttribute("aria-label") === label);
const byClass = (node, tag, name) => node.all(tag).find((item) => item.className.split(" ").includes(name));
const key = (value) => ({ key: value, bubbles: true, preventDefault() {}, stopPropagation() { this.stopped = true; } });
const options = [
  { value: "a", label: "Read", tag: "coding" },
  { value: "b", label: "Write", description: "Create files", tag: "coding" },
  { value: "c", label: "View", tag: "other" },
];

test("itemList adds, removes and reorders", async () => {
  const { body, document } = installFakeDom();
  const { itemList } = await parts();
  const list = itemList({ title: "Tools", unit: "tool", items: ["a"], options, ordered: true });
  body.append(list.node);
  let changes = 0;
  body.addEventListener("change", () => changes++);
  const add = button(list.node, "+ Add tool");
  await add.click();
  const menu = byClass(body, "div", "search-menu");
  const option = menu.all("button").find((item) => item.textContent.includes("Write"));
  await option.click();
  await document.fire("click", { target: option });
  assert.equal(menu.isConnected, true);
  assert.equal(add.getAttribute("aria-expanded"), "true");
  assert.equal(option.getAttribute("aria-pressed"), "true");
  assert.match(option.textContent, /✓/);
  assert.deepEqual(list.read(), ["a", "b"]);
  assert.equal(changes, 1);
  assert.equal(document.activeElement, menu.querySelector("input"));
  await document.fire("click", { target: body });
  assert.equal(menu.isConnected, false);
  assert.equal(document.activeElement, add);
  const action = (label) => list.node.all("button").find((item) => item.getAttribute("aria-label") === label);
  await action("Move b up").click();
  assert.deepEqual(list.read(), ["b", "a"]);
  assert.equal(changes, 2);
  await action("Remove a").click();
  assert.deepEqual(list.read(), ["b"]);
  assert.equal(changes, 3);
});

test("searchMenu filters and groups by tag", async () => {
  const { body } = installFakeDom();
  const { searchMenu } = await parts();
  const anchor = el("button");
  body.append(anchor);
  const menu = searchMenu({
    anchor, options: [...options, { value: "d", label: "Delete" }], onPick() {},
  });
  const headings = menu.node.all("div").filter((node) => node.className === "search-menu-group");
  assert.deepEqual(headings.map((node) => node.textContent), ["# coding", "# other", "# untagged"]);
  const ids = headings.map((node) => node.getAttribute("id"));
  assert.equal(new Set(ids).size, headings.length);
  for (const heading of headings) {
    const id = heading.getAttribute("id");
    assert.ok(id);
    assert.equal(heading.parent.getAttribute("role"), "group");
    assert.equal(heading.parent.getAttribute("aria-labelledby"), id);
    assert.equal(heading.parent.getAttribute("aria-label"), null);
  }
  assert.equal(byClass(menu.node, "div", "search-menu-ungrouped"), undefined);
  const input = menu.node.querySelector("input");
  input.value = "re";
  await input.fire("input");
  assert.deepEqual(menu.node.all("button").map((item) => item.querySelector("span").textContent), ["Read", "Write"]);
  assert.equal(byClass(menu.node, "div", "search-menu-group").textContent, "# coding");
  menu.close();
});

test("searchMenu searches across named groups, hides empty groups, and keeps ungrouped actions", async () => {
  const { body } = installFakeDom();
  const { searchMenu } = await parts();
  const anchor = el("button");
  body.append(anchor);
  const picks = [];
  const menu = searchMenu({ anchor, options: [
    { value: "other", label: "Other…" },
    { value: "a", label: "Opus", group: "Claude Code" },
    { value: "b", label: "Opus", group: "Antigravity" },
    { value: "c", label: "Gemini", group: "Antigravity" },
  ], onPick: (value) => picks.push(value) });
  const headings = () => menu.node.all("div").filter((node) => node.className === "search-menu-group")
    .map((node) => node.textContent);
  const labels = () => menu.node.all("button").map((node) => node.querySelector("span").textContent);
  const search = menu.node.querySelector("input");
  const filter = async (query) => { search.value = query; await search.fire("input"); };
  const ungrouped = byClass(menu.node, "div", "search-menu-ungrouped");
  assert.ok(ungrouped);
  assert.equal(ungrouped.parent.children.at(-1), ungrouped);
  assert.equal(button(ungrouped, "Other…").parent, ungrouped);
  assert.deepEqual(labels(), ["Opus", "Opus", "Gemini", "Other…"]);
  await filter("opus");
  assert.deepEqual(headings(), ["Claude Code", "Antigravity"]);
  assert.deepEqual(labels(), ["Opus", "Opus"]);
  await filter("ANTIGRAVITY");
  assert.deepEqual(headings(), ["Antigravity"]);
  assert.deepEqual(labels(), ["Opus", "Gemini"]);
  const heading = byClass(menu.node, "div", "search-menu-group");
  const headingId = heading.getAttribute("id");
  assert.ok(headingId);
  assert.equal(heading.parent.getAttribute("role"), "group");
  assert.equal(heading.parent.getAttribute("aria-labelledby"), headingId);
  assert.equal(heading.parent.getAttribute("aria-label"), null);
  await filter("missing");
  assert.deepEqual(headings(), []);
  assert.match(menu.node.textContent, /No matches/);
  await filter("other");
  assert.deepEqual(headings(), []);
  assert.equal(byClass(menu.node, "div", "search-menu-ungrouped"), undefined);
  await button(menu.node, "Other…").click();
  assert.deepEqual(picks, ["other"]);
});

test("searchMenu keeps the check attached while toggling a selected option", async () => {
  const { body, document } = installFakeDom();
  const { searchMenu } = await parts();
  const anchor = el("button");
  body.append(anchor);
  const picks = [];
  const menu = searchMenu({ anchor, options, selected: ["a"], multiple: true, onPick: (value) => picks.push(value) });
  const option = menu.node.all("button")[0];
  const check = option.all("span").find((item) => item.textContent === "✓");
  assert.equal(option.classList.contains("is-selected"), true);
  await check.fire("click", { bubbles: true });
  await document.fire("click", { target: check });
  assert.equal(menu.node.isConnected, true);
  assert.equal(option.getAttribute("aria-pressed"), "false");
  assert.equal(option.classList.contains("is-selected"), false);
  assert.equal(check.hidden, true);
  assert.deepEqual(picks, ["a"]);
  await option.click();
  assert.equal(option.classList.contains("is-selected"), true);
  assert.equal(option.getAttribute("aria-pressed"), "true");
  assert.equal(check.hidden, false);
  menu.close();
});

test("searchMenu keeps untagged options flat and in order", async () => {
  const { body } = installFakeDom();
  const { searchMenu } = await parts();
  const anchor = el("button");
  body.append(anchor);
  const menu = searchMenu({ anchor, options: [{ value: "z", label: "Last" }, { value: "a", label: "First" }], onPick() {} });
  assert.equal(byClass(menu.node, "div", "search-menu-group"), undefined);
  assert.equal(byClass(menu.node, "div", "search-menu-ungrouped"), undefined);
  assert.deepEqual(menu.node.all("button").map((item) => item.querySelector("span").textContent), ["Last", "First"]);
  menu.close();
});

test("searchMenu tracks the viewport anchor and leaves an 8px margin at each edge", async () => {
  const listeners = new Map();
  const window = {
    scrollX: 90, scrollY: 150,
    addEventListener: (name, callback, capture) => listeners.set(name, { callback, capture }),
    removeEventListener: (name) => listeners.delete(name),
  };
  const { body, document } = installFakeDom({ window });
  const { searchMenu } = await parts();
  document.documentElement = { clientWidth: 1000, clientHeight: 600 };
  const anchor = el("button");
  let rect = { left: 450, top: 180, bottom: 212 };
  anchor.getBoundingClientRect = () => rect;
  body.append(anchor);
  const append = body.append.bind(body);
  body.append = (node) => {
    node.getBoundingClientRect = () => ({ width: 360 });
    node.scrollHeight = 100;
    Object.defineProperty(node, "offsetHeight", {
      get: () => Math.min(node.scrollHeight, parseFloat(node.style.maxHeight)),
    });
    append(node);
  };

  const menu = searchMenu({ anchor, options, onPick() {} });
  assert.equal(menu.node.style.left, "450px");
  assert.equal(menu.node.style.top, "212px");
  assert.equal(menu.node.style.maxHeight, "380px");
  const { callback: onScroll, capture } = listeners.get("scroll");
  assert.equal(capture, true);
  window.scrollY += 40;
  rect = { left: 450, top: 140, bottom: 172 };
  onScroll();
  assert.equal(menu.node.style.left, "450px");
  assert.equal(menu.node.style.top, "172px");

  rect = { left: 810, top: 462, bottom: 494 };
  onScroll();
  assert.equal(menu.node.style.left, "632px");
  assert.equal(menu.node.style.top, "362px");
  assert.equal(menu.node.style.maxHeight, "454px");

  menu.node.scrollHeight = 600;
  onScroll();
  assert.equal(menu.node.style.top, "8px");
  rect = { ...rect, left: -12 };
  onScroll();
  assert.equal(menu.node.style.left, "8px");
  menu.close();
  assert.equal(listeners.has("scroll"), false);
});

test("searchMenu keyboard navigation focuses and selects a described option", async () => {
  const { body, document } = installFakeDom();
  const { searchMenu } = await parts();
  const anchor = el("button");
  body.append(anchor);
  const picked = [];
  const { node } = searchMenu({ anchor, options, onPick: (value) => picked.push(value) });
  const input = node.querySelector("input");
  input.value = "create files";
  await input.fire("input");
  await input.fire("keydown", key("ArrowDown"));
  const option = button(node, "Write");
  assert.equal(document.activeElement, option);
  assert.equal(option.getAttribute("aria-pressed"), "false");
  await option.fire("keydown", key("ArrowUp"));
  assert.equal(document.activeElement, input);
  await input.fire("keydown", key("Enter"));
  assert.deepEqual(picked, ["b"]);
  assert.equal(document.activeElement, anchor);
});

test("searchMenu closes on Escape and returns focus", async () => {
  const { body, document } = installFakeDom();
  const { searchMenu } = await parts();
  const anchor = el("button");
  body.append(anchor);
  const { node } = searchMenu({ anchor, options, selected: [], multiple: false, onPick() {} });
  await node.querySelector("input").fire("keydown", key("Escape"));
  assert.equal(node.parentNode, null);
  assert.equal(document.activeElement, anchor);
});

test("searchMenu preserves focus on an outside input when closing", async () => {
  const { body, document } = installFakeDom();
  const { searchMenu } = await parts();
  const anchor = el("button");
  const outside = el("input");
  body.append(anchor, outside);
  const { node } = searchMenu({ anchor, options, onPick() {} });
  outside.focus();
  await document.fire("click", { target: outside });
  assert.equal(node.isConnected, false);
  assert.equal(anchor.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, outside);
});

test("tagChips adds a tag with Enter and removes with ✕", async (t) => {
  const { body } = installFakeDom();
  const put = t.mock.method(api, "putTags", async () => ({ tags: ["coding"] }));
  const chips = tags.tagChips("alias", "n", ["old"]);
  body.append(chips.node);
  await button(chips.node, "Add tag").click();
  const input = chips.node.querySelector("input");
  input.value = "coding";
  await input.fire("keydown", key("Enter"));
  assert.deepEqual(chips.read(), ["old", "coding"]);
  assert.equal(button(chips.node, "Add tag").textContent, "+");
  await button(chips.node, "✕").click();
  assert.deepEqual(chips.read(), ["coding"]);
  assert.equal(chips.isChanged(), true);
  await chips.save("n");
  assert.deepEqual(put.mock.calls[0].arguments, ["alias", "n", ["coding"]]);
  assert.equal(chips.isChanged(), false);
});

test("typing and canceling a tag keeps the form clean", async () => {
  const { body } = installFakeDom();
  const chips = tags.tagChips("alias", "n", ["old"]);
  const panel = entityForm({ name: "n", header: { tags: chips }, sections: [], save() {} });
  body.append(panel.form);
  await button(chips.node, "Add tag").click();
  const input = chips.node.querySelector("input");
  input.value = "discarded";
  for (const type of ["input", "change"]) {
    await input.fire(type, { bubbles: true, stopPropagation() { this.stopped = true; } });
  }
  await input.fire("keydown", key("Escape"));
  assert.equal(panel.isDirty(), false);
  assert.deepEqual(chips.read(), ["old"]);
  assert.equal(chips.node.querySelector("input"), null);
});

test("tagChips is read-only when tags failed", () => {
  installFakeDom();
  const { node } = tags.tagChips("alias", "n", ["coding"], { error: "offline" });
  assert.equal(button(node, "✕"), undefined);
  assert.match(node.textContent, /could not be loaded/);
});

test("pickerButton marks the current single-select option", async () => {
  const { body } = installFakeDom();
  const { pickerButton } = await parts();
  const picker = pickerButton({ label: "Tool", value: "b", options, onChange() {} });
  body.append(picker);
  await picker.click();
  const menu = byClass(body, "div", "search-menu");
  for (const [label, picked] of [["Write", true], ["Read", false]]) {
    const option = menu.all("button").find((item) => item.querySelector("span")?.textContent === label);
    assert.equal(option.getAttribute("aria-pressed"), String(picked));
    const check = option.all("span").find((item) => item.textContent === "✓");
    assert.ok(check);
    assert.equal(check.hidden, !picked);
  }
});

test("pickerButton keeps an unknown saved value", async () => {
  const { body } = installFakeDom();
  const { pickerButton } = await parts();
  const picked = [];
  const picker = pickerButton({ label: "Tool", value: "old", options, onChange: (value) => picked.push(value) });
  body.append(picker);
  assert.match(picker.textContent, /old/);
  assert.equal(picker.value, "old");
  await picker.click();
  assert.equal(picker.value, "old");
  await button(body, "Read").click();
  assert.equal(picker.value, "a");
  assert.deepEqual(picked, ["a"]);
});

test("pickerButton preserves null and bubbles change after a pick", async () => {
  const { body, document } = installFakeDom();
  const { pickerButton } = await parts();
  const createElement = document.createElement;
  document.createElement = (tag) => {
    const node = createElement.call(document, tag);
    if (tag === "button") {
      let value = "";
      Object.defineProperty(node, "value", {
        configurable: true,
        get: () => value,
        set: (next) => { value = String(next); },
      });
    }
    return node;
  };
  const parent = el("div");
  const picker = pickerButton({ label: "Tool", value: null, options, onChange() {} });
  parent.append(picker);
  body.append(parent);
  const changes = [];
  parent.addEventListener("change", () => changes.push(picker.value));
  assert.equal(picker.value, null);
  await picker.click();
  await button(body, "Read").click();
  assert.equal(picker.value, "a");
  assert.deepEqual(changes, ["a"]);
});

test("entityForm header layout shows Unsaved while dirty and saves from the header", async () => {
  const { body } = installFakeDom();
  const { descriptionField } = await parts();
  const description = descriptionField("");
  const saved = [];
  const panel = entityForm({ name: "n", header: { description }, sections: [el("section")],
    save: async (name) => { saved.push(name); } });
  body.append(panel.form);
  const header = panel.form.children[0];
  assert.equal(header.className, "editor-header");
  const save = button(header, "Save");
  assert.equal(save.disabled, true);
  await panel.form.fire("submit", { preventDefault() {} });
  assert.deepEqual(saved, []);
  const unsaved = byClass(header, "span", "unsaved");
  assert.equal(unsaved.hidden, true);
  await description.fire("input", { bubbles: true });
  assert.equal(unsaved.hidden, false);
  assert.equal(save.getAttribute("type"), "submit");
  assert.equal(save.disabled, false);
  await panel.form.fire("submit", { preventDefault() {} });
  assert.deepEqual(saved, ["n"]);
  assert.equal(save.disabled, true);
  assert.equal(unsaved.hidden, true);
});

test("entityForm opens a collapsed details that holds the invalid control", async () => {
  const { body } = installFakeDom();
  const amount = el("input", { type: "number", min: "1" });
  const details = el("details", { class: "sub-section" }, el("summary", {}, "Advanced"), amount);
  const panel = entityForm({ name: "n", sections: [details], save() {} });
  body.append(panel.form);
  assert.ok(!details.open);
  await amount.fire("invalid", { target: amount });
  assert.equal(details.open, true);
});

test("a new entityForm shows Unsaved from typed fields when no value comparison is given", async () => {
  const { body } = installFakeDom();
  const panel = entityForm({ name: null, sections: [], save() {} });
  body.append(panel.form);
  const unsaved = byClass(panel.form.children[0], "span", "unsaved");
  assert.equal(unsaved.hidden, true);
  panel.nameInput.value = "fresh";
  await panel.nameInput.fire("input", { bubbles: true });
  assert.equal(unsaved.hidden, false);
});

test("entityForm keeps Save in the header, disabled until something changes, and shows Create for new entries", () => {
  installFakeDom();
  const existing = entityForm({ name: "n", sections: [], save() {} });
  const fresh = entityForm({ name: null, sections: [], save() {} });
  assert.equal(button(existing.form.children[0], "Save").disabled, true);
  existing.tracker.markDirty();
  assert.equal(button(existing.form.children[0], "Save").disabled, false);
  assert.equal(byClass(existing.form, "div", "form-actions"), undefined);
  assert.equal(button(fresh.form.children[0], "Create").disabled, false);
  assert.equal(fresh.form.children[0].querySelector("input"), fresh.nameInput);
});

test("entityForm shows validation status inside the header", async () => {
  installFakeDom();
  const panel = entityForm({ name: null, sections: [el("section")], save() {} });
  await panel.form.fire("submit", { preventDefault() {} });
  assert.equal(panel.status.parentNode, panel.form.children[0]);
  assert.equal(panel.status.textContent, "Name is required.");
});

test("description wraps below the name, badge and tags and saves pasted text on one line", async () => {
  installFakeDom();
  const { descriptionField } = await parts();
  const description = descriptionField("old");
  const badge = el("span", {}, "Linked");
  const chips = tags.tagChips("prompt", "n");
  const saved = [];
  const panel = entityForm({ name: "n", header: { badge, description, tags: chips }, sections: [],
    save: async () => { saved.push(description.value); } });
  const header = panel.form.children[0];
  const title = byClass(header, "div", "editor-name-row");
  assert.deepEqual(title.children, [title.children[0], badge, chips.node]);
  assert.equal(title.children[0].textContent, "n");
  assert.equal(description.parentNode, header);
  assert.ok(header.children.indexOf(description) > header.children.indexOf(title), "description sits below the name row");
  assert.equal(description.tag, "textarea");
  assert.equal(description.getAttribute("rows"), "1");
  assert.equal(button(chips.node, "+ Tags").className.includes("tag-add--empty"), true);

  let prevented = false;
  const preventDefault = () => { prevented = true; };
  await description.fire("keydown", { key: "Enter", preventDefault });
  assert.equal(prevented, true);
  assert.equal(description.value, "old");
  assert.deepEqual(saved, []);

  prevented = false;
  description.selectionEnd = 3;
  await description.fire("paste", { clipboardData: { getData: () => "a\nb" }, preventDefault });
  assert.equal(prevented, true);
  await flush();
  assert.equal(button(header, "Save").disabled, false);
  await panel.form.fire("submit", { preventDefault() {} });
  assert.deepEqual(saved, ["a b"]);
});

test("moreMenu delete needs two clicks", async () => {
  const { body } = installFakeDom();
  const { moreMenu } = await parts();
  let calls = 0;
  const menu = moreMenu([{ label: "Delete", danger: true, confirmLabel: "Confirm delete", onSelect: () => calls++ }]);
  body.append(menu);
  await button(menu, "⋯").click();
  const deletion = button(body, "Delete");
  await deletion.click();
  assert.equal(deletion.textContent, "Confirm delete");
  assert.equal(calls, 0);
  await deletion.click();
  await flush();
  assert.equal(calls, 1);
});

test("a picker whose label differs from its value gets the label as its title", async () => {
  installFakeDom();
  const { pickerButton } = await parts();
  const button = pickerButton({ label: "Model", value: "gpt-x", options: [{ value: "gpt-x", label: "GPT X" }], onChange() {} });
  assert.equal(button.getAttribute("title"), "GPT X");
  assert.equal(button.textContent, "GPT X▾");
  button.setValue("retired-model");
  assert.equal(button.getAttribute("title"), "retired-model", "a value with no option shows the value");
});
