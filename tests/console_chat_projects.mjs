import assert from "node:assert/strict";
import { test } from "node:test";
import { installFakeDom, flush } from "./support/fake-dom.mjs";
import { createRouter } from "../assets/console/js/core/router.js";
import { api } from "../assets/console/js/core/api.js";
import { el } from "../assets/console/js/core/dom.js";
import { renderChat } from "../assets/console/js/pages/chat/index.js";
import { mountSidebar } from "../assets/console/js/pages/chat/sidebar.js";

installFakeDom();
globalThis.location = { hash: "#/chat" };
globalThis.history = { replaceState() {} };
const project = { name: "work", label: "Work", place: "host", folder: "/work", pinned: true, position: 0,
  model: "claude/sol", effort: "high", toolset: "coding", approval: "ask" };
const third = { ...project, name: "third", label: "Third", position: 2 };
const other = { ...project, name: "other", label: "Other", position: 1 };
const byClass = (root, tag, name) => root.all(tag).find((node) => node.className.split(" ").includes(name));
const button = (root, text) => root.all("button").find((b) => b.textContent === text);
async function setup(t, key = null, render = renderChat) {
  const main = el("main");
  document.body.append(main);
  api.componentsCatalog = async () => ({ places: [{ name: "host", roots: ["/"] }],
    models: [{ model_ref: "claude/sol", label: "Sol", efforts: ["high"], places: { host: { connection: "sol-login" } } }],
    toolsets: [{ name: "coding" }], presets: [{ id: "ask", label: "Ask" }] });
  api.tags = async () => ({});
  api.projects = async () => ({ projects: [project, other, third, { ...other, name: "unpinned", label: "Unpinned", pinned: false }] });
  api.sessions = async () => ({ items: [
    { conversation_key: "session", title: "Assigned", project: "work" },
    { conversation_key: "loose", title: "Loose" },
  ] });
  api.sessionDetail = async () => ({ turns: [] });
  api.chatTurns = async () => ({ turns: [] });
  api.recentFolders = async () => ({ folders: [] });
  api.placeFolders = async () => { throw Object.assign(new Error("missing"), { status: 404 }); };
  const cleanup = await render(main, { config: {}, rest: key ? [key] : [] });
  t.after(() => { cleanup(); main.remove(); });
  return main;
}

test("sidebar_groups_by_project", async (t) => {
  const main = await setup(t);
  const pinned = main.all("section").find((node) => node.getAttribute("aria-label") === "Pinned");
  assert.ok(pinned);
  assert.match(pinned.textContent, /Work · host · \/work.*Assigned/);
  assert.doesNotMatch(pinned.textContent, /Unpinned|No project/);
  assert.match(main.querySelector("aside").textContent, /Unpinned.*No project.*Loose/);
});

test("new_chat_in_project_seeds_selection", async (t) => {
  let selection;
  const chat = {
    isAlive: () => true,
    resetToNewChat: (value) => { selection = value; },
  };
  const sidebar = mountSidebar(chat);
  document.body.append(sidebar.node);
  t.after(() => { sidebar.cleanup(); sidebar.node.remove(); });
  api.projects = async () => ({ projects: [project] });
  await sidebar.loadProjects();
  const plus = sidebar.node.all("button").find((b) => b.getAttribute("aria-label") === "New chat in Work");
  assert.ok(plus);
  plus.click();
  assert.deepEqual(selection, {
    mode: "compose", alias: null, project: "work", place: "host", folder: "/work",
    model: "claude/sol", effort: "high", toolset: "coding", approval: "ask",
  });
});

test("project_dialog_reports_created_folder", async (t) => {
  const main = await setup(t);
  const writes = [];
  api.putProject = async (name, body) => { writes.push([name, body]); return { project: { name, ...body }, created: true }; };
  assert.ok(button(main, "New project"));
  button(main, "New project").click();
  const form = byClass(main, "form", "chat-project-form");
  form.querySelector("input").value = "new";
  form.all("input").find((input) => input.getAttribute("aria-label") === "Folder").value = "/new";
  const folder = form.all("input").find((input) => input.getAttribute("aria-label") === "Folder");
  await folder.fire("change");
  assert.match(form.textContent, /Folder will be created/);
  await form.fire("submit", { preventDefault() {} });
  await flush();
  assert.match(form.textContent, /Folder created/);
  assert.deepEqual(writes, [["new", {
    label: "new", place: "host", folder: "/new",
    model: null, effort: null, toolset: null, approval: null, pinned: false, position: 0,
  }]]);
});

test("pin_and_reorder_call_put_project", async (t) => {
  const main = await setup(t);
  const calls = [];
  api.putProject = async (name, body) => { calls.push([name, body]); return { project: { name, ...body } }; };
  assert.ok(button(main, "Move down"));
  await button(main, "Move down").click();
  assert.deepEqual(calls.map(([name, body]) => [name, body.position]), [["third", 3], ["work", 2]]);
  assert.equal(document.activeElement.getAttribute("data-project"), "work");
  await button(main, "Unpin").click();
  assert.equal(calls.at(-1)[1].pinned, false);
});

test("move_session_to_project_patches_settings", async (t) => {
  const main = await setup(t, "session");
  const patches = [];
  api.putSessionSettings = async (patch) => { patches.push(patch); };
  byClass(main, "div", "chat-header-menu").querySelector("button").click();
  button(main, "Move to project").click();
  assert.ok(button(main, "Move"));
  byClass(main, "div", "chat-project-move").querySelector("select").value = "work";
  await button(main, "Move").click();
  assert.deepEqual(patches, [{ conversation_key: "session", project: "work" }]);
});

test("drawer closes with Escape, close control and backdrop and returns focus", async (t) => {
  const main = await setup(t);
  const toggle = button(main, "Chats");
  const stage = byClass(main, "section", "chat-stage");
  const header = el("header");
  const alreadyInert = el("section");
  alreadyInert.inert = true;
  document.body.append(header, alreadyInert);
  t.after(() => { header.remove(); alreadyInert.remove(); });
  for (const dismiss of [
    () => document.fire("keydown", { key: "Escape", preventDefault() {} }),
    () => button(main, "Close chats")?.click(),
    () => byClass(main, "div", "chat-drawer-backdrop")?.click(),
  ]) {
    await toggle.click();
    assert.equal(toggle.getAttribute("aria-expanded"), "true");
    assert.equal(stage.inert, true);
    assert.equal(header.inert, true);
    assert.ok(!main.querySelector("aside").inert);
    await dismiss();
    assert.equal(stage.inert, false);
    assert.equal(header.inert, false);
    assert.equal(alreadyInert.inert, true);
    assert.equal(toggle.getAttribute("aria-expanded"), "false");
    assert.equal(document.activeElement, toggle);
  }
});

test("move to project failure restores the previous project", async (t) => {
  const main = await setup(t, "session");
  api.putSessionSettings = async () => { throw new Error("Move denied"); };
  const open = () => {
    byClass(main, "div", "chat-header-menu").querySelector("button").click();
    button(main, "Move to project").click();
    return byClass(main, "div", "chat-project-move").querySelector("select");
  };
  const select = open();
  const previous = select.value;
  select.value = "other";
  await button(main, "Move").click();
  assert.match(main.textContent, /Move denied/);
  await button(main, "Cancel").click();
  assert.equal(open().value, previous);
});

test("failed reorder restores earlier writes and reports the server error", async (t) => {
  const main = await setup(t);
  const calls = [];
  api.putProject = async (name, body) => {
    calls.push([name, body.position]);
    if (name === "work") throw new Error("Place offline");
    return { project: { name, ...body } };
  };
  await button(main, "Move down").click();
  assert.deepEqual(calls, [["third", 3], ["work", 2], ["third", 2]]);
  assert.match(main.textContent, /Place offline/);
  assert.equal(document.activeElement.getAttribute("data-project"), "work");
});

test("Escape in a project dialog keeps the drawer open and new chat focuses the composer", async (t) => {
  const main = await setup(t);
  const toggle = button(main, "Chats");
  await toggle.click();
  await button(main, "New project").click();
  const dialog = main.querySelector("dialog");
  await document.fire("keydown", { target: dialog.querySelector("input"), key: "Escape", preventDefault() {} });
  await dialog.fire("cancel", { preventDefault() {} });
  assert.equal(toggle.getAttribute("aria-expanded"), "true");
  await button(main, "+ New chat").click();
  assert.equal(toggle.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, main.querySelector("textarea"));
});

test("moving a chat during loading shows a standard inline error", () => {
  const errorArea = el("div");
  const sidebar = mountSidebar({ loadingSelection: true, errorArea });
  try {
    sidebar.moveSession("session");
    const alert = errorArea.querySelector("p");
    assert.equal(alert?.getAttribute("role"), "alert");
    assert.match(alert.textContent, /Wait for the chat to finish loading/);
  } finally {
    sidebar.cleanup();
  }
});

test("drawer restores the background when CSS hides its toggle on resize", async (t) => {
  const originalWindow = globalThis.window;
  // Several components (sidebar drawer, agents panel) listen for resize, so the fake keeps every callback.
  const listeners = new Map();
  const fireResize = () => { for (const cb of [...(listeners.get("resize") ?? [])]) cb(); };
  let display = "inline-flex";
  globalThis.window = {
    ...originalWindow,
    addEventListener: (name, callback) => listeners.set(name, [...(listeners.get(name) ?? []), callback]),
    removeEventListener: (name, callback) => listeners.set(name, (listeners.get(name) ?? []).filter((cb) => cb !== callback)),
    getComputedStyle: () => ({ display }),
  };
  const main = await setup(t);
  t.after(() => { globalThis.window = originalWindow; });
  const toggle = button(main, "Chats");
  const stage = byClass(main, "section", "chat-stage");
  await toggle.click();
  assert.equal(stage.inert, true);
  fireResize();
  assert.equal(stage.inert, true);
  display = "none";
  fireResize();
  assert.equal(stage.inert, false);
  assert.equal(toggle.getAttribute("aria-expanded"), "false");
});

test("Back restores the shell with a drawer detail still open", async (t) => {
  const previousHash = location.hash;
  location.hash = "#/chat/session";
  const header = el("header");
  document.body.append(header);
  t.after(() => { header.remove(); location.hash = previousHash; });
  let router;
  const main = await setup(t, "session", async (chatMain) => {
    router = createRouter({
      pages: { chat: renderChat, dashboard: () => {} },
      load: async () => ({}),
      frame: () => ({ main: chatMain, context: { config: {} } }),
    });
    await router.render();
    return () => {};
  });
  await button(main, "Chats").click();
  const detail = byClass(main, "details", "chat-project-menu");
  detail.open = true;
  assert.equal(header.inert, true);

  location.hash = "#/dashboard";
  await router.onHashChange();
  assert.equal(header.inert, false);
  assert.equal(byClass(main, "section", "chat-stage").inert, false);
});
