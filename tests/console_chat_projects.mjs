import assert from "node:assert/strict";
import { test } from "node:test";
import { installFakeDom, flush } from "./support/fake-dom.mjs";
import { api } from "../assets/console/js/core/api.js";
import { el } from "../assets/console/js/core/dom.js";
import { renderChat } from "../assets/console/js/pages/chat/index.js";

installFakeDom();
globalThis.location = { hash: "#/chat" };
globalThis.history = { replaceState() {} };
const project = { name: "work", label: "Work", place: "host", folder: "/work", pinned: true, position: 0 };
const other = { ...project, name: "other", label: "Other", position: 1 };
const byClass = (root, tag, name) => root.querySelectorAll(tag).find((node) => node.className.split(" ").includes(name));
const button = (root, text) => root.querySelectorAll("button").find((b) => b.textContent === text);
async function setup(t, key = null) {
  const main = el("main");
  document.body.append(main);
  api.componentsCatalog = async () => ({ places: [{ name: "host", roots: ["/"] }] });
  api.tags = async () => ({});
  api.projects = async () => ({ projects: [project, other] });
  api.sessions = async () => ({ items: [
    { conversation_key: "session", title: "Assigned", project: "work" },
    { conversation_key: "loose", title: "Loose" },
  ] });
  api.sessionDetail = async () => ({ turns: [] });
  api.chatTurns = async () => ({ turns: [] });
  api.recentFolders = async () => ({ folders: [] });
  api.placeFolders = async () => { throw Object.assign(new Error("missing"), { status: 404 }); };
  const cleanup = await renderChat(main, { config: {}, rest: key ? [key] : [] });
  t.after(() => { cleanup(); main.remove(); });
  return main;
}

test("sidebar_groups_by_project", async (t) => {
  const main = await setup(t);
  assert.match(main.querySelector("aside").textContent, /Pinned.*Work · host · \/work.*Assigned.*No project.*Loose/);
});

test("new_chat_in_project_seeds_selection", async (t) => {
  const main = await setup(t);
  const plus = main.querySelectorAll("button").find((b) => b.getAttribute("aria-label") === "New chat in Work");
  assert.ok(plus);
  plus.click();
  assert.match(byClass(main, "form", "chat-composer").textContent, /host.*\/work/);
});

test("project_dialog_reports_created_folder", async (t) => {
  const main = await setup(t);
  api.putProject = async (name, body) => ({ project: { name, ...body }, created: true });
  assert.ok(button(main, "New project"));
  button(main, "New project").click();
  const form = byClass(main, "form", "chat-project-form");
  form.querySelector("input").value = "new";
  form.querySelectorAll("input").find((input) => input.getAttribute("aria-label") === "Folder").value = "/new";
  const folder = form.querySelectorAll("input").find((input) => input.getAttribute("aria-label") === "Folder");
  await folder.fire("change");
  assert.match(form.textContent, /Folder will be created/);
  await form.fire("submit", { preventDefault() {} });
  await flush();
  assert.match(form.textContent, /Folder created/);
});

test("pin_and_reorder_call_put_project", async (t) => {
  const main = await setup(t);
  const calls = [];
  api.putProject = async (name, body) => { calls.push([name, body]); return { project: { name, ...body } }; };
  assert.ok(button(main, "Move down"));
  await button(main, "Move down").click();
  assert.equal(calls[0][0], "work");
  assert.ok(calls[0][1].position > other.position);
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
