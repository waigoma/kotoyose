// The folder picker: inline by default, and a popover dialog when asked to be one.

import assert from "node:assert/strict";
import { test } from "node:test";
import { flush, installFakeDom } from "../../../../tests/support/fake-dom.mjs";
import { api } from "../core/api.js";
import { el } from "../core/dom.js";
import { pathPicker } from "./path-picker.js";

test("the inline path picker is not a dialog and keeps its own panel", () => {
  installFakeDom();
  const picker = pathPicker(el("input", { type: "text", "aria-label": "Folder" }), {});
  const panel = picker.all("section")[0];
  assert.equal(panel.getAttribute("role"), null);
  assert.equal(panel.getAttribute("aria-label"), "Server file browser");
});

test("a popover path picker is a dialog; Escape closes it, returns focus to Browse and goes no further", async () => {
  const { document, body } = installFakeDom();
  api.browse = async (path) => ({ current: path || "/", parent: null, directories: [], files: [] });
  const picker = pathPicker(el("input", { type: "text", "aria-label": "Folder" }), { popover: true });
  body.append(picker);
  const browse = picker.all("button")[0];
  await browse.fire("click");
  await flush();
  const panel = picker.all("section")[0];
  assert.equal(panel.getAttribute("role"), "dialog");
  assert.equal(panel.getAttribute("aria-label"), "Choose a folder");
  let reachedBody = false;
  body.addEventListener("keydown", () => { reachedBody = true; });
  await panel.fire("keydown", { key: "Escape", bubbles: true, preventDefault() {}, stopPropagation() { this.stopped = true; } });
  assert.equal(panel.hidden, true);
  assert.equal(browse.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, browse);
  assert.equal(reachedBody, false);
});
