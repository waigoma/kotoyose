import assert from "node:assert/strict";
import { test } from "node:test";
import { flush, installFakeDom } from "../../../../tests/support/fake-dom.mjs";
import { api } from "../core/api.js";
import { el } from "../core/dom.js";
import { pathPicker, placePathPicker } from "./path-picker.js";

const loader = async (path) => path === "/work/site"
  ? { current: path, parent: "/work", entries: [] }
  : { current: "/work", parent: "/", entries: [{ name: "site", path: "/work/site", is_dir: true }] };
const button = (node, label) => node.all("button").find((item) => item.textContent === label);

test("Browse opens the folder dialog and writes the choice", async () => {
  const { body, document } = installFakeDom();
  const input = el("input", { type: "text", "aria-label": "Folder" });
  const picker = pathPicker(input, { directories: true, loader });
  const events = [];
  for (const event of ["input", "change"]) input.addEventListener(event, () => events.push(event));
  body.append(picker);
  const browse = button(picker, "Browse…");
  await browse.fire("click");
  await flush();
  const dialog = body.querySelector("dialog");
  await button(dialog, "site").fire("click");
  await button(dialog, "Choose this folder").fire("click");
  assert.equal(input.value, "/work/site");
  assert.deepEqual(events, ["input", "change"]);
  assert.equal(document.activeElement, browse);
});

test("a typed path that is not absolute opens at start", async () => {
  const { body } = installFakeDom();
  const paths = [];
  const input = el("input", { type: "text", value: "~/work" });
  const picker = pathPicker(input, { directories: true, loader: (path) => { paths.push(path); return loader(path); } });
  input.addEventListener("input", () => assert.fail("Cancel changed the input"));
  input.addEventListener("change", () => assert.fail("Cancel changed the input"));
  body.append(picker);
  await button(picker, "Browse…").fire("click");
  await flush();
  assert.deepEqual(paths, [""]);
  await button(body.querySelector("dialog"), "Cancel").fire("click");
  assert.equal(input.value, "~/work");
});

test("typed UNC paths open at start", async () => {
  const { body } = installFakeDom();
  for (const value of ["//srv/share", "\\\\srv\\share"]) {
    const paths = [];
    const picker = pathPicker(el("input", { value }), {
      directories: true, loader: (path) => { paths.push(path); return loader(path); },
    });
    body.append(picker);
    await button(picker, "Browse…").fire("click");
    assert.deepEqual(paths, [""]);
    await button(body.querySelector("dialog"), "Cancel").fire("click");
  }
});

for (const status of [403, 404]) {
  test(`a typed path the loader rejects with ${status} falls back to start`, async () => {
    const { body } = installFakeDom();
    const paths = [];
    const input = el("input", { type: "text", value: "/gone" });
    const picker = pathPicker(input, {
      directories: true,
      loader: async (path) => {
        paths.push(path);
        if (path === "/gone") throw { status };
        return loader(path);
      },
    });
    body.append(picker);
    await button(picker, "Browse…").fire("click");
    await flush();
    assert.deepEqual(paths, ["/gone", ""]);
    assert.ok(button(body.querySelector("dialog"), "site"));
  });
}

test("the default Host picker names this machine in the dialog heading", async (t) => {
  const { body } = installFakeDom();
  t.mock.method(api, "browse", loader);
  const picker = pathPicker(el("input"), { directories: true });
  body.append(picker);
  await button(picker, "Browse…").fire("click");
  const dialog = body.querySelector("dialog");
  const head = dialog.querySelector("header");
  assert.equal(head.querySelector("h2").textContent, "Choose a folder");
  assert.equal(head.querySelector("span").textContent, "on this machine");
  await button(dialog, "Cancel").fire("click");
});

test("a custom title has no subtitle unless where is supplied", async (t) => {
  const { body } = installFakeDom();
  t.mock.method(api, "browse", loader);
  for (const where of [undefined, "on win (child)"]) {
    const picker = pathPicker(el("input", { "aria-label": "Folder" }), {
      directories: true, title: "Folders on win", where, browseWhere: "folders on win",
    });
    body.append(picker);
    const browse = button(picker, "Browse…");
    assert.equal(browse.getAttribute("aria-label"), "Browse folders on win for Folder");
    await browse.fire("click");
    const dialog = body.querySelector("dialog");
    const head = dialog.querySelector("header");
    assert.equal(head.querySelector("h2").textContent, "Folders on win");
    assert.equal(head.querySelector("span")?.textContent, where);
    await button(dialog, "Cancel").fire("click");
  }
});

test("file pickers open the parent of absolute Unix and Windows file paths", async () => {
  const { body } = installFakeDom();
  for (const [file, parent] of [
    ["/work/prompt.md", "/work"], ["/prompt.md", "/"],
    ["C:\\work\\prompt.md", "C:\\work"], ["C:\\prompt.md", "C:\\"],
  ]) {
    const calls = [];
    const picker = pathPicker(el("input", { value: file }), {
      directories: false,
      loader: (path) => { calls.push(path); return loader(path); },
    });
    body.append(picker);
    await button(picker, "Browse…").fire("click");
    assert.deepEqual(calls, [parent]);
    await button(body.querySelector("dialog"), "Cancel").fire("click");
  }
});

test("placePathPicker lists through folderBrowser inline", async () => {
  const { body } = installFakeDom();
  const picker = placePathPicker({ loader, onChoose() {} });
  body.append(picker);
  await button(picker, "Browse…").fire("click");
  await flush();
  const panel = picker.querySelector("section");
  assert.equal(button(panel, "site").className, "folder-row");
  assert.equal(body.querySelector("dialog"), null);
});

test("the inline folder browser focuses its panel, not the path field", async () => {
  const { body, document } = installFakeDom();
  const picker = placePathPicker({ loader, onChoose() {} });
  body.append(picker);
  const browse = button(picker, "Browse…");
  await browse.fire("click");
  await flush();
  const panel = picker.querySelector("section");
  assert.notEqual(document.activeElement, panel.querySelector("input"));
  assert.notEqual(document.activeElement, browse);
});
