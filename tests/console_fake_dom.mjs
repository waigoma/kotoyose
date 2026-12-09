// Unit checks for the fake DOM itself: the self-insertion cases follow browser semantics.
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeElement } from "./support/fake-dom.mjs";

function row(...labels) {
  const parent = new FakeElement("div");
  const nodes = labels.map((label) => new FakeElement(label));
  parent.append(...nodes);
  return { parent, nodes };
}

const tags = (parent) => parent.children.map((child) => child.tag);

test("before(this) is a no-op: the node stays where it is, including the last child", () => {
  const { parent, nodes } = row("a", "b", "c");
  nodes[2].before(nodes[2]);
  assert.deepEqual(tags(parent), ["a", "b", "c"]);
  assert.equal(nodes[2].parent, parent);
  nodes[0].before(nodes[0]);
  assert.deepEqual(tags(parent), ["a", "b", "c"]);
});

test("before(other, this) inserts the other node in front and keeps this in place", () => {
  const { parent, nodes } = row("a", "b", "c");
  const x = new FakeElement("x");
  nodes[2].before(x, nodes[2]);
  assert.deepEqual(tags(parent), ["a", "b", "x", "c"]);
});

test("replaceWith(this) keeps the node in place", () => {
  const { parent, nodes } = row("a", "b", "c");
  nodes[2].replaceWith(nodes[2]);
  assert.deepEqual(tags(parent), ["a", "b", "c"]);
  assert.equal(nodes[2].parent, parent);
});

test("replaceWith(x, this, y) places x before and y after the node that stays", () => {
  const { parent, nodes } = row("a", "b", "c");
  const x = new FakeElement("x");
  const y = new FakeElement("y");
  nodes[1].replaceWith(x, nodes[1], y);
  assert.deepEqual(tags(parent), ["a", "x", "b", "y", "c"]);
  assert.equal(nodes[1].parent, parent);
});

test("replaceWith without this still swaps the node out", () => {
  const { parent, nodes } = row("a", "b", "c");
  const x = new FakeElement("x");
  nodes[2].replaceWith(x);
  assert.deepEqual(tags(parent), ["a", "b", "x"]);
  assert.equal(nodes[2].parent, null);
});

test("setRangeText replaces the selected text and moves the caret to the end", () => {
  const textarea = new FakeElement("textarea");
  textarea.value = "xoldy";
  textarea.setRangeText("a b", 1, 4, "end");
  assert.equal(textarea.value, "xa by");
  assert.equal(textarea.selectionStart, 4);
  assert.equal(textarea.selectionEnd, 4);
});
