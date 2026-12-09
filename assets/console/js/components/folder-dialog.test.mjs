import assert from "node:assert/strict";
import { test } from "node:test";
import { flush, installFakeDom } from "../../../../tests/support/fake-dom.mjs";
import { openFolderDialog } from "./folder-dialog.js";

const loader = async (path) => path === "/work/site"
  ? { current: path, parent: "/work", entries: [] }
  : { current: "/work", parent: "/", entries: [{ name: "site", path: "/work/site", is_dir: true }] };
const button = (dialog, label) => dialog.all("button").find((node) => node.textContent === label);

test("opens at the loader's first listing and resolves the chosen folder", async () => {
  const { body } = installFakeDom();
  const paths = [];
  const choice = openFolderDialog({
    where: "on win (child)",
    loader: (path) => { paths.push(path); return loader(path); },
  });
  await flush();
  const dialog = body.querySelector("dialog");
  assert.equal(dialog.className, "folder-dialog");
  assert.equal(dialog.getAttribute("aria-modal"), "true");
  assert.match(dialog.textContent, /Choose a folder.*on win \(child\)/);
  assert.deepEqual(paths, [""]);
  await button(dialog, "site").fire("click");
  await button(dialog, "Choose this folder").fire("click");
  assert.equal(await choice, "/work/site");
  assert.equal(dialog.isConnected, false);
});

test("Cancel, Escape and close resolve null and call no choose", async () => {
  const { body, document } = installFakeDom();
  const opener = document.createElement("button");
  body.append(opener);
  opener.focus();
  let bubbled = false;
  body.addEventListener("keydown", () => { bubbled = true; });
  const cancel = (dialog) => button(dialog, "Cancel").fire("click");
  const escape = (dialog) => dialog.querySelector("input").fire("keydown", {
    key: "Escape", bubbles: true, preventDefault() {}, stopPropagation() { this.stopped = true; },
  });
  const close = (dialog) => button(dialog, "✕").fire("click");
  for (const dismiss of [cancel, escape, close]) {
    const choice = openFolderDialog({ loader, onChoose: () => assert.fail("unexpected choice") });
    await flush();
    const dialog = body.querySelector("dialog");
    await dismiss(dialog);
    assert.equal(await choice, null);
    assert.equal(dialog.isConnected, false);
    assert.equal(document.activeElement, opener);
  }
  assert.equal(bubbled, false);
});

test("a folder row is a list row, not a tagged button", async () => {
  const { body } = installFakeDom();
  const choice = openFolderDialog({ loader });
  await flush();
  const dialog = body.querySelector("dialog");
  const row = button(dialog, "site");
  assert.equal(row.className, "folder-row");
  assert.equal(row.getAttribute("title"), "/work/site");
  assert.doesNotMatch(dialog.textContent, /Directory/);
  await button(dialog, "Cancel").fire("click");
  assert.equal(await choice, null);
});

test("the new folder action and current-folder choice share the footer", async () => {
  const { body, document } = installFakeDom();
  const choice = openFolderDialog({
    loader,
    newFolder: (path, reload) => {
      if (path !== "/work") return null;
      const action = document.createElement("button");
      action.textContent = "+ New folder";
      action.addEventListener("click", () => reload("/work/site"));
      return action;
    },
  });
  await flush();
  const dialog = body.querySelector("dialog");
  const listing = dialog.querySelector("section");
  const action = button(dialog, "+ New folder");
  assert.equal(listing.contains(action), false);
  assert.equal(listing.contains(button(dialog, "Choose this folder")), false);
  await action.fire("click");
  assert.equal(action.isConnected, false);
  await button(dialog, "Choose this folder").fire("click");
  assert.equal(await choice, "/work/site");
});

test("choosing is disabled on the roots listing until a folder is open", async () => {
  const { body } = installFakeDom();
  const paths = [];
  const chosen = [];
  const choice = openFolderDialog({
    loader: async (path) => {
      paths.push(path);
      return path ? loader(path) : {
        current: null, parent: null, entries: [{ name: "work", path: "/work", is_dir: true }],
      };
    },
    onChoose: (path) => { chosen.push(path); },
  });
  await flush();
  const dialog = body.querySelector("dialog");
  const choose = button(dialog, "Choose this folder");
  assert.equal(choose.disabled, true);
  await choose.fire("click");
  await dialog.querySelector("input").fire("keydown", {
    key: "Enter", bubbles: true, preventDefault() {}, stopPropagation() { this.stopped = true; },
  });
  assert.deepEqual(paths, [""]);
  assert.deepEqual(chosen, []);
  assert.equal(dialog.isConnected, true);
  await button(dialog, "work").fire("click");
  assert.equal(choose.disabled, false);
  await choose.fire("click");
  assert.equal(await choice, "/work");
  assert.deepEqual(chosen, ["/work"]);
});

test("the dialog focuses the path field only for a fine pointer", async () => {
  const { body, document } = installFakeDom();
  const original = globalThis.matchMedia;
  try {
    for (const fine of [false, true]) {
      globalThis.matchMedia = (query) => ({ matches: fine && query === "(pointer: fine)" });
      const pending = openFolderDialog({ loader, title: "Choose" });
      await flush();
      const dialog = body.querySelector("dialog");
      assert.equal(document.activeElement === dialog.querySelector("input"), fine);
      await button(dialog, "Cancel").fire("click");
      assert.equal(await pending, null);
    }
  } finally {
    globalThis.matchMedia = original;
  }
});
